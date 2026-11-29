//! Direct Win32 process liveness and start-time queries.
//!
//! Queries one process handle via `GetCurrentProcess` or `OpenProcess`
//! (`PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE`) +
//! `WaitForSingleObject(..., 0)` + `GetProcessTimes` instead of taking a
//! full-system `CreateToolhelp32Snapshot` process snapshot.

/// Result of a direct process query for one PID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessQuery {
    /// Process is alive and its creation time (whole seconds since UNIX_EPOCH) was read.
    Alive { start_time_secs: u64 },
    /// Process does not exist or has already exited.
    NotRunning,
    /// Query could not decide (access denied, transient error, or non-Windows host).
    Fallback,
}

/// Converts a Windows `FILETIME` (100 ns ticks since 1601-01-01) into whole seconds
/// since `UNIX_EPOCH` (1970-01-01), matching `sysinfo::Process::start_time()`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const fn unix_secs_from_filetime(low: u32, high: u32) -> u64 {
    const WINDOWS_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
    let ticks = ((high as u64) << 32) | (low as u64);
    (ticks / 10_000_000).saturating_sub(WINDOWS_TO_UNIX_EPOCH_SECS)
}

#[cfg(windows)]
pub fn query_process(pid: u32) -> ProcessQuery {
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetProcessTimes, OpenProcess, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    fn read_start_time_secs(handle: HANDLE) -> Option<u64> {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user).ok()? };
        Some(unix_secs_from_filetime(
            creation.dwLowDateTime,
            creation.dwHighDateTime,
        ))
    }

    if pid == 0 {
        return ProcessQuery::NotRunning;
    }

    if pid == std::process::id() {
        let handle = unsafe { GetCurrentProcess() };
        return match read_start_time_secs(handle) {
            Some(start_time_secs) => ProcessQuery::Alive { start_time_secs },
            None => ProcessQuery::Fallback,
        };
    }

    // OpenProcess returns ERROR_INVALID_PARAMETER when the PID does not exist.
    // All other failures (access denied, resource exhaustion) stay conservative
    // via Fallback so a live lock holder is never mistaken for dead.
    let handle = match unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    } {
        Ok(handle) => OwnedHandle(handle),
        Err(error) if error.code() == ERROR_INVALID_PARAMETER.to_hresult() => {
            return ProcessQuery::NotRunning;
        }
        Err(_) => return ProcessQuery::Fallback,
    };

    // WaitForSingleObject(..., 0) checks kernel process-object signaling rather
    // than GetExitCodeProcess, so an exited process returning 259 (STILL_ACTIVE)
    // while another handle keeps its object alive still reports NotRunning.
    match unsafe { WaitForSingleObject(handle.0, 0) } {
        WAIT_OBJECT_0 => ProcessQuery::NotRunning,
        WAIT_TIMEOUT => match read_start_time_secs(handle.0) {
            Some(start_time_secs) => ProcessQuery::Alive { start_time_secs },
            None => ProcessQuery::Fallback,
        },
        _ => ProcessQuery::Fallback,
    }
}

#[cfg(not(windows))]
pub fn query_process(pid: u32) -> ProcessQuery {
    if pid == 0 {
        ProcessQuery::NotRunning
    } else {
        ProcessQuery::Fallback
    }
}

#[cfg(test)]
mod tests {
    use super::{query_process, unix_secs_from_filetime, ProcessQuery};

    #[test]
    fn converts_unix_epoch_filetime_to_zero() {
        // 1970-01-01T00:00:00Z in 100ns ticks since 1601-01-01 is 116_444_736_000_000_000.
        let epoch_ticks: u64 = 116_444_736_000_000_000;
        let low = epoch_ticks as u32;
        let high = (epoch_ticks >> 32) as u32;
        assert_eq!(unix_secs_from_filetime(low, high), 0);

        let plus_one_hour = epoch_ticks + 3_600 * 10_000_000;
        assert_eq!(
            unix_secs_from_filetime(plus_one_hour as u32, (plus_one_hour >> 32) as u32),
            3_600
        );
    }

    #[test]
    fn pid_zero_is_not_running() {
        assert_eq!(query_process(0), ProcessQuery::NotRunning);
    }

    #[cfg(windows)]
    #[test]
    fn current_process_is_alive_with_nonzero_start_time() {
        match query_process(std::process::id()) {
            ProcessQuery::Alive { start_time_secs } => {
                assert!(
                    start_time_secs > 1_700_000_000,
                    "expected recent unix start time, got {start_time_secs}"
                );
            }
            other => panic!("expected current process Alive, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn exited_child_process_reports_not_running() {
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "exit", "0"])
            .spawn()
            .expect("spawn short-lived child");
        let child_pid = child.id();
        let status = child.wait().expect("wait for short-lived child");
        assert!(status.success());
        assert_eq!(query_process(child_pid), ProcessQuery::NotRunning);
    }

    #[cfg(windows)]
    #[test]
    fn exited_child_with_exit_code_259_and_retained_handle_reports_not_running() {
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "exit", "259"])
            .spawn()
            .expect("spawn exit-259 child");
        let child_pid = child.id();
        let status = child.wait().expect("wait for exit-259 child");
        assert_eq!(status.code(), Some(259));
        // Keep `child` alive across `query_process` so Windows retains the process object.
        assert_eq!(query_process(child_pid), ProcessQuery::NotRunning);
        drop(child);
    }
}
