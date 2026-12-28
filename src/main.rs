mod app;
mod archive;
mod client;
mod config;
mod fsutil;
mod guard;
mod hex;
mod http_body;
mod i18n;
mod ipc;
mod logging;
mod netinfo;
mod selection;
mod service;
mod singbox;
mod state;
mod subscription;
mod text;
mod theme;
mod ui;
mod version;
mod view;

use std::io::{stdout, IsTerminal};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use crossterm::cursor::Show;
use crossterm::event::DisableBracketedPaste;
use crossterm::execute;
use crossterm::terminal::{disable_raw_mode, LeaveAlternateScreen};

use app::App;
use config::{Config, Paths};
use i18n::Lang;
use logging::{LogLevel, Logger};
use service::{ServiceAction, ServiceError, ServiceIdentity, ServiceMarkerState, ServiceReport};
use state::ProxyStatus;
use view::{DaemonStatus, DataPlaneStatus};

#[derive(Debug, Parser)]
#[command(
    name = "dfr",
    version = version::DISPLAY,
    about = "DFRelay terminal proxy manager",
    after_help = "Project: https://github.com/fynhq/dfrelay"
)]
struct Cli {
    /// Override the config file path.
    #[arg(short = 'c', long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,
    /// Override the data directory (selects a separate daemon instance).
    #[arg(short = 'd', long = "data", global = true, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand, Clone)]
enum Command {
    /// Start the daemon and proxy in the background.
    Start,
    /// Stop the background daemon and proxy.
    Stop,
    /// Restart the daemon and proxy in the background.
    Restart,
    /// Show daemon and proxy status.
    Status {
        /// Emit a stable machine-readable status document.
        #[arg(long)]
        json: bool,
    },
    /// Run the daemon in the foreground for systemd/launchd.
    Serve,
    /// Manage the service marker left by a service-managed daemon.
    Service {
        #[command(subcommand)]
        action: ServiceCommand,
    },
}

#[derive(Debug, Subcommand, Clone, Copy)]
enum ServiceCommand {
    /// Remove the service marker so `dfr start` can use an ad-hoc daemon.
    Forget,
}

#[derive(Debug, Clone)]
enum RuntimeCommand {
    Start,
    Stop,
    Restart,
    Status { json: bool },
    Serve,
}

impl Command {
    fn into_runtime(self) -> Option<RuntimeCommand> {
        match self {
            Command::Start => Some(RuntimeCommand::Start),
            Command::Stop => Some(RuntimeCommand::Stop),
            Command::Restart => Some(RuntimeCommand::Restart),
            Command::Status { json } => Some(RuntimeCommand::Status { json }),
            Command::Serve => Some(RuntimeCommand::Serve),
            Command::Service { .. } => None,
        }
    }
}

enum DaemonQuery {
    Running(Box<DaemonStatus>),
    Outdated(u32),
}

async fn query_daemon_status(
    socket: &Path,
    unverifiable_context: &'static str,
) -> anyhow::Result<DaemonQuery> {
    match ipc::control_status(socket).await {
        Ok(status) => Ok(DaemonQuery::Running(Box::new(status))),
        Err(err) => match ipc::protocol_mismatch(&err) {
            Some(protocol) => Ok(DaemonQuery::Outdated(protocol)),
            None => Err(err).context(unverifiable_context),
        },
    }
}

async fn spawn_daemon_and_report(cli: &Cli, paths: &Paths, message: &str) -> anyhow::Result<()> {
    let socket = paths.control_socket();
    ipc::spawn_daemon(cli.config.clone(), cli.data_dir.clone()).context("spawn DFRelay daemon")?;
    wait_for_socket(&socket, Duration::from_secs(8)).await?;
    println!("{message}");
    report_start(&socket).await;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let paths = Paths::discover(cli.config.clone(), cli.data_dir.clone())?;
    paths.ensure()?;
    if let Some(Command::Service { action }) = &cli.command {
        let runtime = current_thread_runtime()?;
        return runtime.block_on(service_command(&paths, *action));
    }
    // Service launchers may strip the locale environment; `serve` keeps the English fallback.
    // Lifecycle commands never load or rewrite the config file.
    let needs_config = matches!(cli.command, None | Some(Command::Serve));
    let (config, warnings) = if needs_config {
        let created_language = match &cli.command {
            Some(Command::Serve) => Lang::En,
            _ => Lang::from_env(),
        };
        Config::load_or_default(&paths.config_file, created_language)
    } else {
        (Config::default(), Vec::new())
    };
    let logger = Logger::new(
        &paths.logs_dir,
        config.app_log_level,
        config.singbox_log_level,
    )?;
    for warning in warnings {
        logger.app(LogLevel::Warn, warning);
    }

    let runtime = if matches!(cli.command.as_ref(), Some(Command::Serve)) {
        daemon_runtime()?
    } else {
        current_thread_runtime()?
    };
    runtime.block_on(run_with_config(cli, paths, config, logger))
}

async fn run_with_config(
    cli: Cli,
    paths: Paths,
    config: Config,
    logger: Logger,
) -> anyhow::Result<()> {
    let command = cli.command.clone().and_then(Command::into_runtime);
    match command {
        Some(RuntimeCommand::Start) => return start_daemon(&cli, &paths).await,
        Some(RuntimeCommand::Stop) => return stop_daemon(&paths).await,
        Some(RuntimeCommand::Restart) => return restart_daemon(&cli, &paths).await,
        Some(RuntimeCommand::Status { json }) => return print_status(&paths, json, &logger).await,
        Some(RuntimeCommand::Serve) => return serve(config, paths, logger).await,
        None => {}
    }

    if !std::io::stdin().is_terminal() || !stdout().is_terminal() {
        bail!("DFRelay requires an interactive terminal");
    }
    let socket = paths.control_socket();
    if !ipc::daemon_is_running(&socket).await {
        bail!("DFRelay daemon is not running; run `dfr start` or start the system service");
    }
    install_panic_hook();
    logger.app(LogLevel::Info, "TUI client attached");
    let result = client::run(socket, config.language).await;
    logger.flush();
    result
}

fn current_thread_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn daemon_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("dfr-daemon")
        .enable_all()
        .build()
}

