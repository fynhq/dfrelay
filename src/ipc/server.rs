use super::*;

use std::path::Path;
use std::sync::atomic::AtomicBool;

#[cfg(unix)]
use std::os::unix::fs::FileTypeExt;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;

use crate::app::{AppEvent, BackgroundTask};

pub fn spawn_listener(
    listener: UnixListener,
    events_tx: mpsc::Sender<AppEvent>,
    pressure: Arc<EventQueuePressure>,
) {
    tokio::spawn(async move {
        let slots = Arc::new(Semaphore::new(crate::app::MAX_CLIENTS + 8));
        loop {
            match crate::guard::CatchUnwind::new(listener.accept()).await {
                Ok(Ok((stream, _))) => {
                    let Ok(permit) = Arc::clone(&slots).try_acquire_owned() else {
                        continue;
                    };
                    let events_tx = events_tx.clone();
                    let pressure = pressure.clone();
                    let id = NEXT_CLIENT_ID.fetch_add(1, Ordering::Relaxed);
                    tokio::spawn(async move {
                        let _permit = permit;
                        if crate::guard::CatchUnwind::new(handle_client(
                            stream,
                            events_tx.clone(),
                            pressure,
                            id,
                        ))
                        .await
                        .is_err()
                        {
                            let _ = events_tx.send(AppEvent::ClientDetached(id)).await;
                        }
                    });
                }
                Ok(Err(_)) => {
                    tokio::time::sleep(ACCEPT_BACKOFF).await;
                }
                Err(payload) => {
                    let message = crate::guard::panic_message(payload.as_ref());
                    let _ = events_tx
                        .send(AppEvent::BackgroundPanic {
                            task: BackgroundTask::Ipc,
                            message,
                        })
                        .await;
                    tokio::time::sleep(ACCEPT_BACKOFF).await;
                }
            }
        }
    });
}

async fn next_line_limited<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max: usize,
) -> io::Result<Option<String>> {
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if bytes.is_empty() {
                return Ok(None);
            }
            return String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8"));
        }
        if let Some(position) = available.iter().position(|byte| *byte == b'\n') {
            if bytes.len() + position > max {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
            }
            bytes.extend_from_slice(&available[..position]);
            reader.consume(position + 1);
            return String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8"));
        }
        if bytes.len() + available.len() > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
        }
        let length = available.len();
        bytes.extend_from_slice(available);
        reader.consume(length);
    }
}

