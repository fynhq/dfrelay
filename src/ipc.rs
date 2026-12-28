use std::io;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt};
use tokio::net::unix::OwnedWriteHalf;
use tokio::sync::{mpsc, watch};

use crate::view::{DaemonStatus, View};

static NEXT_CLIENT_ID: AtomicU64 = AtomicU64::new(1);
pub const PROTOCOL_VERSION: u32 = 8;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(120);
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const CONTROL_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_LINE_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_VIEW_LINE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PASTE_BYTES: usize = 64 * 1024;
const MAX_INBOUND_MESSAGES_PER_SECOND: usize = 120;
const MAX_TOTAL_INBOUND_MESSAGES_PER_SECOND: usize = 240;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(20);
const OUTDATED_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const EVENT_QUEUE_SOFT_LIMIT: usize = 512;
const INPUT_BACKPRESSURE_DELAY: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RateBucket {
    Input,
    Control,
}

fn rate_bucket(message: &ClientMsg) -> RateBucket {
    match message {
        ClientMsg::Key { .. } | ClientMsg::Paste { .. } => RateBucket::Input,
        ClientMsg::Hello { .. }
        | ClientMsg::HelpViewport { .. }
        | ClientMsg::DashboardViewport { .. }
        | ClientMsg::LogDetailViewport { .. }
        | ClientMsg::StartProxy
        | ClientMsg::Status
        | ClientMsg::Shutdown => RateBucket::Control,
    }
}

pub(crate) struct EventQueuePressure {
    depth: AtomicUsize,
}

impl EventQueuePressure {
    pub(crate) fn new() -> Self {
        Self {
            depth: AtomicUsize::new(0),
        }
    }

    pub(crate) fn update(&self, depth: usize) {
        self.depth.store(depth, Ordering::Relaxed);
    }