async fn serve(config: Config, paths: Paths, logger: Logger) -> anyhow::Result<()> {
    let managed = std::env::var("DFRELAY_SERVICE").as_deref() == Ok("1");
    let service = match ServiceIdentity::from_env() {
        Ok(identity) => identity,
        Err(err) => {
            logger.app(LogLevel::Warn, format!("service identity ignored: {err}"));
            None
        }
    };
    if managed && service.is_none() {
        logger.app(
            LogLevel::Warn,
            "service-managed without a service identity; automatic start/stop/restart is unavailable",
        );
    }
    logger.app(
        LogLevel::Info,
        format!(
            "DFRelay v{} daemon starting{}",
            version::DISPLAY,
            if managed { " (service-managed)" } else { "" }
        ),
    );
    let _daemon_lock = match ipc::acquire_daemon_lock(&paths.data_dir) {
        Ok(lock) => lock,
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
            logger.app(LogLevel::Warn, "daemon already running");
            return Ok(());
        }
        Err(err) => return Err(err.into()),
    };
    let socket = paths.control_socket();
    let listener = match ipc::bind_listener(&socket).await {
        Ok(listener) => listener,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            logger.app(LogLevel::Warn, "daemon already running");
            return Ok(());
        }
        Err(err) => return Err(err.into()),
    };
    if managed {
        if let Err(err) = service::write_marker(&paths.data_dir, service.as_ref()) {
            logger.app(
                LogLevel::Warn,
                format!("write service marker failed: {err}"),
            );
        }
    }
    let mut app = App::new(config, paths, logger).await;
    app.run_daemon(listener, socket, managed, service).await?;
    Ok(())
}

