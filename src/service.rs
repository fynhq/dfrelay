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

#[cfg(any(target_os = "macos", test))]
fn parse_launchd_state(text: &str) -> (bool, Option<u32>) {
    let mut running = false;
    let mut pid = None;
    for line in text.lines() {
        let line = line.trim();
        if line == "state = running" {
            running = true;
        } else if pid.is_none() {
            if let Some(value) = line.strip_prefix("pid = ") {
                pid = value.trim().parse::<u32>().ok();
            }
        }
    }
    (running, pid)
}

#[cfg(target_os = "macos")]
fn probe_launchd(identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
    let job = format!("gui/{}/{}", identity.uid, identity.unit);
    let mut command = Command::new("/bin/launchctl");
    command.arg("print").arg(&job);
    let output = run_output_with_timeout(&mut command, SERVICE_PROBE_TIMEOUT)
        .map_err(|err| ServiceError::Probe(format!("run launchctl print failed: {err}")))?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout);
        let (running, pid) = parse_launchd_state(&text);
        return Ok(if running {
            ProbeState::Running { pid }
        } else {
            ProbeState::Stopped { loaded: true }
        });
    }
    let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
    if stderr.contains("could not find service")
        || stderr.contains("service not found")
        || stderr.contains("no such process")
    {
        if identity
            .target
            .as_ref()
            .is_some_and(|target| target.is_file())
        {
            Ok(ProbeState::Stopped { loaded: false })
        } else {
            Ok(ProbeState::Missing)
        }
    } else {
        Err(ServiceError::Probe(format!(
            "launchctl print {job} failed: {}",
            stderr.trim()
        )))
    }
}

#[cfg(not(target_os = "macos"))]
fn probe_launchd(_identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
    Err(ServiceError::Unsupported(
        "launchd is only available on macOS".into(),
    ))
}

#[cfg(target_os = "macos")]
fn control_launchd(
    identity: &ServiceIdentity,
    action: ServiceAction,
    probe: ProbeState,
) -> Result<ServiceReport, ServiceError> {
    match action {
        ServiceAction::Start => match probe {
            ProbeState::Running { .. } => Ok(ServiceReport::AlreadyRunning),
            ProbeState::Stopped { loaded: true } => {
                kickstart(identity, false)?;
                Ok(ServiceReport::Started)
            }
            ProbeState::Stopped { loaded: false } => {
                bootstrap(identity)?;
                Ok(ServiceReport::Started)
            }
            ProbeState::Missing => Err(ServiceError::Missing(format!(
                "launchd job {} and its plist target are missing",
                identity.unit
            ))),
        },
        ServiceAction::Stop => match probe {
            ProbeState::Running { .. } | ProbeState::Stopped { loaded: true } => {
                bootout(identity)?;
                Ok(ServiceReport::Stopped)
            }
            ProbeState::Stopped { loaded: false } | ProbeState::Missing => {
                Ok(ServiceReport::NotRunning)
            }
        },
        ServiceAction::Restart => match probe {
            ProbeState::Running { .. } => {
                kickstart(identity, true)?;
                Ok(ServiceReport::Restarted)
            }
            ProbeState::Stopped { loaded: true } => {
                kickstart(identity, false)?;
                Ok(ServiceReport::Started)
            }
            ProbeState::Stopped { loaded: false } => {
                bootstrap(identity)?;
                Ok(ServiceReport::Started)
            }
            ProbeState::Missing => Err(ServiceError::Missing(format!(
                "launchd job {} and its plist target are missing",
                identity.unit
            ))),
        },
    }
}

#[cfg(not(target_os = "macos"))]
fn control_launchd(
    identity: &ServiceIdentity,
    action: ServiceAction,
    _probe: ProbeState,
) -> Result<ServiceReport, ServiceError> {
    Err(ServiceError::Unsupported(format!(
        "launchd is only available on macOS; run `{}`",
        identity.command_hint(action)
    )))
}

