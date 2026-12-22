use super::*;

#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_launchd_state(text: &str) -> (bool, Option<u32>) {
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
pub(super) fn probe_launchd(identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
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
pub(super) fn probe_launchd(_identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
    Err(ServiceError::Unsupported(
        "launchd is only available on macOS".into(),
    ))
}

#[cfg(target_os = "macos")]
pub(super) fn control_launchd(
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
pub(super) fn control_launchd(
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
pub(super) fn kickstart(identity: &ServiceIdentity, restart: bool) -> Result<(), ServiceError> {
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
pub(super) fn bootout(identity: &ServiceIdentity) -> Result<(), ServiceError> {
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
pub(super) fn bootstrap(identity: &ServiceIdentity) -> Result<(), ServiceError> {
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