async fn start_daemon(cli: &Cli, paths: &Paths) -> anyhow::Result<()> {
    let socket = paths.control_socket();
    if ipc::daemon_is_running(&socket).await {
        let status = match query_daemon_status(
            &socket,
            "query DFRelay daemon status; the daemon is running but did not answer (try `dfr restart`)",
        )
        .await?
        {
            DaemonQuery::Running(status) => *status,
            DaemonQuery::Outdated(daemon_protocol) => bail!(
                "DFRelay daemon protocol {daemon_protocol} is outdated; run `dfr restart` to replace it"
            ),
        };
        if status.proxy != ProxyStatus::Running {
            let ack = ipc::control_start(&socket)
                .await
                .context("request proxy start")?;
            if !ack.ok {
                bail!("{}", ack.message);
            }
            println!("{}", ack.message);
        } else {
            println!("DFRelay is already running.");
        }
        return Ok(());
    }

    if start_marked_service_if_marked(
        paths,
        &socket,
        ServiceAction::Start,
        "start",
        "did not expose its control socket; try `dfr restart`",
    )
    .await?
    {
        return Ok(());
    }

    spawn_daemon_and_report(cli, paths, "DFRelay started; run `dfr` to attach.").await
}

async fn stop_daemon(paths: &Paths) -> anyhow::Result<()> {
    let socket = paths.control_socket();
    if !ipc::daemon_is_running(&socket).await {
        if let Some(marker) = service_marker(paths)? {
            let identity = service_identity(marker)?;
            match service::control(&identity, ServiceAction::Stop, None) {
                Ok(report) => {
                    if matches!(report, ServiceReport::NotRunning) {
                        println!("DFRelay is not running.");
                    } else {
                        println!("DFRelay stopped via {}.", identity.summary());
                    }
                }
                Err(ServiceError::Missing(_)) => {
                    println!("DFRelay is not running.");
                }
                Err(err) => return Err(err).context("stop DFRelay through the service manager"),
            }
        } else {
            println!("DFRelay is not running.");
        }
        return Ok(());
    }

    let status = match query_daemon_status(
        &socket,
        "query DFRelay daemon status; refusing to stop an unverifiable daemon",
    )
    .await?
    {
        DaemonQuery::Running(status) => *status,
        DaemonQuery::Outdated(daemon_protocol) => {
            return stop_outdated_daemon(paths, daemon_protocol).await;
        }
    };
    if status.managed {
        let Some(identity) = status.service.clone() else {
            bail!(
                "DFRelay is service-managed but has no service identity; stop it with the service manager"
            );
        };
        service::control(&identity, ServiceAction::Stop, Some(status.pid))
            .context("stop DFRelay through the service manager")?;
        wait_for_socket_gone(&socket, Duration::from_secs(20))
            .await
            .with_context(|| {
                format!(
                    "DFRelay service {} did not stop; check the service manager",
                    identity.summary()
                )
            })?;
        println!("DFRelay stopped via {}.", identity.summary());
        return Ok(());
    }

    ipc::control_shutdown(&socket).await?;
    println!("DFRelay stopped.");
    Ok(())
}

async fn restart_daemon(cli: &Cli, paths: &Paths) -> anyhow::Result<()> {
    let socket = paths.control_socket();
    let was_running = ipc::daemon_is_running(&socket).await;
    if was_running {
        let status = match query_daemon_status(
            &socket,
            "query DFRelay daemon status; refusing to restart an unverifiable daemon",
        )
        .await?
        {
            DaemonQuery::Running(status) => *status,
            DaemonQuery::Outdated(daemon_protocol) => {
                return restart_outdated_daemon(cli, paths, daemon_protocol).await;
            }
        };
        if status.managed {
            let Some(identity) = status.service.clone() else {
                bail!(
                    "DFRelay is service-managed but has no service identity; restart it with the service manager"
                );
            };
            let old_pid = status.pid;
            service::control(&identity, ServiceAction::Restart, Some(old_pid))
                .context("restart DFRelay through the service manager")?;
            wait_for_new_daemon(&socket, old_pid, Duration::from_secs(20))
                .await
                .with_context(|| {
                    format!(
                        "DFRelay service {} did not come back with a new daemon; check the service manager",
                        identity.summary()
                    )
                })?;
            println!(
                "DFRelay restarted via {}; run `dfr` to attach.",
                identity.summary()
            );
            report_start(&socket).await;
            return Ok(());
        }
        ipc::control_shutdown(&socket).await?;
        wait_for_daemon_lock(&paths.data_dir, Duration::from_secs(5))
            .await
            .context("wait for the previous DFRelay daemon to exit")?;
        return spawn_daemon_and_report(cli, paths, "DFRelay restarted; run `dfr` to attach.")
            .await;
    }

    if start_marked_service_if_marked(
        paths,
        &socket,
        ServiceAction::Restart,
        "restart",
        "did not start; check the service manager",
    )
    .await?
    {
        return Ok(());
    }

    spawn_daemon_and_report(cli, paths, "DFRelay started; run `dfr` to attach.").await
}

