#![allow(unsafe_code)]

use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum JobObjectError {
    #[error("failed to create Win32 job object: {source}")]
    CreateFailed {
        #[source]
        source: io::Error,
    },
    #[error("failed to configure JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: {source}")]
    ConfigureFailed {
        #[source]
        source: io::Error,
    },
    #[error("failed to open target process {pid} for job assignment: {source}")]
    OpenProcessFailed {
        pid: u32,
        #[source]
        source: io::Error,
    },
    #[error("failed to assign process to job object: {source}")]
    AssignFailed {
        #[source]
        source: io::Error,
    },
    #[error("failed to terminate job object: {source}")]
    TerminateFailed {
        #[source]
        source: io::Error,
    },
    #[error("failed to query process membership in job object: {source}")]
    QueryFailed {
        #[source]
        source: io::Error,
    },
    #[error("cannot assign null process handle to job object")]
    NullProcessHandle,
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::ptr;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    use super::JobObjectError;

    struct OwnedProcessHandle(HANDLE);

    impl OwnedProcessHandle {
        fn open(pid: u32, access: u32) -> Result<Self, JobObjectError> {
            // SAFETY: `OpenProcess` is a standard kernel32 call taking value parameters.
            // The returned handle is checked for null/INVALID_HANDLE_VALUE before wrapping.
            let handle = unsafe { OpenProcess(access, 0, pid) };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return Err(JobObjectError::OpenProcessFailed {
                    pid,
                    source: io::Error::last_os_error(),
                });
            }
            Ok(Self(handle))
        }

        const fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for OwnedProcessHandle {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a valid owned handle returned by `OpenProcess` and closed once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    /// RAII Win32 Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    ///
    /// Dropping this guard closes the job handle and instructs Windows to terminate every
    /// process still inside the bound process tree, preventing orphaned child agents/MCP servers.
    #[derive(Debug)]
    pub struct JobObject {
        handle: HANDLE,
    }

    // SAFETY: Win32 kernel Job Object handles are process-global kernel objects safe to move
    // across threads and reference from concurrent Win32 calls (`AssignProcessToJobObject`,
    // `TerminateJobObject`, `IsProcessInJob`), while `CloseHandle` runs exclusively in `Drop`.
    unsafe impl Send for JobObject {}
    // SAFETY: See above; all `&self` operations invoke thread-safe kernel32 APIs without
    // closing or mutating `self.handle`.
    unsafe impl Sync for JobObject {}

    impl JobObject {
        pub fn create_kill_on_close() -> Result<Self, JobObjectError> {
            // SAFETY: Null security attributes and null name create a private anonymous job
            // object owned by this process.
            let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return Err(JobObjectError::CreateFailed {
                    source: io::Error::last_os_error(),
                });
            }

            let job = Self { handle };

            // SAFETY: `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` is a plain C POD struct where all-zero
            // bits represent default/unset limits.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            let info_len = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                .expect("JOBOBJECT_EXTENDED_LIMIT_INFORMATION size fits in u32");

            // SAFETY: `job.handle` is valid, `info` is properly initialized and lives through the
            // call, and `info_len` matches the exact byte size of `info`.
            let configured = unsafe {
                SetInformationJobObject(
                    job.handle,
                    JobObjectExtendedLimitInformation,
                    ptr::addr_of!(info).cast::<c_void>(),
                    info_len,
                )
            };
            if configured == 0 {
                return Err(JobObjectError::ConfigureFailed {
                    source: io::Error::last_os_error(),
                });
            }

            Ok(job)
        }

        /// Assigns an existing Win32 process handle to this job object.
        fn assign_process_handle(&self, raw_handle: *mut c_void) -> Result<(), JobObjectError> {
            if raw_handle.is_null() || raw_handle == INVALID_HANDLE_VALUE {
                return Err(JobObjectError::NullProcessHandle);
            }
            // SAFETY: `self.handle` is a valid Job Object handle owned by `self`, and `raw_handle`
            // is a valid Win32 process handle owned by `OwnedProcessHandle` for the duration of this call.
            let ok = unsafe { AssignProcessToJobObject(self.handle, raw_handle) };
            if ok == 0 {
                return Err(JobObjectError::AssignFailed {
                    source: io::Error::last_os_error(),
                });
            }
            Ok(())
        }

        /// Opens a process by PID with `PROCESS_SET_QUOTA | PROCESS_TERMINATE` and binds it.
        pub fn assign_pid(&self, pid: u32) -> Result<(), JobObjectError> {
            let proc_handle =
                OwnedProcessHandle::open(pid, PROCESS_SET_QUOTA | PROCESS_TERMINATE)?;
            self.assign_process_handle(proc_handle.raw())
        }

        /// Explicitly terminates every process currently in this job with `exit_code`.
        pub fn terminate(&self, exit_code: u32) -> Result<(), JobObjectError> {
            // SAFETY: `self.handle` is a valid owned Job Object handle alive for the entire `&self` borrow.
            let ok = unsafe { TerminateJobObject(self.handle, exit_code) };
            if ok == 0 {
                return Err(JobObjectError::TerminateFailed {
                    source: io::Error::last_os_error(),
                });
            }
            Ok(())
        }

        /// Returns whether the live process `pid` is currently a member of this job object.
        pub fn is_process_assigned(&self, pid: u32) -> Result<bool, JobObjectError> {
            let proc_handle = OwnedProcessHandle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
            let mut in_job: i32 = 0;
            // SAFETY: Both `proc_handle.raw()` and `self.handle` are valid Win32 handles, and
            // `in_job` is a valid mutable `BOOL` out-pointer.
            let ok = unsafe { IsProcessInJob(proc_handle.raw(), self.handle, &raw mut in_job) };
            if ok == 0 {
                return Err(JobObjectError::QueryFailed {
                    source: io::Error::last_os_error(),
                });
            }
            Ok(in_job != 0)
        }
    }

    impl Drop for JobObject {
        fn drop(&mut self) {
            // SAFETY: `self.handle` is exclusively owned by this `JobObject` and closed strictly once.
            // Because `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` is set, closing the last handle kills
            // all remaining processes in the bound tree.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::JobObjectError;

    #[derive(Debug)]
    pub struct JobObject;

    impl JobObject {
        pub const fn create_kill_on_close() -> Result<Self, JobObjectError> {
            Ok(Self)
        }

        pub const fn assign_pid(&self, _pid: u32) -> Result<(), JobObjectError> {
            Ok(())
        }

        pub const fn terminate(&self, _exit_code: u32) -> Result<(), JobObjectError> {
            Ok(())
        }

        pub const fn is_process_assigned(&self, _pid: u32) -> Result<bool, JobObjectError> {
            Ok(false)
        }
    }
}

pub use platform::JobObject;
