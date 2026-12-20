use std::io::{BufWriter, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;

use crate::config::{Config, Paths};
use crate::fsutil;
use crate::logging::{LogLevel, Logger};
use crate::subscription::model::Node;

use super::binary::BinaryManager;
use super::clash::ClashClient;
use super::config_gen::{self, ConfigGenError};

const CLASH_READY_TIMEOUT: Duration = Duration::from_secs(5);
const EGRESS_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const EGRESS_RESPONSE_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone)]
pub struct ClashApiInfo {
    pub port: u16,
    pub secret: String,
}

pub struct RunningProxy {
    pub child: Child,
    pub pid: u32,
    pub clash_client: ClashClient,
    pub listen_v4: String,
    pub port: u16,
    pub ipv6: bool,
    pub lan_auth: Option<(String, String)>,
    pub egress_verified: bool,
    signal: ChildSignal,
    state_path: Option<std::path::PathBuf>,
    log_tasks: Vec<JoinHandle<()>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ChildState {
    pid: u32,
    start_time: (u64, u64),
}

struct ChildSignal {
    pid: u32,
    #[cfg(target_os = "linux")]
    pidfd: std::os::fd::RawFd,
    #[cfg(unix)]
    start_time: Option<(u64, u64)>,
}

impl ChildSignal {
    fn new(pid: u32) -> Self {
        #[cfg(target_os = "linux")]
        let pidfd = {
            if pid == 0 {
                -1
            } else {
                // SAFETY: pidfd_open only observes the existing child pid and allocates no memory.
                let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) }
                    as std::os::fd::RawFd;
                if fd >= 0 {
                    // SAFETY: fd is a descriptor owned by this process; fcntl does not retain it.
                    unsafe {
                        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                    }
                }
                fd
            }
        };
        Self {
            pid,
            #[cfg(target_os = "linux")]
            pidfd,
            #[cfg(unix)]
            start_time: process_start_time(pid),
        }
    }

    fn terminate(&self) -> std::io::Result<()> {
        #[cfg(target_os = "linux")]
        if self.pidfd >= 0 {
            // SAFETY: pidfd refers to the spawned child and the null siginfo pointer is allowed.
            let result = unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    self.pidfd,
                    libc::SIGTERM,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            };
            if result == 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            return Err(err);
        }
        if self.pid == 0 {
            return Ok(());
        }
        #[cfg(unix)]
        if self
            .start_time
            .is_some_and(|start| process_start_time(self.pid) != Some(start))
        {
            return Ok(());
        }
        // SAFETY: kill has no memory-safety preconditions. The fallback path
        // verifies the process start time first to close the pid-reuse window.
        let result = unsafe { libc::kill(self.pid as libc::pid_t, libc::SIGTERM) };
        if result == 0 {
            Ok(())
        } else {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(err)
            }
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for ChildSignal {
    fn drop(&mut self) {
        if self.pidfd >= 0 {
            // SAFETY: pidfd is owned by this value and is not used after close.
            unsafe {
                libc::close(self.pidfd);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn configure_parent_death_signal(command: &mut Command) {
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: this closure runs in the forked child before exec and only invokes
    // async-signal-safe syscalls/getpid; it allocates no heap memory.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

#[cfg(target_os = "macos")]
fn process_start_time(pid: u32) -> Option<(u64, u64)> {
    if pid == 0 {
        return None;
    }
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>();
    // SAFETY: info points to a writable proc_bsdinfo and the size matches its layout.
    let result = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size as libc::c_int,
        )
    };
    if result == size as libc::c_int {
        // SAFETY: proc_pidinfo reported that it filled the whole structure.
        let info = unsafe { info.assume_init() };
        Some((info.pbi_start_tvsec, info.pbi_start_tvusec))
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn process_start_time(pid: u32) -> Option<(u64, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let end = stat.rfind(')')?;
    let fields: Vec<&str> = stat[end + 1..].split_whitespace().collect();
    let ticks = fields.get(19)?.parse::<u64>().ok()?;
    Some((ticks, 0))
}

#[cfg(unix)]
fn is_expected_process(pid: u32, start_time: (u64, u64)) -> bool {
    if pid == 0 || process_start_time(pid) != Some(start_time) {
        return false;
    }
    // SAFETY: signal 0 only checks existence and permissions.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[cfg(unix)]
async fn cleanup_orphan(paths: &Paths, logger: &Logger) {
    let path = paths.child_state();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let state = match serde_json::from_str::<ChildState>(&text) {
        Ok(state) => state,
        Err(_) => {
            let _ = std::fs::remove_file(&path);
            logger.app(
                LogLevel::Warn,
                "removed an invalid sing-box child-state file",
            );
            return;
        }
    };
    if !is_expected_process(state.pid, state.start_time) {
        let _ = std::fs::remove_file(&path);
        return;
    }
    logger.app(
        LogLevel::Warn,
        format!(
            "terminating orphaned sing-box process {} from a previous daemon",
            state.pid
        ),
    );
    // SAFETY: pid identity was verified by process start time before signalling.
    unsafe { libc::kill(state.pid as libc::pid_t, libc::SIGTERM) };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if !is_expected_process(state.pid, state.start_time) {
            let _ = std::fs::remove_file(&path);
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    logger.app(
        LogLevel::Warn,
        format!("forcing orphaned sing-box process {} to exit", state.pid),
    );
    // SAFETY: pid identity was verified again above and the process ignored SIGTERM.
    unsafe { libc::kill(state.pid as libc::pid_t, libc::SIGKILL) };
    let _ = std::fs::remove_file(&path);
}

#[cfg(not(unix))]
async fn cleanup_orphan(_paths: &Paths, _logger: &Logger) {}

#[cfg(unix)]
fn record_child_state(paths: &Paths, pid: u32) -> Option<std::path::PathBuf> {
    let start_time = process_start_time(pid)?;
    let path = paths.child_state();
    let state = ChildState { pid, start_time };
    let text = serde_json::to_vec(&state).ok()?;
    fsutil::write_private_atomic(&path, &text).ok()?;
    Some(path)
}

#[cfg(not(unix))]
fn record_child_state(_paths: &Paths, _pid: u32) -> Option<std::path::PathBuf> {
    None
}

#[derive(Debug, thiserror::Error)]
pub enum SupervisorError {
    #[error("no nodes available")]
    NoNodes,
    #[error("sing-box binary not found")]
    BinaryMissing,
    #[error("port {port} is not available: {reason}")]
    Port { port: u16, reason: String },
    #[error("config generation failed: {0}")]
    Config(#[from] ConfigGenError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("sing-box check failed: {0}")]
    Check(String),
    #[error("sing-box failed to become healthy: {0}")]
    Health(String),
}

pub async fn preflight(
    paths: &Paths,
    config: &Config,
    nodes: &[Node],
    preferred: Option<&str>,
) -> Result<(), SupervisorError> {
    if nodes.is_empty() {
        return Err(SupervisorError::NoNodes);
    }
    let binary = BinaryManager::new(paths.clone())
        .locate()
        .ok_or(SupervisorError::BinaryMissing)?;
    // The old proxy may still hold the mixed port, so preflight can only validate the configured
    // IPv6 shape; the final start probes actual availability after the old instance stops.
    let (generated, _, _) = build_generated(paths, config, nodes, config.enable_ipv6, preferred)?;
    let candidate = write_candidate(paths, &generated, "json.preflight")?;
    let result = check_config(&binary, &candidate).await;
    let _ = std::fs::remove_file(&candidate);
    result
}

fn build_generated(
    paths: &Paths,
    config: &Config,
    nodes: &[Node],
    ipv6_available: bool,
    preferred: Option<&str>,
) -> Result<(serde_json::Value, u16, String), SupervisorError> {
    let clash_port = allocate_clash_port(config.port)?;
    let secret = random_secret();
    let generated = config_gen::generate_with_selection(
        config,
        nodes,
        ipv6_available,
        clash_port,
        &secret,
        &paths.cache_file(),
        preferred,
    )?;
    Ok((generated, clash_port, secret))
}

fn write_candidate(
    paths: &Paths,
    generated: &serde_json::Value,
    suffix: &str,
) -> Result<std::path::PathBuf, SupervisorError> {
    fsutil::ensure_owned_private_dir(&paths.runtime_dir)?;
    let candidate = paths.runtime_config().with_extension(suffix);
    let mut file = fsutil::open_private_file(&candidate, false)?;
    {
        let mut writer = BufWriter::new(&mut file);
        serde_json::to_writer_pretty(&mut writer, generated)?;
        writer.flush()?;
    }
    file.sync_all()?;
    Ok(candidate)
}

async fn check_config(binary: &Path, config: &Path) -> Result<(), SupervisorError> {
    crate::singbox::binary::run_cli_check(binary, config, Duration::from_secs(15))
        .await
        .map_err(SupervisorError::Check)
}

pub async fn start(
    paths: &Paths,
    config: &Config,
    nodes: &[Node],
    logger: &Logger,
    preferred: Option<&str>,
) -> Result<RunningProxy, SupervisorError> {
    // Clean up any orphan from a previous daemon before any early return so a
    // missing binary or empty node set cannot leave the old child running.
    cleanup_orphan(paths, logger).await;
    if nodes.is_empty() {
        return Err(SupervisorError::NoNodes);
    }
    let binary = BinaryManager::new(paths.clone())
        .locate()
        .ok_or(SupervisorError::BinaryMissing)?;

    let port = config.port;
    let listen_v4 = if config.allow_lan {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    TcpListener::bind((listen_v4, port)).map_err(|err| SupervisorError::Port {
        port,
        reason: err.to_string(),
    })?;
    let ipv6_available =
        config.enable_ipv6 && TcpListener::bind((Ipv6Addr::LOCALHOST, port)).is_ok();
    if config.enable_ipv6 && !ipv6_available {
        logger.app(
            LogLevel::Warn,
            format!("IPv6 loopback :{port} unavailable; starting IPv4-only"),
        );
    }

    let (generated, clash_port, secret) =
        build_generated(paths, config, nodes, ipv6_available, preferred)?;
    let candidate = write_candidate(paths, &generated, "json.candidate")?;

    if let Err(err) = check_config(&binary, &candidate).await {
        let _ = std::fs::remove_file(&candidate);
        return Err(err);
    }
    let runtime_config = paths.runtime_config();
    if let Err(err) = std::fs::rename(&candidate, &runtime_config) {
        let _ = std::fs::remove_file(&candidate);
        return Err(SupervisorError::Io(err));
    }

    if config.allow_lan {
        logger.app(
            LogLevel::Warn,
            format!("LAN access enabled: mixed proxy listens on 0.0.0.0:{port}"),
        );
    }
    logger.app(
        LogLevel::Info,
        format!(
            "starting sing-box on {}:{} (clash api 127.0.0.1:{})",
            listen_v4, port, clash_port
        ),
    );
    let mut command = Command::new(&binary);
    command
        .args(["run", "-c"])
        .arg(&runtime_config)
        .arg("-D")
        .arg(&paths.data_dir)
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "linux")]
    configure_parent_death_signal(&mut command);
    let mut child = command.spawn()?;
    let pid = child.id().unwrap_or(0);
    let state_path = record_child_state(paths, pid);
    if state_path.is_none() {
        logger.app(
            LogLevel::Warn,
            "record sing-box child state failed; orphan cleanup may miss this process",
        );
    }
    let signal = ChildSignal::new(pid);
    let mut log_tasks = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        log_tasks.push(spawn_log_reader(stdout, logger.clone()));
    }
    if let Some(stderr) = child.stderr.take() {
        log_tasks.push(spawn_log_reader(stderr, logger.clone()));
    }

    if let Err(err) = wait_healthy(port, &mut child).await {
        let _ = child.kill().await;
        remove_child_state(state_path.as_deref());
        for task in log_tasks {
            task.abort();
        }
        logger.singbox(LogLevel::Error, format!("startup failed: {err}"));
        return Err(err);
    }
    let clash = ClashApiInfo {
        port: clash_port,
        secret,
    };
    let clash_client = match wait_clash_ready(&clash).await {
        Ok(client) => client,
        Err(err) => {
            let _ = child.kill().await;
            remove_child_state(state_path.as_deref());
            for task in log_tasks {
                task.abort();
            }
            logger.singbox(LogLevel::Error, format!("startup failed: {err}"));
            return Err(err);
        }
    };
    let lan_auth = config
        .lan_auth()
        .map(|(username, password)| (username.to_string(), password.to_string()));
    let targets = crate::config::probe_targets(&config.test_url);
    let egress_verified = match verify_egress(port, lan_auth.as_ref(), &targets).await {
        Ok(verified) => verified,
        Err(err) => {
            let _ = child.kill().await;
            remove_child_state(state_path.as_deref());
            for task in log_tasks {
                task.abort();
            }
            logger.singbox(LogLevel::Error, format!("startup failed: {err}"));
            return Err(SupervisorError::Health(err));
        }
    };
    if !egress_verified {
        logger.app(
            LogLevel::Warn,
            "mixed proxy started but the egress canary failed; plan remains unverified",
        );
    }

    logger.app(LogLevel::Info, format!("sing-box started (pid {pid})"));
    Ok(RunningProxy {
        child,
        pid,
        clash_client,
        listen_v4: listen_v4.to_string(),
        port,
        ipv6: ipv6_available,
        lan_auth,
        egress_verified,
        signal,
        state_path,
        log_tasks,
    })
}

fn remove_child_state(path: Option<&Path>) {
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
}

async fn wait_clash_ready(clash: &ClashApiInfo) -> Result<ClashClient, SupervisorError> {
    let client = ClashClient::new(clash.port, clash.secret.clone());
    let deadline = tokio::time::Instant::now() + CLASH_READY_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(SupervisorError::Health(
                "Clash API did not become ready".to_string(),
            ));
        }
        let attempt =
            tokio::time::timeout(remaining.min(Duration::from_secs(2)), client.proxies()).await;
        if matches!(attempt, Ok(Ok(_))) {
            return Ok(client);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn verify_egress(
    port: u16,
    auth: Option<&(String, String)>,
    targets: &[String],
) -> Result<bool, String> {
    let mut seen = std::collections::HashSet::new();
    for target in targets {
        if !seen.insert(target.as_str()) {
            continue;
        }
        match proxy_connect_probe(port, auth, target).await {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(err) if err.contains("authentication") => return Err(err),
            Err(_) => {}
        }
    }
    Ok(false)
}

async fn proxy_connect_probe(
    port: u16,
    auth: Option<&(String, String)>,
    target: &str,
) -> Result<bool, String> {
    let url = url::Url::parse(target).map_err(|_| "invalid canary URL".to_string())?;
    let host = url
        .host_str()
        .ok_or_else(|| "canary URL has no host".to_string())?;
    let target_port = url
        .port_or_known_default()
        .ok_or_else(|| "canary URL has no port".to_string())?;
    let authority = if host.contains(':') {
        format!("[{host}]:{target_port}")
    } else {
        format!("{host}:{target_port}")
    };
    let mut request =
        format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: dfrelay\r\n");
    if let Some((username, password)) = auth {
        let credentials = base64::engine::general_purpose::STANDARD
            .encode(format!("{username}:{password}").as_bytes());
        request.push_str(&format!("Proxy-Authorization: Basic {credentials}\r\n"));
    }
    request.push_str("\r\n");

    let mut stream = tokio::time::timeout(
        EGRESS_CONNECT_TIMEOUT,
        tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)),
    )
    .await
    .map_err(|_| "mixed proxy connect timed out".to_string())?
    .map_err(|err| format!("mixed proxy connect failed: {err}"))?;
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|err| format!("mixed proxy write failed: {err}"))?;

    let status = tokio::time::timeout(EGRESS_RESPONSE_TIMEOUT, async {
        let mut buffer = Vec::with_capacity(1024);
        let mut chunk = [0u8; 512];
        loop {
            let read = stream
                .read(&mut chunk)
                .await
                .map_err(|err| format!("mixed proxy read failed: {err}"))?;
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if buffer.windows(4).any(|window| window == b"\r\n\r\n") || buffer.len() >= 8192 {
                break;
            }
        }
        parse_proxy_status(&buffer)
    })
    .await
    .map_err(|_| "mixed proxy response timed out".to_string())??;
    if status == 407 {
        return Err("mixed proxy authentication failed".to_string());
    }
    Ok(status == 200)
}

fn parse_proxy_status(response: &[u8]) -> Result<u16, String> {
    let text = std::str::from_utf8(response).map_err(|_| "invalid proxy response".to_string())?;
    let line = text
        .lines()
        .next()
        .ok_or_else(|| "empty proxy response".to_string())?;
    let mut parts = line.split_whitespace();
    let protocol = parts.next().unwrap_or_default();
    if !protocol.starts_with("HTTP/") {
        return Err("invalid proxy status line".to_string());
    }
    parts
        .next()
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| "proxy status code missing".to_string())
}

pub async fn stop(mut proxy: RunningProxy, logger: &Logger) {
    let already_exited = matches!(proxy.child.try_wait(), Ok(Some(_)));
    if !already_exited {
        if let Err(err) = proxy.signal.terminate() {
            logger.app(
                LogLevel::Warn,
                format!("send SIGTERM to sing-box failed: {err}"),
            );
        }
    }
    let waited = tokio::time::timeout(Duration::from_secs(5), proxy.child.wait()).await;
    let mut stopped = matches!(waited, Ok(Ok(_)));
    if !stopped {
        if let Err(err) = proxy.child.kill().await {
            logger.app(
                LogLevel::Warn,
                format!("forced kill of sing-box failed: {err}"),
            );
        }
        stopped = matches!(proxy.child.try_wait(), Ok(Some(_)));
    }
    for task in proxy.log_tasks {
        task.abort();
    }
    if stopped {
        remove_child_state(proxy.state_path.as_deref());
        logger.app(LogLevel::Info, "sing-box stopped");
    } else {
        logger.app(LogLevel::Warn, "sing-box stop unconfirmed");
    }
}

fn spawn_log_reader<R>(reader: R, logger: Logger) -> JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    let (level, message) = crate::logging::parse_singbox_line(&line);
                    if message.is_empty() {
                        continue;
                    }
                    logger.singbox(level.unwrap_or(LogLevel::Info), message);
                }
                Ok(None) => break,
                Err(err) => {
                    logger.singbox(LogLevel::Warn, format!("sing-box log read failed: {err}"));
                    break;
                }
            }
        }
    })
}