async fn stop_outdated_daemon(paths: &Paths, daemon_protocol: u32) -> anyhow::Result<()> {
    let socket = paths.control_socket();
    if let Some(marker) = service_marker(paths)? {
        let identity = service_identity(marker)?;
        match service::control(&identity, ServiceAction::Stop, None) {
            Ok(ServiceReport::NotRunning) | Err(ServiceError::Missing(_)) => {
                return shutdown_outdated_daemon(&socket, daemon_protocol).await;
            }
            Ok(_) => {}
            Err(err) => return Err(err).context("stop DFRelay through the service manager"),
        }
        wait_for_socket_gone(&socket, Duration::from_secs(20))
            .await
            .with_context(|| {
                format!(
                    "DFRelay service {} did not stop; check the service manager",
                    identity.summary()
                )
            })?;
        println!("DFRelay stopped via {}.", identity.summary());
        return Ok(());
    }
    shutdown_outdated_daemon(&socket, daemon_protocol).await
}

async fn shutdown_outdated_daemon(socket: &Path, daemon_protocol: u32) -> anyhow::Result<()> {
    shutdown_outdated(socket, daemon_protocol).await?;
    println!("DFRelay stopped.");
    Ok(())
}

async fn shutdown_outdated(socket: &Path, daemon_protocol: u32) -> anyhow::Result<()> {
    ipc::shutdown_incompatible(socket, daemon_protocol)
        .await
        .with_context(|| {
            format!(
                "stop the outdated DFRelay daemon (protocol {daemon_protocol}); if it does not exit, terminate the process and run `dfr start`"
            )
        })
}

async fn restart_outdated_daemon(
    cli: &Cli,
    paths: &Paths,
    daemon_protocol: u32,
) -> anyhow::Result<()> {
    let socket = paths.control_socket();
    if let Some(marker) = service_marker(paths)? {
        let identity = service_identity(marker)?;
        match service::control(&identity, ServiceAction::Restart, None) {
            Ok(_) => {
                wait_for_current_daemon(&socket, Duration::from_secs(30))
                    .await
                    .with_context(|| {
                        format!(
                            "DFRelay service {} did not bring up a matching daemon; check that it runs the upgraded binary",
                            identity.summary()
                        )
                    })?;
                println!(
                    "DFRelay restarted via {}; run `dfr` to attach.",
                    identity.summary()
                );
                report_start(&socket).await;
                Ok(())
            }
            Err(ServiceError::Missing(_)) => bail!(
                "an outdated DFRelay daemon (protocol {daemon_protocol}) is running, but service {} is not installed; stop the daemon, run `dfr service forget`, then `dfr start`",
                identity.summary()
            ),
            Err(err) => Err(err).context("restart DFRelay through the service manager"),
        }
    } else {
        shutdown_outdated(&socket, daemon_protocol).await?;
        wait_for_daemon_lock(&paths.data_dir, Duration::from_secs(5))
            .await
            .context("wait for the previous DFRelay daemon to exit")?;
        spawn_daemon_and_report(cli, paths, "DFRelay restarted; run `dfr` to attach.").await
    }
}

