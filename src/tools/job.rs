//! Windows job objects: one per command, so an abort can take its whole process
//! tree. A no-op elsewhere, where the process group suffices.

use std::sync::Arc;

/// A job object owning one command's process tree; only `terminate` kills it.
pub(crate) struct ProcessJob {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}

impl ProcessJob {
    /// Create a job; `None` when the OS call fails.
    pub(crate) fn create() -> Option<Arc<Self>> {
        imp::create().map(Arc::new)
    }

    /// Best effort: put `pid` and future children in the job (early forks escape).
    pub(crate) fn try_assign(&self, pid: u32) {
        if let Err(error) = imp::assign(self, pid) {
            tracing::debug!("job object assignment failed for {pid}: {error}");
        }
    }

    /// Terminate every process still in the job.
    pub(crate) fn terminate(&self) {
        imp::terminate(self);
    }
}

#[cfg(windows)]
mod imp {
    use super::ProcessJob;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    // SAFETY: job handles are process-wide; this wrapper owns the handle.
    unsafe impl Send for ProcessJob {}
    unsafe impl Sync for ProcessJob {}

    pub(super) fn create() -> Option<ProcessJob> {
        // SAFETY: default attributes and an unnamed job; null means failure.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                tracing::debug!(
                    "failed to create a job object; tree termination falls back to taskkill"
                );
                return None;
            }
            Some(ProcessJob { handle })
        }
    }

    pub(super) fn assign(job: &ProcessJob, pid: u32) -> std::io::Result<()> {
        // SAFETY: the pid names a live child; the process handle is closed here.
        unsafe {
            let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if process.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            // Read the error before `CloseHandle` clobbers it.
            let result = match AssignProcessToJobObject(job.handle, process) {
                0 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            };
            CloseHandle(process);
            result
        }
    }

    pub(super) fn terminate(job: &ProcessJob) {
        // SAFETY: the handle is live for the lifetime of the job.
        unsafe {
            TerminateJobObject(job.handle, 1);
        }
    }

    impl Drop for ProcessJob {
        fn drop(&mut self) {
            // SAFETY: the handle is owned by `self`; closing does not kill.
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        #[test]
        fn terminate_kills_an_assigned_process() {
            let job = ProcessJob::create().expect("job object");
            let mut child = Command::new("cmd")
                .args(["/C", "ping", "-n", "30", "127.0.0.1"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn");
            assign(&job, child.id()).expect("assign");
            let start = Instant::now();
            job.terminate();
            child.wait().expect("wait");
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "job termination did not end the child promptly"
            );
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::ProcessJob;

    pub(super) fn create() -> Option<ProcessJob> {
        None
    }

    pub(super) fn assign(_job: &ProcessJob, _pid: u32) -> std::io::Result<()> {
        Ok(())
    }

    pub(super) fn terminate(_job: &ProcessJob) {}
}