async fn wait_healthy(port: u16, child: &mut Child) -> Result<(), SupervisorError> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(SupervisorError::Health(format!(
                "exited early with {status}"
            )));
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let attempt = tokio::time::timeout(
            remaining.min(Duration::from_millis(300)),
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)),
        )
        .await;
        if matches!(attempt, Ok(Ok(_))) {
            return Ok(());
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::time::sleep(remaining.min(Duration::from_millis(250))).await;
    }
    Err(SupervisorError::Health(
        "mixed port did not become reachable".to_string(),
    ))
}

fn allocate_clash_port(proxy_port: u16) -> Result<u16, SupervisorError> {
    for _ in 0..10 {
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|err| SupervisorError::Port {
                port: 0,
                reason: err.to_string(),
            })?;
        let port = listener
            .local_addr()
            .map_err(|err| SupervisorError::Port {
                port: 0,
                reason: err.to_string(),
            })?
            .port();
        if port != proxy_port {
            return Ok(port);
        }
    }
    Err(SupervisorError::Port {
        port: 0,
        reason: "could not allocate clash api port".to_string(),
    })
}

fn random_secret() -> String {
    let mut bytes = [0u8; 16];
    let rng = SystemRandom::new();
    rng.fill(&mut bytes).expect("system RNG");
    crate::hex::encode(&bytes)
}