async fn handle_client(
    stream: UnixStream,
    events_tx: mpsc::Sender<AppEvent>,
    pressure: Arc<EventQueuePressure>,
    id: u64,
) {
    let (read_half, write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let viewer = match tokio::time::timeout(
        HELLO_TIMEOUT,
        next_line_limited(&mut reader, MAX_LINE_BYTES),
    )
    .await
    {
        Ok(Ok(Some(line))) => match serde_json::from_str::<ClientMsg>(&line) {
            Ok(ClientMsg::Hello { viewer, version }) if version == PROTOCOL_VERSION => viewer,
            Ok(ClientMsg::Hello { version, .. }) => {
                reject_incompatible(write_half, version).await;
                return;
            }
            _ => return,
        },
        _ => return,
    };
    let (client_tx, control_rx, view_rx) = ClientTx::new();
    let revoked = Arc::new(AtomicBool::new(false));
    let write_events = events_tx.clone();
    tokio::spawn(async move {
        if crate::guard::CatchUnwind::new(write_client(
            write_half,
            control_rx,
            view_rx,
            write_events.clone(),
            id,
        ))
        .await
        .is_err()
        {
            let _ = write_events.send(AppEvent::ClientDetached(id)).await;
        }
    });
    let (accept_tx, accept_rx) = tokio::sync::oneshot::channel();
    if events_tx
        .send(AppEvent::ClientAttached {
            id,
            viewer,
            tx: client_tx,
            accept: accept_tx,
            revoked: revoked.clone(),
        })
        .await
        .is_err()
    {
        return;
    }
    match tokio::time::timeout(HELLO_TIMEOUT, accept_rx).await {
        Ok(Ok(true)) => {}
        _ => {
            let _ = events_tx.send(AppEvent::ClientDetached(id)).await;
            return;
        }
    }
    let mut rate_window = std::time::Instant::now();
    let mut input_count = 0usize;
    let mut control_count = 0usize;
    let mut total_count = 0usize;
    loop {
        if revoked.load(Ordering::Relaxed) {
            break;
        }
        if viewer && pressure.should_defer_input() {
            tokio::time::sleep(INPUT_BACKPRESSURE_DELAY).await;
            continue;
        }
        let next = if viewer {
            next_line_limited(&mut reader, MAX_LINE_BYTES).await
        } else {
            match tokio::time::timeout(
                CONTROL_IDLE_TIMEOUT,
                next_line_limited(&mut reader, MAX_LINE_BYTES),
            )
            .await
            {
                Ok(result) => result,
                Err(_) => break,
            }
        };
        let Ok(Some(line)) = next else {
            break;
        };
        // SECURITY: a detached or replaced viewer connection must not keep
        // injecting input even if it keeps the socket open.
        if revoked.load(Ordering::Relaxed) {
            break;
        }
        if rate_window.elapsed() >= Duration::from_secs(1) {
            rate_window = std::time::Instant::now();
            input_count = 0;
            control_count = 0;
            total_count = 0;
        }
        let Ok(message) = serde_json::from_str::<ClientMsg>(&line) else {
            continue;
        };
        let bucket = rate_bucket(&message);
        if matches!(bucket, RateBucket::Input) {
            if total_count >= MAX_TOTAL_INBOUND_MESSAGES_PER_SECOND {
                continue;
            }
            total_count += 1;
        }
        let counter = match bucket {
            RateBucket::Input => &mut input_count,
            RateBucket::Control => &mut control_count,
        };
        if *counter >= MAX_INBOUND_MESSAGES_PER_SECOND {
            continue;
        }
        *counter += 1;
        match message {
            ClientMsg::Hello { .. } => {}
            ClientMsg::Key { code, ctrl, alt } if viewer => {
                let _ = events_tx
                    .send(AppEvent::Key(code.to_key_event(ctrl, alt)))
                    .await;
            }
            ClientMsg::Paste { text } if viewer && text.len() <= MAX_PASTE_BYTES => {
                let _ = events_tx.send(AppEvent::Paste(text)).await;
            }
            ClientMsg::HelpViewport { max_scroll } if viewer => {
                let _ = events_tx
                    .send(AppEvent::HelpViewport(max_scroll as usize))
                    .await;
            }
            ClientMsg::DashboardViewport { max_scroll } if viewer => {
                let _ = events_tx
                    .send(AppEvent::DashboardViewport(max_scroll as usize))
                    .await;
            }
            ClientMsg::LogDetailViewport { max_scroll } if viewer => {
                let _ = events_tx
                    .send(AppEvent::LogDetailViewport(max_scroll as usize))
                    .await;
            }
            ClientMsg::StartProxy => {
                let _ = events_tx
                    .send(AppEvent::StartProxyRequest { client_id: id })
                    .await;
            }
            ClientMsg::Status => {
                let _ = events_tx
                    .send(AppEvent::StatusRequest { client_id: id })
                    .await;
            }
            ClientMsg::Shutdown => {
                let _ = events_tx
                    .send(AppEvent::ShutdownRequest { client_id: id })
                    .await;
            }
            _ => {}
        }
    }
    let _ = events_tx.send(AppEvent::ClientDetached(id)).await;
}

pub(super) async fn write_client(
    mut write: OwnedWriteHalf,
    mut control: mpsc::UnboundedReceiver<ServerMsg>,
    mut view: watch::Receiver<Option<Arc<View>>>,
    events_tx: mpsc::Sender<AppEvent>,
    id: u64,
) {
    loop {
        let encoded = tokio::select! {
            biased;
            message = control.recv() => match message {
                Some(message) => serde_json::to_vec(&message),
                None => break,
            },
            changed = view.changed() => {
                if changed.is_err() {
                    break;
                }
                let frame = view.borrow_and_update();
                let Some(frame) = frame.as_ref() else {
                    continue;
                };
                serde_json::to_vec(&ServerMsgRef::View(frame.as_ref()))
            }
        };
        let Ok(mut line) = encoded else {
            continue;
        };
        line.push(b'\n');
        // A viewer that stops reading must not hold the only viewer slot forever.
        match tokio::time::timeout(WRITE_TIMEOUT, write.write_all(&line)).await {
            Ok(Ok(())) => {}
            _ => {
                let _ = events_tx.send(AppEvent::ClientDetached(id)).await;
                break;
            }
        }
    }
}

// SECURITY: bind 0600 under umask, hold the daemon flock, and only unlink a socket file at the control path.
fn bind_private(socket: &Path) -> io::Result<UnixListener> {
    #[cfg(unix)]
    // SAFETY: umask has no preconditions; the process-global mode is restored immediately after bind.
    let previous = unsafe { libc::umask(0o077) };
    let result = UnixListener::bind(socket);
    #[cfg(unix)]
    // SAFETY: restores the mode saved above; umask has no preconditions.
    unsafe {
        libc::umask(previous);
    }
    result
}

pub fn acquire_daemon_lock(data_dir: &Path) -> io::Result<std::fs::File> {
    crate::fsutil::ensure_owned_private_dir(data_dir)?;
    let path = data_dir.join("daemon.lock");
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let file = crate::fsutil::open_private_file(&path, false)?;
        // SAFETY: file owns the descriptor for this scope; flock does not retain it after the call.
        let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
        if locked {
            Ok(file)
        } else {
            Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "another DFRelay daemon is running",
            ))
        }
    }
    #[cfg(not(unix))]
    {
        crate::fsutil::open_private_file(&path, false)
    }
}

pub async fn bind_listener(socket: &Path) -> io::Result<UnixListener> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if socket.as_os_str().as_bytes().len() >= 100 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "control socket path is too long for a Unix socket: {}",
                    socket.display()
                ),
            ));
        }
    }
    if let Some(parent) = socket.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match bind_private(socket) {
        Ok(listener) => {
            set_socket_permissions(socket)?;
            Ok(listener)
        }
        Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
            match UnixStream::connect(socket).await {
                Ok(_) => Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "daemon already running",
                )),
                Err(connect_err)
                    if matches!(
                        connect_err.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    match std::fs::symlink_metadata(socket) {
                        Ok(metadata) if metadata.file_type().is_socket() => {
                            std::fs::remove_file(socket)?;
                        }
                        Ok(_) => {
                            return Err(io::Error::new(
                                io::ErrorKind::AddrInUse,
                                "control socket path exists and is not a socket",
                            ));
                        }
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                        Err(err) => return Err(err),
                    }
                    let listener = bind_private(socket)?;
                    set_socket_permissions(socket)?;
                    Ok(listener)
                }
                Err(connect_err) => Err(connect_err),
            }
        }
        Err(err) => Err(err),
    }
}

fn set_socket_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

async fn reject_incompatible(mut write: OwnedWriteHalf, got: u32) {
    let Ok(mut line) = serde_json::to_vec(&ServerMsg::Incompatible {
        expected: PROTOCOL_VERSION,
        got,
    }) else {
        return;
    };
    line.push(b'\n');
    let _ = write.write_all(&line).await;
}
