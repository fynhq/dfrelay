use super::*;

pub(super) struct ChildSignal {
    pub(super) pid: u32,
    #[cfg(target_os = "linux")]
    pub(super) pidfd: std::os::fd::RawFd,
    #[cfg(unix)]
    pub(super) start_time: Option<(u64, u64)>,
}

impl ChildSignal {
    pub(super) fn new(pid: u32) -> Self {
        #[cfg(target_os = "linux")]
        let pidfd = {
            if pid == 0 {
                -1
            } else {
                // SAFETY: pidfd_open only observes the existing child pid and allocates no memory.
                let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) }
                    as std::os::fd::RawFd;
                if fd >= 0 {
                    // SAFETY: fd is a descriptor owned by this process; fcntl does not retain it.
                    unsafe {
                        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                    }
                }
                fd
            }
        };
        Self {
            pid,
            #[cfg(target_os = "linux")]
            pidfd,
            #[cfg(unix)]
            start_time: process_start_time(pid),
        }
    }

    pub(super) fn terminate(&self) -> std::io::Result<()> {
        #[cfg(target_os = "linux")]
        if self.pidfd >= 0 {
            // SAFETY: pidfd refers to the spawned child and the null siginfo pointer is allowed.
            let result = unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    self.pidfd,
                    libc::SIGTERM,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            };
            if result == 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            return Err(err);
        }
        if self.pid == 0 {
            return Ok(());
        }
        #[cfg(unix)]
        {
            let Some(start) = self.start_time else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "cannot verify sing-box process identity before signalling",
                ));
            };
            if process_start_time(self.pid) != Some(start) {
                return Ok(());
            }
        }
        // SAFETY: kill has no memory-safety preconditions. The fallback path
        // verifies the process start time first to close the pid-reuse window.
        let result = unsafe { libc::kill(self.pid as libc::pid_t, libc::SIGTERM) };
        if result == 0 {
            Ok(())
        } else {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(err)
            }
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for ChildSignal {
    fn drop(&mut self) {
        if self.pidfd >= 0 {
            // SAFETY: pidfd is owned by this value and is not used after close.
            unsafe {
                libc::close(self.pidfd);
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn configure_parent_death_signal(command: &mut Command) {
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: this closure runs in the forked child before exec and only invokes
    // async-signal-safe syscalls/getpid; it allocates no heap memory.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

#[cfg(target_os = "macos")]
pub(super) fn process_start_time(pid: u32) -> Option<(u64, u64)> {
    if pid == 0 {
        return None;
    }
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>();
    // SAFETY: info points to a writable proc_bsdinfo and the size matches its layout.
    let result = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size as libc::c_int,
        )
    };
    if result == size as libc::c_int {
        // SAFETY: proc_pidinfo reported that it filled the whole structure.
        let info = unsafe { info.assume_init() };
        Some((info.pbi_start_tvsec, info.pbi_start_tvusec))
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
pub(super) fn process_start_time(pid: u32) -> Option<(u64, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let end = stat.rfind(')')?;
    let fields: Vec<&str> = stat[end + 1..].split_whitespace().collect();
    let ticks = fields.get(19)?.parse::<u64>().ok()?;
    Some((ticks, 0))
}

#[cfg(unix)]
pub(super) fn is_expected_process(pid: u32, start_time: (u64, u64)) -> bool {
    if pid == 0 || process_start_time(pid) != Some(start_time) {
        return false;
    }
    // SAFETY: signal 0 only checks existence and permissions.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[cfg(unix)]
pub(super) async fn cleanup_orphan(paths: &Paths, logger: &Logger) {
    let path = paths.child_state();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let state = match serde_json::from_str::<ChildState>(&text) {
        Ok(state) => state,
        Err(_) => {
            let _ = std::fs::remove_file(&path);
            logger.app(
                LogLevel::Warn,
                "removed an invalid sing-box child-state file",
            );
            return;
        }
    };
    if !is_expected_process(state.pid, state.start_time) {
        let _ = std::fs::remove_file(&path);
        return;
    }
    logger.app(
        LogLevel::Warn,
        format!(
            "terminating orphaned sing-box process {} from a previous daemon",
            state.pid
        ),
    );
    // SAFETY: pid identity was verified by process start time before signalling.
    unsafe { libc::kill(state.pid as libc::pid_t, libc::SIGTERM) };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if !is_expected_process(state.pid, state.start_time) {
            let _ = std::fs::remove_file(&path);
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    logger.app(
        LogLevel::Warn,
        format!("forcing orphaned sing-box process {} to exit", state.pid),
    );
    // SAFETY: pid identity was verified again above and the process ignored SIGTERM.
    unsafe { libc::kill(state.pid as libc::pid_t, libc::SIGKILL) };
    let _ = std::fs::remove_file(&path);
}

#[cfg(not(unix))]
pub(super) async fn cleanup_orphan(_paths: &Paths, _logger: &Logger) {}

#[cfg(unix)]
pub(super) fn record_child_state(paths: &Paths, pid: u32) -> Option<std::path::PathBuf> {
    let start_time = process_start_time(pid)?;
    let path = paths.child_state();
    let state = ChildState { pid, start_time };
    let text = serde_json::to_vec(&state).ok()?;
    fsutil::write_private_atomic(&path, &text).ok()?;
    Some(path)
}

#[cfg(not(unix))]
pub(super) fn record_child_state(_paths: &Paths, _pid: u32) -> Option<std::path::PathBuf> {
    None
}