#[cfg(test)]
pub(crate) fn test_running_proxy(port: u16) -> RunningProxy {
    let child = tokio::process::Command::new("sleep")
        .arg("30")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn sleep");
    let pid = child.id().unwrap_or(0);
    RunningProxy {
        child,
        pid,
        clash_client: ClashClient::new(1, "test-secret"),
        listen_v4: "127.0.0.1".to_string(),
        port,
        ipv6: false,
        lan_auth: None,
        egress_verified: false,
        signal: ChildSignal::new(pid),
        state_path: None,
        log_tasks: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::process::Command as StdCommand;

    #[test]
    fn secret_is_32_hex_chars() {
        let secret = random_secret();
        assert_eq!(secret.len(), 32);
        assert!(secret.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn parses_mixed_proxy_connect_status() {
        assert_eq!(
            parse_proxy_status(b"HTTP/1.1 200 Connection established\r\n\r\n").unwrap(),
            200
        );
        assert_eq!(
            parse_proxy_status(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").unwrap(),
            502
        );
        assert!(parse_proxy_status(b"garbage").is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn malformed_child_state_is_removed_without_signalling() {
        use tempfile::TempDir;
        let dir = TempDir::new().unwrap();
        let paths = test_paths(dir.path());
        paths.ensure().unwrap();
        std::fs::write(paths.child_state(), b"not json").unwrap();
        let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
        cleanup_orphan(&paths, &logger).await;
        assert!(!paths.child_state().exists());
    }

    #[test]
    fn clash_port_is_allocated() {
        let port = allocate_clash_port(12000).unwrap();
        assert!(port > 0);
        assert_ne!(port, 12000);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn preflight_checks_the_generated_config() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
            bin_dir: dir.path().join("bin"),
            cache_dir: dir.path().join("cache"),
            runtime_dir: dir.path().join("runtime"),
            logs_dir: dir.path().join("logs"),
            inbox_dir: dir.path().join("inbox"),
        };
        paths.ensure().unwrap();
        let binary = paths.binary();
        fs::write(&binary, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();

        let node = Node::new(
            "node".to_string(),
            "test".to_string(),
            "shadowsocks".to_string(),
            "example.com".to_string(),
            443,
            serde_json::json!({
                "type": "shadowsocks",
                "server": "example.com",
                "server_port": 443,
                "method": "aes-128-gcm",
                "password": "secret"
            }),
        );
        let config = Config::default();
        assert!(
            preflight(&paths, &config, std::slice::from_ref(&node), None)
                .await
                .is_ok()
        );

        fs::write(&binary, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            preflight(&paths, &config, &[node], None).await,
            Err(SupervisorError::Check(_))
        ));
    }

    #[cfg(unix)]
    fn test_paths(dir: &Path) -> Paths {
        Paths {
            config_file: dir.join("config.toml"),
            data_dir: dir.to_path_buf(),
            bin_dir: dir.join("bin"),
            cache_dir: dir.join("cache"),
            runtime_dir: dir.join("runtime"),
            logs_dir: dir.join("logs"),
            inbox_dir: dir.join("inbox"),
        }
    }

    #[cfg(unix)]
    fn test_node() -> Node {
        Node::new(
            "node".to_string(),
            "test".to_string(),
            "shadowsocks".to_string(),
            "example.com".to_string(),
            443,
            serde_json::json!({
                "type": "shadowsocks",
                "server": "example.com",
                "server_port": 443,
                "method": "aes-128-gcm",
                "password": "secret"
            }),
        )
    }

    #[cfg(unix)]
    fn free_port() -> u16 {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    #[cfg(unix)]
    fn fake_server_script() -> &'static str {
        r#"#!/bin/sh
if [ "$1" = version ]; then echo "sing-box version 1.14.4"; exit 0; fi
if [ "$1" = check ]; then exit 0; fi
exec python3 -c 'import json,socket,sys,threading,time
c=json.load(open(sys.argv[1]))
p=[i["listen_port"] for i in c["inbounds"] if i["type"]=="mixed"][0]
clash=int(c["experimental"]["clash_api"]["external_controller"].split(":")[-1])
def serve(port, handler):
 s=socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
 s.bind(("127.0.0.1", port)); s.listen(32)
 def loop():
  while True:
   conn,_=s.accept(); threading.Thread(target=handler,args=(conn,),daemon=True).start()
 threading.Thread(target=loop,daemon=True).start()
def mixed(conn):
 try:
  data=conn.recv(8192)
  if data.startswith(b"CONNECT"):
   conn.sendall(b"HTTP/1.1 200 Connection established\r\n\r\n")
  else:
   conn.sendall(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
 except OSError: pass
 finally: conn.close()
def api(conn):
 try:
  conn.recv(8192); body=b"{\"proxies\":{}}"
  conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: "+str(len(body)).encode()+b"\r\n\r\n"+body)
 except OSError: pass
 finally: conn.close()
serve(p,mixed); serve(clash,api); time.sleep(30)' "$3"
"#
    }

    #[cfg(unix)]
    fn install_fake_binary(paths: &Paths, script: &str) {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        fs::write(paths.binary(), script).unwrap();
        fs::set_permissions(paths.binary(), fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn starts_and_stops_a_fake_sing_box() {
        let has_python = StdCommand::new("python3")
            .arg("--version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        if !has_python {
            eprintln!("skipping fake sing-box lifecycle test: python3 is unavailable");
            return;
        }

        let dir = tempfile::TempDir::new().unwrap();
        let paths = test_paths(dir.path());
        paths.ensure().unwrap();
        install_fake_binary(&paths, fake_server_script());
        let port = free_port();
        let config = Config {
            port,
            enable_ipv6: false,
            ..Config::default()
        };
        let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();

        let proxy = start(&paths, &config, &[test_node()], &logger, None)
            .await
            .unwrap();
        assert_eq!(proxy.port, port);
        assert_eq!(proxy.listen_v4, "127.0.0.1");
        assert!(!proxy.ipv6);
        assert!(proxy.pid > 0);
        assert!(paths.runtime_config().is_file());

        stop(proxy, &logger).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn occupied_proxy_port_is_reported_before_spawn() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = test_paths(dir.path());
        paths.ensure().unwrap();
        install_fake_binary(&paths, "#!/bin/sh\nexit 0\n");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let config = Config {
            port,
            enable_ipv6: false,
            ..Config::default()
        };

        let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
        let result = start(&paths, &config, &[test_node()], &logger, None).await;

        assert!(matches!(
            result,
            Err(SupervisorError::Port { port: reported, .. }) if reported == port
        ));
        drop(listener);
    }
}
