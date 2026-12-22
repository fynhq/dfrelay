use super::*;

#[cfg(any(target_os = "macos", target_os = "linux", test))]
pub(super) fn run_output_with_timeout(
    command: &mut Command,
    timeout: Duration,
) -> Result<Output, String> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| err.to_string())?;
    // Drain both pipes concurrently; a helper that fills the pipe buffer would
    // otherwise block until the timeout kills it. Readers report through
    // channels so a descendant holding a pipe cannot block the caller.
    let (stdout_tx, stdout_rx) = mpsc::channel();
    let _stdout_reader = std::thread::spawn({
        let pipe = child.stdout.take();
        move || {
            let _ = stdout_tx.send(read_pipe(pipe));
        }
    });
    let (stderr_tx, stderr_rx) = mpsc::channel();
    let _stderr_reader = std::thread::spawn({
        let pipe = child.stderr.take();
        move || {
            let _ = stderr_tx.send(read_pipe(pipe));
        }
    });
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("timed out after {}s", timeout.as_secs()));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(err.to_string());
            }
        }
    };
    // On the timeout/error path the killed helper may have left a child
    // holding the pipe; do not block on the drain threads there.
    match status {
        Ok(status) => {
            let stdout = recv_pipe_output(&stdout_rx, deadline, timeout)?;
            let stderr = recv_pipe_output(&stderr_rx, deadline, timeout)?;
            Ok(Output {
                status,
                stdout,
                stderr,
            })
        }
        Err(err) => Err(err),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
pub(super) fn recv_pipe_output<T>(
    receiver: &mpsc::Receiver<T>,
    deadline: std::time::Instant,
    timeout: Duration,
) -> Result<T, String> {
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    receiver.recv_timeout(remaining).map_err(|_| {
        format!(
            "timed out waiting for command output after {}s",
            timeout.as_secs()
        )
    })
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
pub(super) fn read_pipe(pipe: Option<impl std::io::Read>) -> Vec<u8> {
    let mut buffer = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut buffer);
    }
    buffer
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn run_command(mut command: Command, label: &str) -> Result<(), ServiceError> {
    let output = run_output_with_timeout(&mut command, SERVICE_ACTION_TIMEOUT)
        .map_err(|err| ServiceError::Command(format!("{label} failed: {err}")))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = if !stderr.trim().is_empty() {
        stderr.trim()
    } else if !stdout.trim().is_empty() {
        stdout.trim()
    } else {
        "no output"
    };
    Err(ServiceError::Command(format!(
        "{label} exited with {}: {detail}",
        output.status
    )))
}
