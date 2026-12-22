use std::path::{Path, PathBuf};
#[cfg(any(target_os = "macos", target_os = "linux", test))]
use std::process::{Command, Output, Stdio};
#[cfg(any(target_os = "macos", target_os = "linux", test))]
use std::sync::mpsc;
#[cfg(any(target_os = "macos", target_os = "linux", test))]
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::fsutil;

const MARKER_FILE: &str = "service.json";
const MARKER_VERSION: u32 = 1;
#[cfg(any(target_os = "macos", target_os = "linux", test))]
const SERVICE_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(any(target_os = "macos", target_os = "linux", test))]
const SERVICE_ACTION_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ServiceManager {
    LaunchdGui,
    LaunchdSystem,
    SystemdUser,
    SystemdSystem,
    #[serde(rename = "openrc-system")]
    OpenRcSystem,
}

impl ServiceManager {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "launchd-gui" => Some(Self::LaunchdGui),
            "launchd-system" => Some(Self::LaunchdSystem),
            "systemd-user" => Some(Self::SystemdUser),
            "systemd-system" => Some(Self::SystemdSystem),
            "openrc-system" => Some(Self::OpenRcSystem),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LaunchdGui => "launchd-gui",
            Self::LaunchdSystem => "launchd-system",
            Self::SystemdUser => "systemd-user",
            Self::SystemdSystem => "systemd-system",
            Self::OpenRcSystem => "openrc-system",
        }
    }

    fn is_user_scope(self) -> bool {
        matches!(self, Self::LaunchdGui | Self::SystemdUser)
    }

    fn platform_supported(self) -> bool {
        match self {
            Self::LaunchdGui | Self::LaunchdSystem => cfg!(target_os = "macos"),
            Self::SystemdUser | Self::SystemdSystem | Self::OpenRcSystem => {
                cfg!(target_os = "linux")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceIdentity {
    pub manager: ServiceManager,
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PathBuf>,
    pub uid: u32,
}

impl ServiceIdentity {
    pub fn from_env() -> Result<Option<Self>, String> {
        if std::env::var("DFRELAY_SERVICE").as_deref() != Ok("1") {
            return Ok(None);
        }
        let manager_value = std::env::var("DFRELAY_SERVICE_MANAGER").unwrap_or_default();
        let unit_value = std::env::var("DFRELAY_SERVICE_UNIT").unwrap_or_default();
        let manager_value = manager_value.trim();
        let unit = unit_value.trim();
        if manager_value.is_empty() && unit.is_empty() {
            return Ok(None);
        }
        if manager_value.is_empty() {
            return Err(
                "DFRELAY_SERVICE_MANAGER is required when DFRELAY_SERVICE_UNIT is set".into(),
            );
        }
        let manager = ServiceManager::parse(manager_value)
            .ok_or_else(|| format!("unsupported DFRELAY_SERVICE_MANAGER `{manager_value}`"))?;
        if unit.is_empty() {
            return Err("DFRELAY_SERVICE_UNIT is required".into());
        }
        let target = match std::env::var_os("DFRELAY_SERVICE_TARGET") {
            Some(value) if !value.is_empty() => {
                let path = PathBuf::from(value);
                if !path.is_absolute() {
                    return Err("DFRELAY_SERVICE_TARGET must be an absolute path".into());
                }
                Some(path)
            }
            _ => None,
        };
        let identity = Self {
            manager,
            unit: unit.to_string(),
            target,
            uid: current_uid(),
        };
        identity.validate()?;
        Ok(Some(identity))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.unit.is_empty()
            || self.unit == "."
            || self.unit == ".."
            || self.unit.starts_with('-')
        {
            return Err("service unit is empty or invalid".into());
        }
        if !self
            .unit
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '@' | ':'))
        {
            return Err(format!(
                "service unit `{}` contains unsupported characters",
                self.unit
            ));
        }
        if let Some(target) = &self.target {
            if !target.is_absolute() {
                return Err("service target must be an absolute path".into());
            }
        }
        Ok(())
    }

    pub fn summary(&self) -> String {
        format!("{} {}", self.manager.as_str(), self.unit)
    }

    pub fn command_hint(&self, action: ServiceAction) -> String {
        match self.manager {
            ServiceManager::LaunchdGui => match action {
                ServiceAction::Start => match &self.target {
                    Some(target) => {
                        format!("launchctl bootstrap gui/{} {}", self.uid, target.display())
                    }
                    None => format!("launchctl kickstart gui/{}/{}", self.uid, self.unit),
                },
                ServiceAction::Stop => {
                    format!("launchctl bootout gui/{}/{}", self.uid, self.unit)
                }
                ServiceAction::Restart => {
                    format!("launchctl kickstart -k gui/{}/{}", self.uid, self.unit)
                }
            },
            ServiceManager::LaunchdSystem => match action {
                ServiceAction::Start => format!(
                    "sudo launchctl bootstrap system {}",
                    self.target
                        .as_ref()
                        .map(|target| target.display().to_string())
                        .unwrap_or_else(|| "<plist>".to_string())
                ),
                ServiceAction::Stop => {
                    format!("sudo launchctl bootout system/{}", self.unit)
                }
                ServiceAction::Restart => {
                    format!("sudo launchctl kickstart -k system/{}", self.unit)
                }
            },
            ServiceManager::SystemdUser => {
                format!("systemctl --user {} {}", action.as_str(), self.unit)
            }
            ServiceManager::SystemdSystem => {
                format!("sudo systemctl {} {}", action.as_str(), self.unit)
            }
            ServiceManager::OpenRcSystem => {
                format!("sudo rc-service {} {}", self.unit, action.as_str())
            }
        }
    }
}

pub fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() }
    }
    #[cfg(not(unix))]
    {
        0
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct ServiceMarker {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<ServiceIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceMarkerState {
    Managed(ServiceIdentity),
    ManagedWithoutIdentity,
}

pub fn write_marker(data_dir: &Path, identity: Option<&ServiceIdentity>) -> std::io::Result<()> {
    if let Some(identity) = identity {
        identity
            .validate()
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?;
    }
    let marker = ServiceMarker {
        version: MARKER_VERSION,
        identity: identity.cloned(),
    };
    let bytes = serde_json::to_vec_pretty(&marker)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    fsutil::write_private_atomic(&data_dir.join(MARKER_FILE), &bytes)
}

pub fn remove_marker(data_dir: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(data_dir.join(MARKER_FILE)) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

pub fn load_marker(data_dir: &Path) -> Result<Option<ServiceMarkerState>, String> {
    let path = data_dir.join(MARKER_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("read {} failed: {err}", path.display())),
    };
    let marker: ServiceMarker = serde_json::from_str(&text).map_err(|err| {
        format!(
            "parse {} failed: {err}; stop the daemon and run `dfr service forget`, or remove the file manually",
            path.display()
        )
    })?;
    if marker.version != MARKER_VERSION {
        return Err(format!(
            "unsupported service marker version {} in {}; stop the daemon and run `dfr service forget`, or remove the file manually",
            marker.version,
            path.display()
        ));
    }
    match marker.identity {
        Some(identity) => {
            identity.validate()?;
            Ok(Some(ServiceMarkerState::Managed(identity)))
        }
        None => Ok(Some(ServiceMarkerState::ManagedWithoutIdentity)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
}

impl ServiceAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceReport {
    Started,
    Stopped,
    Restarted,
    AlreadyRunning,
    NotRunning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeState {
    Missing,
    Stopped { loaded: bool },
    Running { pid: Option<u32> },
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("service control is unavailable: {0}")]
    Unsupported(String),
    #[error("service is not installed: {0}")]
    Missing(String),
    #[error("cannot determine service state: {0}")]
    Probe(String),
    #[error(
        "service MainPID {service_pid:?} does not match daemon PID {daemon_pid}; refusing to {action}"
    )]
    PidMismatch {
        action: &'static str,
        daemon_pid: u32,
        service_pid: Option<u32>,
    },
    #[error("service command failed: {0}")]
    Command(String),
    #[error("invalid service identity: {0}")]
    Invalid(String),
}

pub fn control(
    identity: &ServiceIdentity,
    action: ServiceAction,
    expected_pid: Option<u32>,
) -> Result<ServiceReport, ServiceError> {
    identity.validate().map_err(ServiceError::Invalid)?;
    ensure_supported(identity, action)?;
    let probe = probe(identity)?;
    verify_expected_pid(identity.manager, probe, action, expected_pid)?;
    match identity.manager {
        ServiceManager::LaunchdGui => control_launchd(identity, action, probe),
        ServiceManager::SystemdUser => control_systemd(identity, action, probe),
        ServiceManager::OpenRcSystem => control_openrc(identity, action, probe),
        _ => Err(ServiceError::Unsupported(format!(
            "automatic service control is not available; run `{}`",
            identity.command_hint(action)
        ))),
    }
}

fn ensure_supported(identity: &ServiceIdentity, action: ServiceAction) -> Result<(), ServiceError> {
    // OpenRC has no user instance; it stays controllable so the service user
    // (usually root) can manage it without DFRelay ever invoking sudo itself.
    if !identity.manager.is_user_scope() && identity.manager != ServiceManager::OpenRcSystem {
        return Err(ServiceError::Unsupported(format!(
            "system-level services require elevated privileges; run `{}`",
            identity.command_hint(action)
        )));
    }
    if !identity.manager.platform_supported() {
        return Err(ServiceError::Unsupported(format!(
            "{} is not available on this platform; run `{}`",
            identity.manager.as_str(),
            identity.command_hint(action)
        )));
    }
    if identity.uid != current_uid() {
        return Err(ServiceError::Unsupported(format!(
            "service runs as uid {} but this process is uid {}; run `dfr` as the service user or run `{}`",
            identity.uid,
            current_uid(),
            identity.command_hint(action)
        )));
    }
    Ok(())
}

fn verify_expected_pid(
    manager: ServiceManager,
    probe: ProbeState,
    action: ServiceAction,
    expected_pid: Option<u32>,
) -> Result<(), ServiceError> {
    let Some(expected) = expected_pid else {
        return Ok(());
    };
    match probe {
        ProbeState::Running { pid: Some(pid), .. } if pid == expected => Ok(()),
        ProbeState::Running { pid: Some(pid), .. } => Err(ServiceError::PidMismatch {
            action: action.as_str(),
            daemon_pid: expected,
            service_pid: Some(pid),
        }),
        // OpenRC exposes no MainPID; the service marker still ties the unit to
        // this daemon, so an unknown service pid is accepted for it only.
        ProbeState::Running { pid: None, .. } if manager == ServiceManager::OpenRcSystem => Ok(()),
        ProbeState::Running { pid, .. } => Err(ServiceError::PidMismatch {
            action: action.as_str(),
            daemon_pid: expected,
            service_pid: pid,
        }),
        ProbeState::Stopped { .. } => Err(ServiceError::Probe(format!(
            "daemon reports pid {expected} but the service is not running"
        ))),
        ProbeState::Missing => Err(ServiceError::Missing(
            "service marker refers to a service that is no longer installed".into(),
        )),
    }
}

fn probe(identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
    match identity.manager {
        ServiceManager::LaunchdGui => probe_launchd(identity),
        ServiceManager::SystemdUser => probe_systemd(identity),
        ServiceManager::OpenRcSystem => probe_openrc(identity),
        _ => Err(ServiceError::Unsupported(
            "automatic service control is not available".into(),
        )),
    }
}

mod command;
mod launchd;
mod openrc;
mod systemd;

#[cfg(test)]
mod tests;

use command::*;
use launchd::*;
use openrc::*;
use systemd::*;