    fn should_defer_input(&self) -> bool {
        self.depth.load(Ordering::Relaxed) >= EVENT_QUEUE_SOFT_LIMIT
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputCode {
    Char(char),
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    Delete,
    Home,
    End,
}

impl InputCode {
    pub fn from_key_code(code: KeyCode) -> Option<Self> {
        match code {
            KeyCode::Char(value) => Some(Self::Char(value)),
            KeyCode::Enter => Some(Self::Enter),
            KeyCode::Esc => Some(Self::Esc),
            KeyCode::Tab => Some(Self::Tab),
            KeyCode::BackTab => Some(Self::BackTab),
            KeyCode::Backspace => Some(Self::Backspace),
            KeyCode::Up => Some(Self::Up),
            KeyCode::Down => Some(Self::Down),
            KeyCode::Left => Some(Self::Left),
            KeyCode::Right => Some(Self::Right),
            KeyCode::Delete => Some(Self::Delete),
            KeyCode::Home => Some(Self::Home),
            KeyCode::End => Some(Self::End),
            _ => None,
        }
    }

    pub fn to_key_event(self, ctrl: bool, alt: bool) -> KeyEvent {
        let mut modifiers = KeyModifiers::NONE;
        if ctrl {
            modifiers |= KeyModifiers::CONTROL;
        }
        if alt {
            modifiers |= KeyModifiers::ALT;
        }
        let code = match self {
            Self::Char(value) => KeyCode::Char(value),
            Self::Enter => KeyCode::Enter,
            Self::Esc => KeyCode::Esc,
            Self::Tab => KeyCode::Tab,
            Self::BackTab => KeyCode::BackTab,
            Self::Backspace => KeyCode::Backspace,
            Self::Up => KeyCode::Up,
            Self::Down => KeyCode::Down,
            Self::Left => KeyCode::Left,
            Self::Right => KeyCode::Right,
            Self::Delete => KeyCode::Delete,
            Self::Home => KeyCode::Home,
            Self::End => KeyCode::End,
        };
        KeyEvent::new(code, modifiers)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClientMsg {
    Hello {
        viewer: bool,
        #[serde(default)]
        version: u32,
    },
    Key {
        code: InputCode,
        ctrl: bool,
        alt: bool,
    },
    Paste {
        text: String,
    },
    HelpViewport {
        max_scroll: u16,
    },
    DashboardViewport {
        max_scroll: u16,
    },
    LogDetailViewport {
        max_scroll: u16,
    },
    StartProxy,
    Status,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ServerMsg {
    View(Box<View>),
    Busy,
    Detach,
    Shutdown,
    Copy { text: String },
    Ack { ok: bool, message: String },
    Status(Box<DaemonStatus>),
    Incompatible { expected: u32, got: u32 },
}

#[derive(Serialize)]
enum ServerMsgRef<'a> {
    View(&'a View),
}

#[derive(Debug, Clone)]
pub struct Ack {
    pub ok: bool,
    pub message: String,
}

#[derive(Clone)]
pub struct ClientTx {
    control: mpsc::UnboundedSender<ServerMsg>,
    view: watch::Sender<Option<Arc<View>>>,
}

impl ClientTx {
    fn new() -> (
        Self,
        mpsc::UnboundedReceiver<ServerMsg>,
        watch::Receiver<Option<Arc<View>>>,
    ) {
        let (control, control_rx) = mpsc::unbounded_channel();
        let (view, view_rx) = watch::channel(None);
        (Self { control, view }, control_rx, view_rx)
    }

    pub fn try_send(&self, message: ServerMsg) -> Result<(), ()> {
        match message {
            ServerMsg::View(view) => {
                self.view.send_replace(Some(Arc::from(view)));
                Ok(())
            }
            message => self.control.send(message).map_err(|_| ()),
        }
    }

    pub fn send_view(&self, view: Arc<View>) {
        self.view.send_replace(Some(view));
    }

    #[cfg(test)]
    fn send(&self, message: ServerMsg) -> Result<(), ()> {
        self.try_send(message)
    }

    #[cfg(test)]
    pub(crate) fn test_channel() -> (Self, mpsc::UnboundedReceiver<ServerMsg>) {
        let (control, rx) = mpsc::unbounded_channel();
        let (view, _) = watch::channel(None);
        (Self { control, view }, rx)
    }

    #[cfg(test)]
    pub(crate) fn test_channel_with_view() -> (
        Self,
        mpsc::UnboundedReceiver<ServerMsg>,
        watch::Receiver<Option<Arc<View>>>,
    ) {
        let (control, rx) = mpsc::unbounded_channel();
        let (view, view_rx) = watch::channel(None);
        (Self { control, view }, rx, view_rx)
    }
}

async fn send(write: &mut OwnedWriteHalf, message: &ClientMsg) -> io::Result<()> {
    let line =
        encode_line(message).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    write.write_all(&line).await
}

pub(crate) fn encode_line<T: Serialize>(message: &T) -> serde_json::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    Ok(line)
}

pub(crate) async fn next_line_limited<R: AsyncBufRead + Unpin>(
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolMismatch {
    pub daemon: u32,
    pub client: u32,
}

impl std::fmt::Display for ProtocolMismatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "daemon protocol {} does not match client protocol {}; restart the daemon",
            self.daemon, self.client
        )
    }
}

impl std::error::Error for ProtocolMismatch {}

fn incompatible_error(daemon_version: u32, client_version: u32) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        ProtocolMismatch {
            daemon: daemon_version,
            client: client_version,
        },
    )
}

/// Returns the daemon protocol version when `err` is an `Incompatible` reply.
pub fn protocol_mismatch(err: &io::Error) -> Option<u32> {
    err.get_ref()?
        .downcast_ref::<ProtocolMismatch>()
        .map(|mismatch| mismatch.daemon)
}

mod control;
mod server;

#[cfg(test)]
mod tests;

pub use control::{
    control_shutdown, control_start, control_status, daemon_is_running, shutdown_incompatible,
    spawn_daemon,
};
pub use server::{acquire_daemon_lock, bind_listener, spawn_listener};