#[cfg(target_os = "macos")]
fn kickstart(identity: &ServiceIdentity, restart: bool) -> Result<(), ServiceError> {
    let job = format!("gui/{}/{}", identity.uid, identity.unit);
    let mut command = Command::new("/bin/launchctl");
    command.arg("kickstart");
    if restart {
        command.arg("-k");
    }
    command.arg(job);
    run_command(command, "launchctl kickstart")
}

#[cfg(target_os = "macos")]
fn bootout(identity: &ServiceIdentity) -> Result<(), ServiceError> {
    let job = format!("gui/{}/{}", identity.uid, identity.unit);
    run_command(
        {
            let mut command = Command::new("/bin/launchctl");
            command.arg("bootout").arg(&job);
            command
        },
        "launchctl bootout",
    )
}

#[cfg(target_os = "macos")]
fn bootstrap(identity: &ServiceIdentity) -> Result<(), ServiceError> {
    let target = identity.target.as_ref().ok_or_else(|| {
        ServiceError::Missing(format!(
            "launchd target is not configured for {}; set DFRELAY_SERVICE_TARGET",
            identity.unit
        ))
    })?;
    if !target.is_file() {
        return Err(ServiceError::Missing(format!(
            "launchd target {} is missing",
            target.display()
        )));
    }
    let domain = format!("gui/{}", identity.uid);
    run_command(
        {
            let mut command = Command::new("/bin/launchctl");
            command.arg("bootstrap").arg(domain).arg(target);
            command
        },
        "launchctl bootstrap",
    )
}

#[cfg(any(target_os = "linux", test))]
fn parse_systemd_show(text: &str) -> (Option<String>, Option<String>, Option<u32>) {
    let mut load_state = None;
    let mut active_state = None;
    let mut main_pid = None;
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        match key {
            "LoadState" => load_state = Some(value.trim().to_string()),
            "ActiveState" => active_state = Some(value.trim().to_string()),
            "MainPID" => main_pid = value.trim().parse::<u32>().ok(),
            _ => {}
        }
    }
    (load_state, active_state, main_pid)
}

#[cfg(target_os = "linux")]
fn systemctl_path() -> Result<PathBuf, ServiceError> {
    for path in ["/usr/bin/systemctl", "/bin/systemctl"] {
        if Path::new(path).is_file() {
            return Ok(PathBuf::from(path));
        }
    }
    Err(ServiceError::Command(
        "systemctl was not found in /usr/bin or /bin".into(),
    ))
}

