use super::*;

#[cfg(any(target_os = "linux", test))]
pub(super) fn parse_openrc_state(text: &str) -> Option<bool> {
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
pub(super) fn rc_service_path() -> Result<PathBuf, ServiceError> {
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
pub(super) fn probe_openrc(identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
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
pub(super) fn probe_openrc(_identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
    Err(ServiceError::Unsupported(
        "OpenRC is only available on Linux".into(),
    ))
}

#[cfg(target_os = "linux")]
pub(super) fn control_openrc(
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
pub(super) fn control_openrc(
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
pub(super) fn run_rc_service(identity: &ServiceIdentity, verb: &str) -> Result<(), ServiceError> {
    let rc_service = rc_service_path()?;
    let mut command = Command::new(rc_service);
    command.arg(&identity.unit).arg(verb);
    run_command(command, &format!("rc-service {verb}"))
}