async fn service_command(paths: &Paths, action: ServiceCommand) -> anyhow::Result<()> {
    match action {
        ServiceCommand::Forget => {
            if ipc::daemon_is_running(&paths.control_socket()).await {
                bail!("stop the DFRelay daemon before forgetting the service marker");
            }
            if service::remove_marker(&paths.data_dir)? {
                println!("Removed the DFRelay service marker.");
            } else {
                println!("No DFRelay service marker was found.");
            }
            Ok(())
        }
    }
}

fn service_marker(paths: &Paths) -> anyhow::Result<Option<ServiceMarkerState>> {
    service::load_marker(&paths.data_dir).map_err(anyhow::Error::msg)
}

fn service_identity(marker: ServiceMarkerState) -> anyhow::Result<service::ServiceIdentity> {
    match marker {
        ServiceMarkerState::Managed(identity) => Ok(identity),
        ServiceMarkerState::ManagedWithoutIdentity => bail!(
            "DFRelay is service-managed but its service identity is not configured; add DFRELAY_SERVICE_MANAGER/UNIT (and DFRELAY_SERVICE_TARGET for launchd) and restart the service"
        ),
    }
}

fn status_exit_code(status: &DaemonStatus) -> i32 {
    match status.data_plane {
        DataPlaneStatus::Ok => 0,
        DataPlaneStatus::Down => 3,
        DataPlaneStatus::Unverified | DataPlaneStatus::Failed | DataPlaneStatus::Unknown => 4,
    }
}

async fn print_status(paths: &Paths, json: bool, logger: &Logger) -> anyhow::Result<()> {
    let socket = paths.control_socket();
    if !ipc::daemon_is_running(&socket).await {
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "schema_version": view::status_schema_version(),
                    "daemon_running": false,
                    "proxy": "Stopped",
                    "data_plane": "down"
                }))?
            );
        } else {
            println!("DFRelay daemon: not running");
        }
        logger.flush();
        std::process::exit(2);
    }
    let status = ipc::control_status(&socket)
        .await
        .context("query DFRelay daemon status")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        println!("DFRelay daemon: running (pid {})", status.pid);
        if !status.version.is_empty() {
            println!("Version: {}", status.version);
        }
        let mode = if status.managed {
            match &status.service {
                Some(service) => format!("service-managed ({})", service.summary()),
                None => "service-managed".to_string(),
            }
        } else {
            "ad-hoc".to_string()
        };
        println!("Mode: {mode}");
        println!(
            "Proxy: {} (uptime {})",
            proxy_label(&status.proxy),
            format_uptime(status.uptime_secs)
        );
        println!("Data plane: {:?}", status.data_plane);
        println!("Node: {}", status.current_node.as_deref().unwrap_or("-"));
        println!(
            "Listen: {}",
            if status.listen.is_empty() {
                "-"
            } else {
                status.listen.as_str()
            }
        );
        if let Some(saved_at) = status.last_good_saved_at.as_deref() {
            println!("Last known good: {saved_at}");
        }
        if status.restart_degraded {
            println!(
                "Recovery: degraded (attempt {}; next in {})",
                status.restart_attempts,
                status
                    .next_restart_in_secs
                    .map(format_uptime)
                    .unwrap_or_else(|| "-".to_string())
            );
        }
    }
    logger.flush();
    std::process::exit(status_exit_code(&status));
}

async fn report_start(socket: &Path) {
    match wait_for_proxy(socket, Duration::from_secs(20)).await {
        Some(status) if status.proxy == ProxyStatus::Running => {
            println!("Proxy started.");
        }
        Some(status) => {
            println!("Daemon started; proxy is {}.", proxy_label(&status.proxy));
        }
        None => println!("Daemon started; proxy is starting."),
    }
}

async fn wait_for_socket(socket: &Path, timeout: Duration) -> anyhow::Result<()> {
    poll_until(timeout, Duration::from_millis(100), || async move {
        ipc::daemon_is_running(socket).await.then_some(())
    })
    .await
    .ok_or_else(|| anyhow::anyhow!("DFRelay daemon did not start; check the log directory"))
}

async fn wait_for_socket_gone(socket: &Path, timeout: Duration) -> anyhow::Result<()> {
    poll_until(timeout, Duration::from_millis(100), || async move {
        (!ipc::daemon_is_running(socket).await).then_some(())
    })
    .await
    .ok_or_else(|| {
        anyhow::anyhow!("DFRelay daemon is still running after the service stop request")
    })
}

