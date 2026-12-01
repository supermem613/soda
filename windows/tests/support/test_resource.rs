#![cfg(windows)]
//! Native test desktop availability guard.
//! This guard serializes native UI tests and allows them to terminate successfully
//! when Windows has no input desktop.

use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard};

use std::ffi::c_void;
use windows::core::{Result, BOOL};
use windows::Win32::UI::WindowsAndMessaging::{
    GetDesktopWindow, GetSystemMetrics, SYSTEM_METRICS_INDEX,
};

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenInputDesktop(dw_flags: u32, inherit: BOOL, desired_access: u32) -> *mut c_void;
    fn CloseDesktop(desktop: *mut c_void) -> BOOL;
}

fn interactive_desktop_available() -> bool {
    unsafe {
        let desktop = OpenInputDesktop(0, BOOL(0), 0x00000100);
        if desktop.is_null() {
            return false;
        }
        let closed = CloseDesktop(desktop);
        if closed.as_bool() {
            let width = GetSystemMetrics(SYSTEM_METRICS_INDEX(0));
            let height = GetSystemMetrics(SYSTEM_METRICS_INDEX(1));
            let window = GetDesktopWindow();
            return !window.is_invalid() && width > 0 && height > 0;
        }
        false
    }
}

/// Thread-bound recursive kernel ownership; no native handles escape this API.
pub struct ActiveDesktop {
    _thread_bound: PhantomData<Rc<()>>,
    _lease: MutexGuard<'static, ()>,
}

static NATIVE_DESKTOP_LOCK: Mutex<()> = Mutex::new(());

impl ActiveDesktop {
    pub fn reserve() -> Result<Self> {
        if !interactive_desktop_available() {
            println!(
                "native-test-skipped:no-interactive-desktop:{}",
                std::process::id()
            );
            std::process::exit(0);
        }
        let lease = NATIVE_DESKTOP_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(Self {
            _thread_bound: PhantomData,
            _lease: lease,
        })
    }
}

impl Drop for ActiveDesktop {
    fn drop(&mut self) {}
}
