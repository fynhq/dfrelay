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