async fn poll_until<T, F, Fut>(timeout: Duration, interval: Duration, mut probe: F) -> Option<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = probe().await {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(interval).await;
    }
}

async fn start_marked_service_if_marked(
    paths: &Paths,
    socket: &Path,
    action: ServiceAction,
    verb: &str,
    failure: &str,
) -> anyhow::Result<bool> {
    let Some(marker) = service_marker(paths)? else {
        return Ok(false);
    };
    let identity = service_identity(marker)?;
    let wait_context = format!("DFRelay service {} {failure}", identity.summary());
    start_marked_service(socket, identity, action, verb, wait_context).await?;
    Ok(true)
}

async fn start_marked_service(
    socket: &Path,
    identity: ServiceIdentity,
    action: ServiceAction,
    verb: &str,
    wait_context: String,
) -> anyhow::Result<()> {
    service::control(&identity, action, None)
        .with_context(|| format!("{verb} DFRelay through the service manager"))?;
    wait_for_socket(socket, Duration::from_secs(20))
        .await
        .with_context(|| wait_context)?;
    println!(
        "DFRelay started via {}; run `dfr` to attach.",
        identity.summary()
    );
    report_start(socket).await;
    Ok(())
}

async fn wait_for_daemon_lock(data_dir: &Path, timeout: Duration) -> anyhow::Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        match ipc::acquire_daemon_lock(data_dir) {
            Ok(lock) => {
                drop(lock);
                return Ok(());
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    bail!("DFRelay daemon did not release its startup lock");
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(err) => return Err(err.into()),
        }
    }
}

async fn wait_for_new_daemon(
    socket: &Path,
    old_pid: u32,
    timeout: Duration,
) -> anyhow::Result<DaemonStatus> {
    poll_until(timeout, Duration::from_millis(100), || async move {
        match ipc::control_status(socket).await {
            Ok(status) if status.pid != old_pid => Some(status),
            _ => None,
        }
    })
    .await
    .ok_or_else(|| {
        anyhow::anyhow!("DFRelay daemon did not restart (pid {old_pid} is still reported)")
    })
}

async fn wait_for_current_daemon(socket: &Path, timeout: Duration) -> anyhow::Result<DaemonStatus> {
    let last_mismatch = std::cell::Cell::new(None);
    let last_mismatch = &last_mismatch;
    let status = poll_until(timeout, Duration::from_millis(100), || async move {
        match ipc::control_status(socket).await {
            Ok(status) => Some(status),
            Err(err) => {
                if let Some(daemon_protocol) = ipc::protocol_mismatch(&err) {
                    last_mismatch.set(Some(daemon_protocol));
                }
                None
            }
        }
    })
    .await;
    match status {
        Some(status) => Ok(status),
        None => match last_mismatch.get() {
            Some(daemon_protocol) => bail!(
                "DFRelay daemon is still reporting outdated protocol {daemon_protocol}; the service likely runs an older binary"
            ),
            None => bail!("DFRelay daemon did not come up after the service restart"),
        },
    }
}

async fn wait_for_proxy(socket: &Path, timeout: Duration) -> Option<DaemonStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(status) = ipc::control_status(socket).await {
            if matches!(&status.proxy, ProxyStatus::Running | ProxyStatus::Failed) {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return Some(status);
            }
        } else if Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn proxy_label(status: &ProxyStatus) -> &'static str {
    status.label(Lang::En.text())
}