#[cfg(target_os = "linux")]
fn probe_systemd(identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
    let systemctl = systemctl_path()?;
    let mut command = Command::new(systemctl);
    command
        .args([
            "--user",
            "show",
            "--no-pager",
            "--property=LoadState",
            "--property=ActiveState",
            "--property=MainPID",
        ])
        .arg(&identity.unit);
    let output = run_output_with_timeout(&mut command, SERVICE_PROBE_TIMEOUT)
        .map_err(|err| ServiceError::Probe(format!("run systemctl show failed: {err}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ServiceError::Probe(format!(
            "systemctl --user show {} failed: {}",
            identity.unit,
            stderr.trim()
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let (load_state, active_state, main_pid) = parse_systemd_show(&text);
    if load_state.as_deref() == Some("not-found") {
        return Ok(ProbeState::Missing);
    }
    let active = matches!(
        active_state.as_deref(),
        Some("active" | "activating" | "reloading")
    );
    if active {
        Ok(ProbeState::Running {
            pid: main_pid.filter(|pid| *pid > 0),
        })
    } else {
        Ok(ProbeState::Stopped { loaded: true })
    }
}

#[cfg(not(target_os = "linux"))]
fn probe_systemd(_identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
    Err(ServiceError::Unsupported(
        "systemd is only available on Linux".into(),
    ))
}

#[cfg(target_os = "linux")]
fn control_systemd(
    identity: &ServiceIdentity,
    action: ServiceAction,
    probe: ProbeState,
) -> Result<ServiceReport, ServiceError> {
    match action {
        ServiceAction::Start => match probe {
            ProbeState::Running { .. } => Ok(ServiceReport::AlreadyRunning),
            ProbeState::Stopped { .. } => {
                run_systemctl(identity, "start")?;
                Ok(ServiceReport::Started)
            }
            ProbeState::Missing => Err(ServiceError::Missing(format!(
                "systemd unit {} is not installed",
                identity.unit
            ))),
        },
        ServiceAction::Stop => match probe {
            ProbeState::Running { .. } => {
                run_systemctl(identity, "stop")?;
                Ok(ServiceReport::Stopped)
            }
            ProbeState::Stopped { .. } | ProbeState::Missing => Ok(ServiceReport::NotRunning),
        },
        ServiceAction::Restart => match probe {
            ProbeState::Running { .. } => {
                run_systemctl(identity, "restart")?;
                Ok(ServiceReport::Restarted)
            }
            ProbeState::Stopped { .. } => {
                run_systemctl(identity, "restart")?;
                Ok(ServiceReport::Started)
            }
            ProbeState::Missing => Err(ServiceError::Missing(format!(
                "systemd unit {} is not installed",
                identity.unit
            ))),
        },
    }
}

#[cfg(not(target_os = "linux"))]
fn control_systemd(
    identity: &ServiceIdentity,
    action: ServiceAction,
    _probe: ProbeState,
) -> Result<ServiceReport, ServiceError> {
    Err(ServiceError::Unsupported(format!(
        "systemd is only available on Linux; run `{}`",
        identity.command_hint(action)
    )))
}

#[cfg(target_os = "linux")]
fn run_systemctl(identity: &ServiceIdentity, verb: &str) -> Result<(), ServiceError> {
    let systemctl = systemctl_path()?;
    let mut command = Command::new(systemctl);
    command.args(["--user", verb]).arg(&identity.unit);
    run_command(command, &format!("systemctl --user {verb}"))
}

#[cfg(any(target_os = "linux", test))]
fn parse_openrc_state(text: &str) -> Option<bool> {
    for line in text.lines() {
        let Some((_, rest)) = line.split_once("status:") else {
            continue;
        };
        return match rest.split_whitespace().next()? {
            "started" | "starting" => Some(true),
            "stopped" | "crashed" | "inactive" | "scheduled" | "stopping" => Some(false),
            _ => None,
        };
    }
    None
}

#[cfg(target_os = "linux")]
fn rc_service_path() -> Result<PathBuf, ServiceError> {
    for path in [
        "/sbin/rc-service",
        "/usr/sbin/rc-service",
        "/bin/rc-service",
        "/usr/bin/rc-service",
    ] {
        if Path::new(path).is_file() {
            return Ok(PathBuf::from(path));
        }
    }
    Err(ServiceError::Command(
        "rc-service was not found in /sbin or /usr/sbin".into(),
    ))
}

#[cfg(target_os = "linux")]
fn probe_openrc(identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
    let rc_service = rc_service_path()?;
    let mut command = Command::new(rc_service);
    command.arg(&identity.unit).arg("status");
    let output = run_output_with_timeout(&mut command, SERVICE_PROBE_TIMEOUT)
        .map_err(|err| ServiceError::Probe(format!("run rc-service status failed: {err}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stdout.contains("does not exist") || stderr.contains("does not exist") {
        return Ok(ProbeState::Missing);
    }
    let combined = format!("{}\n{}", stdout.trim(), stderr.trim());
    match parse_openrc_state(&combined) {
        Some(true) => Ok(ProbeState::Running { pid: None }),
        Some(false) => Ok(ProbeState::Stopped { loaded: true }),
        None => Err(ServiceError::Probe(format!(
            "rc-service status {} reported an unknown state: {}",
            identity.unit,
            combined.trim()
        ))),
    }
}

#[cfg(not(target_os = "linux"))]
fn probe_openrc(_identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
    Err(ServiceError::Unsupported(
        "OpenRC is only available on Linux".into(),
    ))
}

#[cfg(target_os = "linux")]
fn control_openrc(
    identity: &ServiceIdentity,
    action: ServiceAction,
    probe: ProbeState,
) -> Result<ServiceReport, ServiceError> {
    match action {
        ServiceAction::Start => match probe {
            ProbeState::Running { .. } => Ok(ServiceReport::AlreadyRunning),
            ProbeState::Stopped { .. } => {
                // `rc-service start` treats a crashed unit as already started;
                // restart clears the stale state and starts it again.
                run_rc_service(identity, "restart")?;
                Ok(ServiceReport::Started)
            }
            ProbeState::Missing => Err(ServiceError::Missing(format!(
                "OpenRC service {} is not installed; add its init script and run rc-update add",
                identity.unit
            ))),
        },
        ServiceAction::Stop => match probe {
            ProbeState::Running { .. } => {
                run_rc_service(identity, "stop")?;
                Ok(ServiceReport::Stopped)
            }
            ProbeState::Stopped { .. } | ProbeState::Missing => Ok(ServiceReport::NotRunning),
        },
        ServiceAction::Restart => match probe {
            ProbeState::Running { .. } => {
                run_rc_service(identity, "restart")?;
                Ok(ServiceReport::Restarted)
            }
            ProbeState::Stopped { .. } => {
                run_rc_service(identity, "restart")?;
                Ok(ServiceReport::Started)
            }
            ProbeState::Missing => Err(ServiceError::Missing(format!(
                "OpenRC service {} is not installed; add its init script and run rc-update add",
                identity.unit
            ))),
        },
    }
}

#[cfg(not(target_os = "linux"))]
fn control_openrc(
    identity: &ServiceIdentity,
    action: ServiceAction,
    _probe: ProbeState,
) -> Result<ServiceReport, ServiceError> {
    Err(ServiceError::Unsupported(format!(
        "OpenRC is only available on Linux; run `{}`",
        identity.command_hint(action)
    )))
}

#[cfg(target_os = "linux")]
fn run_rc_service(identity: &ServiceIdentity, verb: &str) -> Result<(), ServiceError> {
    let rc_service = rc_service_path()?;
    let mut command = Command::new(rc_service);
    command.arg(&identity.unit).arg(verb);
    run_command(command, &format!("rc-service {verb}"))
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn run_output_with_timeout(command: &mut Command, timeout: Duration) -> Result<Output, String> {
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
fn recv_pipe_output<T>(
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
fn read_pipe(pipe: Option<impl std::io::Read>) -> Vec<u8> {
    let mut buffer = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut buffer);
    }
    buffer
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_command(mut command: Command, label: &str) -> Result<(), ServiceError> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    fn identity(manager: ServiceManager) -> ServiceIdentity {
        ServiceIdentity {
            manager,
            unit: "dfrelay.service".into(),
            target: None,
            uid: current_uid(),
        }
    }

    #[test]
    fn manager_roundtrip() {
        for (value, manager) in [
            ("launchd-gui", ServiceManager::LaunchdGui),
            ("launchd-system", ServiceManager::LaunchdSystem),
            ("systemd-user", ServiceManager::SystemdUser),
            ("systemd-system", ServiceManager::SystemdSystem),
            ("openrc-system", ServiceManager::OpenRcSystem),
        ] {
            assert_eq!(ServiceManager::parse(value), Some(manager));
            assert_eq!(manager.as_str(), value);
            assert_eq!(
                serde_json::to_string(&manager).unwrap(),
                format!("\"{value}\"")
            );
        }
        assert_eq!(ServiceManager::parse("launchd"), None);
        assert_eq!(ServiceManager::parse("openrc"), None);
    }

    #[test]
    fn service_command_timeout_kills_the_helper() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 5"]);
        let started = std::time::Instant::now();
        let err = run_output_with_timeout(&mut command, Duration::from_millis(100))
            .expect_err("sleep must time out");
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn service_command_captures_success_output() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf ready"]);
        let output = run_output_with_timeout(&mut command, Duration::from_secs(2)).unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"ready");
    }

    #[test]
    fn service_command_does_not_wait_for_a_descendant_holding_pipes() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 1 & exit 0"]);
        let started = std::time::Instant::now();
        let err = run_output_with_timeout(&mut command, Duration::from_millis(200))
            .expect_err("descendant-held pipe must time out");
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn service_command_drains_large_output() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "yes x | head -c 200000"]);
        let output = run_output_with_timeout(&mut command, Duration::from_secs(5)).unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout.len(), 200_000);
    }

    #[test]
    fn validates_units_and_targets() {
        let mut identity = identity(ServiceManager::SystemdUser);
        assert!(identity.validate().is_ok());
        identity.unit = "--help".into();
        assert!(identity.validate().is_err());
        identity.unit = "dfrelay.service; rm".into();
        assert!(identity.validate().is_err());
        identity.unit = "dfrelay.service".into();
        identity.target = Some(PathBuf::from("relative.plist"));
        assert!(identity.validate().is_err());
        identity.target = Some(PathBuf::from("/tmp/dfrelay.plist"));
        assert!(identity.validate().is_ok());
    }

    #[test]
    fn marker_roundtrip_is_private() {
        let dir = TempDir::new().unwrap();
        let mut identity = identity(ServiceManager::LaunchdGui);
        identity.target = Some(PathBuf::from(
            "/Users/test/Library/LaunchAgents/dfrelay.plist",
        ));
        write_marker(dir.path(), Some(&identity)).unwrap();
        let path = dir.path().join(MARKER_FILE);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            load_marker(dir.path()).unwrap(),
            Some(ServiceMarkerState::Managed(identity))
        );
    }

    #[test]
    fn marker_without_identity_still_blocks_ad_hoc_fallback() {
        let dir = TempDir::new().unwrap();
        write_marker(dir.path(), None).unwrap();
        assert_eq!(
            load_marker(dir.path()).unwrap(),
            Some(ServiceMarkerState::ManagedWithoutIdentity)
        );
    }

    #[test]
    fn missing_marker_is_none() {
        let dir = TempDir::new().unwrap();
        assert_eq!(load_marker(dir.path()).unwrap(), None);
    }

    #[test]
    fn invalid_markers_report_recovery_steps() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(MARKER_FILE);
        std::fs::write(&path, "not json").unwrap();
        let err = load_marker(dir.path()).unwrap_err();
        assert!(err.contains("service forget"), "{err}");

        std::fs::write(&path, serde_json::json!({ "version": 999 }).to_string()).unwrap();
        let err = load_marker(dir.path()).unwrap_err();
        assert!(
            err.contains("unsupported service marker version 999"),
            "{err}"
        );

        std::fs::write(
            &path,
            serde_json::json!({ "version": MARKER_VERSION, "identity": null }).to_string(),
        )
        .unwrap();
        assert_eq!(
            load_marker(dir.path()).unwrap(),
            Some(ServiceMarkerState::ManagedWithoutIdentity)
        );
    }

    #[test]
    fn marker_can_be_removed_for_ad_hoc_recovery() {
        let dir = TempDir::new().unwrap();
        write_marker(dir.path(), None).unwrap();
        assert!(remove_marker(dir.path()).unwrap());
        assert_eq!(load_marker(dir.path()).unwrap(), None);
        assert!(!remove_marker(dir.path()).unwrap());
    }

    #[test]
    fn launchd_state_parsing() {
        let (running, pid) = parse_launchd_state(
            "\tgui/501/dfrelay = {\n\t\tstate = running\n\t\tpid = 8273\n\t\tpid = 9999\n\t}\n",
        );
        assert!(running);
        assert_eq!(pid, Some(8273));

        let (running, pid) = parse_launchd_state("\tstate = not running\n\tpid = 0\n");
        assert!(!running);
        assert_eq!(pid, Some(0));
    }

    #[test]
    fn systemd_state_parsing() {
        let (load, active, pid) =
            parse_systemd_show("LoadState=loaded\nActiveState=active\nMainPID=8273\n");
        assert_eq!(load.as_deref(), Some("loaded"));
        assert_eq!(active.as_deref(), Some("active"));
        assert_eq!(pid, Some(8273));

        let (load, active, _) =
            parse_systemd_show("LoadState=not-found\nActiveState=inactive\nMainPID=0\n");
        assert_eq!(load.as_deref(), Some("not-found"));
        assert_eq!(active.as_deref(), Some("inactive"));
    }

    #[test]
    fn launchd_hints_include_target() {
        let mut identity = identity(ServiceManager::LaunchdGui);
        identity.uid = 501;
        identity.unit = "io.github.fynhq.dfrelay".into();
        identity.target = Some(PathBuf::from(
            "/Users/example/Library/LaunchAgents/io.github.fynhq.dfrelay.plist",
        ));
        assert_eq!(
            identity.command_hint(ServiceAction::Start),
            "launchctl bootstrap gui/501 /Users/example/Library/LaunchAgents/io.github.fynhq.dfrelay.plist"
        );
        assert_eq!(
            identity.command_hint(ServiceAction::Restart),
            "launchctl kickstart -k gui/501/io.github.fynhq.dfrelay"
        );
    }

    #[test]
    fn expected_pid_must_match() {
        assert!(verify_expected_pid(
            ServiceManager::SystemdUser,
            ProbeState::Running { pid: Some(42) },
            ServiceAction::Stop,
            Some(42)
        )
        .is_ok());
        assert!(matches!(
            verify_expected_pid(
                ServiceManager::SystemdUser,
                ProbeState::Running { pid: Some(41) },
                ServiceAction::Stop,
                Some(42)
            ),
            Err(ServiceError::PidMismatch { .. })
        ));
        assert!(matches!(
            verify_expected_pid(
                ServiceManager::SystemdUser,
                ProbeState::Running { pid: None },
                ServiceAction::Stop,
                Some(42)
            ),
            Err(ServiceError::PidMismatch { .. })
        ));
        assert!(verify_expected_pid(
            ServiceManager::OpenRcSystem,
            ProbeState::Running { pid: None },
            ServiceAction::Stop,
            Some(42)
        )
        .is_ok());
        assert!(matches!(
            verify_expected_pid(
                ServiceManager::SystemdUser,
                ProbeState::Stopped { loaded: true },
                ServiceAction::Restart,
                Some(42)
            ),
            Err(ServiceError::Probe(_))
        ));
    }

    #[test]
    fn openrc_state_parsing() {
        assert_eq!(parse_openrc_state(" * status: started\n"), Some(true));
        assert_eq!(parse_openrc_state(" * status: starting\n"), Some(true));
        assert_eq!(parse_openrc_state(" * status: stopped\n"), Some(false));
        assert_eq!(parse_openrc_state(" * status: crashed\n"), Some(false));
        assert_eq!(parse_openrc_state(" * status: inactive\n"), Some(false));
        assert_eq!(parse_openrc_state(" * status: scheduled\n"), Some(false));
        assert_eq!(parse_openrc_state("no state here\n"), None);
        assert_eq!(parse_openrc_state(""), None);
    }

    #[test]
    fn openrc_hints_use_rc_service() {
        let mut identity = identity(ServiceManager::OpenRcSystem);
        identity.unit = "dfrelay".into();
        assert_eq!(
            identity.command_hint(ServiceAction::Start),
            "sudo rc-service dfrelay start"
        );
        assert_eq!(
            identity.command_hint(ServiceAction::Stop),
            "sudo rc-service dfrelay stop"
        );
        assert_eq!(
            identity.command_hint(ServiceAction::Restart),
            "sudo rc-service dfrelay restart"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn openrc_is_controllable_but_requires_matching_uid() {
        let mut svc = identity(ServiceManager::OpenRcSystem);
        svc.unit = "dfrelay".into();
        assert!(ensure_supported(&svc, ServiceAction::Start).is_ok());
        svc.uid = current_uid().wrapping_add(1);
        assert!(matches!(
            ensure_supported(&svc, ServiceAction::Start),
            Err(ServiceError::Unsupported(_))
        ));

        let mut system = identity(ServiceManager::SystemdSystem);
        system.uid = current_uid();
        assert!(matches!(
            ensure_supported(&system, ServiceAction::Start),
            Err(ServiceError::Unsupported(_))
        ));
    }
}
