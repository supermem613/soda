//! Private test-client reservation for the shared active desktop, not a viewer lock.
//! native queries do not acquire it. Never transfer ownership to a viewer thread
//! or hold it while waiting for an isolated test process to exit.

use std::marker::PhantomData;
use std::rc::Rc;

use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentThreadId, ReleaseMutex, WaitForSingleObject, INFINITE,
};

/// Thread-bound recursive kernel ownership; no native handles escape this API.
pub struct ActiveDesktop {
    handle: HANDLE,
    _thread_bound: PhantomData<Rc<()>>,
}

impl ActiveDesktop {
    pub fn reserve() -> Result<Self> {
        unsafe {
            let handle =
                CreateMutexW(None, false, w!("Local\\soda-native-test-active-desktop-v1"))?;
            let mut status = WaitForSingleObject(handle, 0);
            if status == WAIT_TIMEOUT {
                println!(
                    "native-desktop-waiting:{}:{}",
                    std::process::id(),
                    GetCurrentThreadId()
                );
                status = WaitForSingleObject(handle, INFINITE);
            }
            if status == WAIT_OBJECT_0 {
                return Ok(Self {
                    handle,
                    _thread_bound: PhantomData,
                });
            }
            // Abandonment transfers ownership. Release it before closing and
            // explicitly fail; a crashed owner must not become a passing test.
            let error = if status == WAIT_ABANDONED {
                eprintln!(
                    "native-desktop-abandoned:{}:{}",
                    std::process::id(),
                    GetCurrentThreadId()
                );
                ReleaseMutex(handle).err().unwrap_or_else(|| {
                    Error::new(
                        windows::core::HRESULT(0x80004005_u32 as i32),
                        "active desktop reservation abandoned by a crashed test owner",
                    )
                })
            } else if status == WAIT_FAILED {
                Error::from_thread()
            } else {
                Error::new(
                    windows::core::HRESULT(0x80004005_u32 as i32),
                    format!("unexpected active desktop wait status: {}", status.0),
                )
            };
            CloseHandle(handle)?;
            Err(error)
        }
    }
}

impl Drop for ActiveDesktop {
    fn drop(&mut self) {
        unsafe {
            let released = ReleaseMutex(self.handle);
            let closed = CloseHandle(self.handle);
            released.expect("release this thread's active desktop reservation");
            closed.expect("close owned active desktop mutex handle");
        }
    }
}