fn format_uptime(secs: u64) -> String {
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), DisableBracketedPaste, LeaveAlternateScreen, Show);
        default_hook(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(args)
    }

    #[test]
    fn default_command_is_tui() {
        let cli = parse(&["dfr"]).unwrap();
        assert!(cli.command.is_none());
    }

    #[test]
    fn lifecycle_subcommands_parse() {
        for (arg, expected) in [
            ("start", "start"),
            ("stop", "stop"),
            ("restart", "restart"),
            ("status", "status"),
            ("serve", "serve"),
        ] {
            let cli = parse(&["dfr", arg]).unwrap();
            let actual = match cli.command.unwrap() {
                Command::Start => "start",
                Command::Stop => "stop",
                Command::Restart => "restart",
                Command::Status { .. } => "status",
                Command::Serve => "serve",
                Command::Service { .. } => "service",
            };
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn service_forget_subcommand_parses() {
        let cli = parse(&["dfr", "service", "forget"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Service {
                action: ServiceCommand::Forget
            })
        ));
    }

    #[test]
    fn update_subcommand_is_rejected() {
        assert!(parse(&["dfr", "update"]).is_err());
        assert!(parse(&["dfr", "update", "check"]).is_err());
    }

    #[test]
    fn old_flags_are_rejected() {
        for arg in [
            "--daemon",
            "--stop",
            "--restart",
            "--internal-daemon",
            "--data-dir",
        ] {
            assert!(parse(&["dfr", arg]).is_err(), "{arg} should be rejected");
        }
    }

    #[test]
    fn global_paths_apply_to_subcommands() {
        let cli = parse(&["dfr", "serve", "--config", "/tmp/a.toml"]).unwrap();
        assert_eq!(cli.config, Some(PathBuf::from("/tmp/a.toml")));
        assert!(matches!(cli.command, Some(Command::Serve)));

        let cli = parse(&["dfr", "--data", "/tmp/data", "start"]).unwrap();
        assert_eq!(cli.data_dir, Some(PathBuf::from("/tmp/data")));
        assert!(matches!(cli.command, Some(Command::Start)));
    }

    #[test]
    fn short_path_flags_apply_to_subcommands() {
        let cli = parse(&["dfr", "status", "-c", "/tmp/a.toml"]).unwrap();
        assert_eq!(cli.config, Some(PathBuf::from("/tmp/a.toml")));
        assert!(matches!(cli.command, Some(Command::Status { json: false })));

        let cli = parse(&["dfr", "-d", "/tmp/data", "stop"]).unwrap();
        assert_eq!(cli.data_dir, Some(PathBuf::from("/tmp/data")));
        assert!(matches!(cli.command, Some(Command::Stop)));
    }

    #[test]
    fn status_json_flag_parses() {
        let cli = parse(&["dfr", "status", "--json"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Status { json: true })));
    }

    #[test]
    fn status_exit_codes_distinguish_health_states() {
        let status = |data_plane: &str| -> DaemonStatus {
            serde_json::from_value(serde_json::json!({
                "pid": 1,
                "managed": false,
                "proxy": "Running",
                "uptime_secs": 0,
                "listen": "",
                "current_node": null,
                "data_plane": data_plane
            }))
            .unwrap()
        };
        assert_eq!(status_exit_code(&status("ok")), 0);
        assert_eq!(status_exit_code(&status("down")), 3);
        assert_eq!(status_exit_code(&status("unverified")), 4);
        assert_eq!(status_exit_code(&status("failed")), 4);
    }

    #[test]
    fn uptime_formats_hours_only_when_needed() {
        assert_eq!(format_uptime(9), "00:09");
        assert_eq!(format_uptime(61), "01:01");
        assert_eq!(format_uptime(3601), "01:00:01");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn daemon_lock_wait_returns_after_release() {
        let dir = tempfile::TempDir::new().unwrap();
        let lock = ipc::acquire_daemon_lock(dir.path()).unwrap();
        let waiter = tokio::spawn({
            let dir = dir.path().to_path_buf();
            async move { wait_for_daemon_lock(&dir, Duration::from_secs(2)).await }
        });
        tokio::time::sleep(Duration::from_millis(150)).await;
        drop(lock);
        waiter.await.unwrap().unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn daemon_lock_wait_times_out_when_held() {
        let dir = tempfile::TempDir::new().unwrap();
        let _lock = ipc::acquire_daemon_lock(dir.path()).unwrap();
        let err = wait_for_daemon_lock(dir.path(), Duration::from_millis(150))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("did not release"), "{err}");
    }
}
