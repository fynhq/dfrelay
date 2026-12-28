use std::io::{BufWriter, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOutcome {
    Confirmed,
    Unconfirmed,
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
        abort_startup(
            &mut child,
            state_path.as_deref(),
            &mut log_tasks,
            logger,
            err.to_string(),
        )
        .await;
        return Err(err);
    }
    let clash = ClashApiInfo {
        port: clash_port,
        secret,
    };
    let clash_client = match wait_clash_ready(&clash).await {
        Ok(client) => client,
        Err(err) => {
            abort_startup(
                &mut child,
                state_path.as_deref(),
                &mut log_tasks,
                logger,
                err.to_string(),
            )
            .await;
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
            abort_startup(
                &mut child,
                state_path.as_deref(),
                &mut log_tasks,
                logger,
                err.clone(),
            )
            .await;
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

async fn abort_startup(
    child: &mut Child,
    state_path: Option<&Path>,
    log_tasks: &mut Vec<JoinHandle<()>>,
    logger: &Logger,
    message: String,
) {
    let _ = child.kill().await;
    remove_child_state(state_path);
    for task in log_tasks.drain(..) {
        task.abort();
    }
    logger.singbox(LogLevel::Error, format!("startup failed: {message}"));
}

pub async fn stop(proxy: &mut RunningProxy, logger: &Logger) -> StopOutcome {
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
    if stopped {
        for task in proxy.log_tasks.drain(..) {
            task.abort();
        }
        remove_child_state(proxy.state_path.as_deref());
        logger.app(LogLevel::Info, "sing-box stopped");
        StopOutcome::Confirmed
    } else {
        logger.app(LogLevel::Warn, "sing-box stop unconfirmed");
        StopOutcome::Unconfirmed
    }
}

const MAX_SINGBOX_LOG_LINE_BYTES: usize = 8 * 1024;

fn emit_log_line(line: &[u8], truncated: bool, logger: &Logger) {
    let mut message = String::from_utf8_lossy(line).into_owned();
    if truncated {
        message.push_str(" …");
    }
    let (level, message) = crate::logging::parse_singbox_line(&message);
    if message.is_empty() {
        return;
    }
    logger.singbox(level.unwrap_or(LogLevel::Info), message);
}

fn spawn_log_reader<R>(mut reader: R, logger: Logger) -> JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut chunk = [0u8; 4096];
        let mut line = Vec::with_capacity(256);
        let mut truncated = false;
        loop {
            let read = match reader.read(&mut chunk).await {
                Ok(0) => break,
                Ok(read) => read,
                Err(err) => {
                    logger.singbox(LogLevel::Warn, format!("sing-box log read failed: {err}"));
                    break;
                }
            };
            for &byte in &chunk[..read] {
                if byte == b'\n' {
                    emit_log_line(&line, truncated, &logger);
                    line.clear();
                    truncated = false;
                } else if !truncated {
                    if line.len() < MAX_SINGBOX_LOG_LINE_BYTES {
                        line.push(byte);
                    } else {
                        truncated = true;
                    }
                }
            }
        }
        emit_log_line(&line, truncated, &logger);
    })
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

mod process;
mod startup;

#[cfg(test)]
mod tests;

use process::*;
use startup::*;
