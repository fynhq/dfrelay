use super::*;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::unix::OwnedReadHalf;
use tokio::net::UnixStream;

use crate::view::DaemonStatus;

pub fn spawn_daemon(config: Option<PathBuf>, data_dir: Option<PathBuf>) -> io::Result<()> {
    spawn_daemon_at(&std::env::current_exe()?, config, data_dir)
}

pub fn spawn_daemon_at(
    executable: &Path,
    config: Option<PathBuf>,
    data_dir: Option<PathBuf>,
) -> io::Result<()> {
    let mut command = Command::new(executable);
    command.arg("serve");
    if let Some(config) = config {
        command.arg("--config").arg(config);
    }
    if let Some(data_dir) = data_dir {
        command.arg("--data").arg(data_dir);
    }
    command.env_remove("DFRELAY_SERVICE");
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: pre_exec runs after fork before exec; the closure only calls setsid and allocates or locks nothing.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    command.spawn()?;
    Ok(())
}

pub async fn daemon_is_running(socket: &Path) -> bool {
    UnixStream::connect(socket).await.is_ok()
}

async fn open_control(
    socket: &Path,
    version: u32,
) -> io::Result<(tokio::io::Lines<BufReader<OwnedReadHalf>>, OwnedWriteHalf)> {
    let stream = UnixStream::connect(socket).await?;
    let (read_half, mut write_half) = stream.into_split();
    send(
        &mut write_half,
        &ClientMsg::Hello {
            viewer: false,
            version,
        },
    )
    .await?;
    Ok((BufReader::new(read_half).lines(), write_half))
}

async fn read_control_line(
    lines: &mut tokio::io::Lines<BufReader<OwnedReadHalf>>,
    timeout: Duration,
    timeout_message: &'static str,
    closed_message: &'static str,
) -> io::Result<String> {
    let line = tokio::time::timeout(timeout, lines.next_line())
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, timeout_message))??;
    line.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, closed_message))
}

async fn read_control_response<T>(
    lines: &mut tokio::io::Lines<BufReader<OwnedReadHalf>>,
    timeout: Duration,
    timeout_message: &'static str,
    closed_message: &'static str,
    mut select: impl FnMut(ServerMsg) -> Option<T>,
) -> io::Result<T> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, timeout_message));
        }
        let line = read_control_line(lines, remaining, timeout_message, closed_message).await?;
        match serde_json::from_str::<ServerMsg>(&line) {
            Ok(ServerMsg::Incompatible { expected, got }) => {
                return Err(incompatible_error(expected, got));
            }
            Ok(message) => {
                if let Some(value) = select(message) {
                    return Ok(value);
                }
            }
            Err(_) => {}
        }
    }
}

async fn send_then_read<T>(
    lines: &mut tokio::io::Lines<BufReader<OwnedReadHalf>>,
    write_half: &mut OwnedWriteHalf,
    message: &ClientMsg,
    timeout: Duration,
    timeout_message: &'static str,
    closed_message: &'static str,
    select: impl FnMut(ServerMsg) -> Option<T>,
) -> io::Result<T> {
    if let Err(send_err) = send(write_half, message).await {
        // An incompatible daemon replies and closes before reading the second
        // message; surface that reply when it is already buffered.
        return match read_control_response(
            lines,
            Duration::from_millis(500),
            timeout_message,
            closed_message,
            select,
        )
        .await
        {
            Ok(value) => Ok(value),
            Err(read_err) if protocol_mismatch(&read_err).is_some() => Err(read_err),
            Err(_) => Err(send_err),
        };
    }
    read_control_response(lines, timeout, timeout_message, closed_message, select).await
}

pub async fn control_start(socket: &Path) -> io::Result<Ack> {
    let (mut lines, mut write_half) = open_control(socket, PROTOCOL_VERSION).await?;
    send_then_read(
        &mut lines,
        &mut write_half,
        &ClientMsg::StartProxy,
        CONTROL_TIMEOUT,
        "daemon did not answer",
        "daemon closed the control connection",
        |message| match message {
            ServerMsg::Ack { ok, message } => Some(Ack { ok, message }),
            _ => None,
        },
    )
    .await
}

pub async fn control_status(socket: &Path) -> io::Result<DaemonStatus> {
    let (mut lines, mut write_half) = open_control(socket, PROTOCOL_VERSION).await?;
    send_then_read(
        &mut lines,
        &mut write_half,
        &ClientMsg::Status,
        STATUS_TIMEOUT,
        "daemon did not answer status",
        "daemon closed the control connection",
        |message| match message {
            ServerMsg::Status(status) => Some(*status),
            _ => None,
        },
    )
    .await
}

pub async fn control_shutdown(socket: &Path) -> io::Result<()> {
    let (mut lines, mut write_half) = open_control(socket, PROTOCOL_VERSION).await?;
    send_then_read(
        &mut lines,
        &mut write_half,
        &ClientMsg::Shutdown,
        CONTROL_TIMEOUT,
        "daemon did not acknowledge shutdown",
        "daemon closed the control connection before acknowledging shutdown",
        |message| matches!(message, ServerMsg::Ack { .. }).then_some(()),
    )
    .await?;
    let deadline = tokio::time::Instant::now() + SHUTDOWN_WAIT;
    while tokio::time::Instant::now() < deadline {
        if !daemon_is_running(socket).await {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "daemon is still running after shutdown",
    ))
}

/// Ask a daemon that rejected our protocol to shut down by speaking the
/// protocol version it reported. Only call this after `protocol_mismatch`
/// confirmed the peer is a DFRelay daemon: the `Incompatible` reply is the
/// identity proof that makes terminating it safe.
pub async fn shutdown_incompatible(socket: &Path, daemon_protocol: u32) -> io::Result<()> {
    if daemon_protocol == PROTOCOL_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "daemon reports the current protocol; use control_shutdown instead",
        ));
    }
    let (mut lines, mut write_half) = open_control(socket, daemon_protocol).await?;
    send_then_read(
        &mut lines,
        &mut write_half,
        &ClientMsg::Shutdown,
        OUTDATED_SHUTDOWN_TIMEOUT,
        "outdated daemon did not acknowledge shutdown",
        "outdated daemon closed the control connection before acknowledging shutdown",
        |message| matches!(message, ServerMsg::Ack { .. }).then_some(()),
    )
    .await?;
    let deadline = tokio::time::Instant::now() + SHUTDOWN_WAIT;
    while tokio::time::Instant::now() < deadline {
        if !daemon_is_running(socket).await {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "outdated daemon is still running after shutdown",
    ))
}
