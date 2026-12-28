use super::*;

#[cfg(any(target_os = "linux", test))]
pub(super) fn parse_systemd_show(text: &str) -> (Option<String>, Option<String>, Option<u32>) {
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
pub(super) fn systemctl_path() -> Result<PathBuf, ServiceError> {
    for path in ["/usr/bin/systemctl", "/bin/systemctl"] {
        if Path::new(path).is_file() {
            return Ok(PathBuf::from(path));
        }
    }
    if std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("systemctl").is_file()))
    {
        return Ok(PathBuf::from("systemctl"));
    }
    Err(ServiceError::Command(
        "systemctl was not found in /usr/bin, /bin, or PATH".into(),
    ))
}

#[cfg(target_os = "linux")]
pub(super) fn probe_systemd(identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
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
        Some("active" | "activating" | "reloading" | "deactivating")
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
pub(super) fn probe_systemd(_identity: &ServiceIdentity) -> Result<ProbeState, ServiceError> {
    Err(ServiceError::Unsupported(
        "systemd is only available on Linux".into(),
    ))
}

#[cfg(target_os = "linux")]
pub(super) fn control_systemd(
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
pub(super) fn control_systemd(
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
pub(super) fn run_systemctl(identity: &ServiceIdentity, verb: &str) -> Result<(), ServiceError> {
    let systemctl = systemctl_path()?;
    let mut command = Command::new(systemctl);
    command.args(["--user", verb]).arg(&identity.unit);
    run_command(command, &format!("systemctl --user {verb}"))
}
