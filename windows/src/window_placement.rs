//! Persisted window placement geometry and Win32 capture/restore helpers.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, GetWindowRect, IsIconic, IsZoomed, SystemParametersInfoW, SPI_GETWORKAREA,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
};

pub(crate) const DEFAULT_FRAME_WIDTH: i32 = 1361;
pub(crate) const DEFAULT_FRAME_HEIGHT: i32 = 944;
const MIN_FRAME_WIDTH: i32 = 320;
const MIN_FRAME_HEIGHT: i32 = 240;
const GRAB_MIN_WIDTH: i32 = 120;
const GRAB_MIN_HEIGHT: i32 = 48;
// Windows 10/11 invisible DWM resize borders extend ~7-8px per side at 100%-200% DPI.
const FRAME_OVERHANG_SLACK: i32 = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

pub type WindowPlacementSaver = Box<dyn Fn(WindowPlacement) -> Result<(), String>>;

pub struct WindowPlacementPersistence {
    pub initial: Option<WindowPlacement>,
    pub on_save: WindowPlacementSaver,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl WorkArea {
    pub(crate) fn width(self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    pub(crate) fn height(self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }
}

impl From<RECT> for WorkArea {
    fn from(rect: RECT) -> Self {
        Self {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        }
    }
}

pub(crate) fn default_reset_placement(work: WorkArea) -> WindowPlacement {
    let work_w = work.width().max(1);
    let work_h = work.height().max(1);
    let width = DEFAULT_FRAME_WIDTH.min(work_w);
    let height = DEFAULT_FRAME_HEIGHT.min(work_h);
    let x = work.left.saturating_add((work_w - width).max(0) / 2);
    let y = work.top.saturating_add((work_h - height).max(0) / 2);
    WindowPlacement {
        x,
        y,
        width,
        height,
        maximized: false,
    }
}

pub(crate) fn resolve_saved_placement(saved: WindowPlacement, work: WorkArea) -> WindowPlacement {
    let work_w = work.width().max(1);
    let work_h = work.height().max(1);
    let min_w = MIN_FRAME_WIDTH.min(work_w);
    let min_h = MIN_FRAME_HEIGHT.min(work_h);
    let size_ok = saved.width >= min_w
        && saved.height >= min_h
        && saved.width <= work_w.saturating_add(FRAME_OVERHANG_SLACK)
        && saved.height <= work_h.saturating_add(FRAME_OVERHANG_SLACK);
    if size_ok {
        let grab_w = saved.width.min(GRAB_MIN_WIDTH);
        let grab_h = saved.height.min(GRAB_MIN_HEIGHT);
        let right = saved.x.saturating_add(saved.width);
        let title_visible = saved.y >= work.top
            && saved.y.saturating_add(grab_h) <= work.bottom
            && right.saturating_sub(grab_w) >= work.left
            && saved.x.saturating_add(grab_w) <= work.right;
        if title_visible {
            return saved;
        }
    }
    let width = saved.width.clamp(min_w, work_w);
    let height = saved.height.clamp(min_h, work_h);
    let max_x = work.right.saturating_sub(width).max(work.left);
    let max_y = work.bottom.saturating_sub(height).max(work.top);
    let x = saved.x.clamp(work.left, max_x);
    let y = saved.y.clamp(work.top, max_y);
    WindowPlacement {
        x,
        y,
        width,
        height,
        maximized: saved.maximized,
    }
}

pub(crate) unsafe fn primary_work_area() -> Option<WorkArea> {
    let mut work_area = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes into the live stack RECT.
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work_area as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )
        .ok()
        .map(|()| WorkArea::from(work_area))
    }
}

pub(crate) unsafe fn nearest_work_area(saved: WindowPlacement) -> Option<WorkArea> {
    let rect = RECT {
        left: saved.x,
        top: saved.y,
        right: saved.x.saturating_add(saved.width.max(1)),
        bottom: saved.y.saturating_add(saved.height.max(1)),
    };
    // SAFETY: MonitorFromRect and GetMonitorInfoW read/write only stack structs.
    unsafe {
        let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
        if !monitor.is_invalid() {
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                return Some(WorkArea::from(info.rcWork));
            }
        }
        primary_work_area()
    }
}

pub(crate) unsafe fn capture_window_placement(
    frame: HWND,
    last_normal_rect: Option<RECT>,
) -> Option<WindowPlacement> {
    // SAFETY: Caller owns this live frame HWND on its UI thread.
    unsafe {
        let iconic = IsIconic(frame).as_bool();
        let zoomed = IsZoomed(frame).as_bool();
        if !iconic && !zoomed {
            let mut rect = RECT::default();
            if GetWindowRect(frame, &mut rect).is_ok() {
                let width = rect.right.saturating_sub(rect.left);
                let height = rect.bottom.saturating_sub(rect.top);
                if width > 0 && height > 0 {
                    return Some(WindowPlacement {
                        x: rect.left,
                        y: rect.top,
                        width,
                        height,
                        maximized: false,
                    });
                }
            }
        }
        let mut wp = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let has_wp = GetWindowPlacement(frame, &mut wp).is_ok();
        let maximized = zoomed || (has_wp && (wp.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0));
        let normal_rect = last_normal_rect
            .filter(|rect| rect.right > rect.left && rect.bottom > rect.top)
            .or_else(|| {
                has_wp
                    .then_some(wp.rcNormalPosition)
                    .filter(|rect| rect.right > rect.left && rect.bottom > rect.top)
            })?;
        Some(WindowPlacement {
            x: normal_rect.left,
            y: normal_rect.top,
            width: normal_rect.right.saturating_sub(normal_rect.left),
            height: normal_rect.bottom.saturating_sub(normal_rect.top),
            maximized,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIMARY: WorkArea = WorkArea {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };

    #[test]
    fn preserves_valid_placement_on_primary_and_negative_secondary_monitors() {
        let on_primary = WindowPlacement {
            x: 120,
            y: 80,
            width: 1100,
            height: 760,
            maximized: false,
        };
        assert_eq!(resolve_saved_placement(on_primary, PRIMARY), on_primary);

        let secondary = WorkArea {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let on_secondary = WindowPlacement {
            x: -1600,
            y: 90,
            width: 1200,
            height: 800,
            maximized: true,
        };
        assert_eq!(
            resolve_saved_placement(on_secondary, secondary),
            on_secondary
        );
    }

    #[test]
    fn preserves_snapped_window_with_dwm_border_overhang() {
        let snapped_left = WindowPlacement {
            x: -7,
            y: 0,
            width: 974,
            height: 1047,
            maximized: false,
        };
        assert_eq!(resolve_saved_placement(snapped_left, PRIMARY), snapped_left);
    }

    #[test]
    fn clamps_offscreen_and_disconnected_monitor_placement_into_work_area() {
        let disconnected = WindowPlacement {
            x: 2500,
            y: 120,
            width: 1100,
            height: 760,
            maximized: false,
        };
        assert_eq!(
            resolve_saved_placement(disconnected, PRIMARY),
            WindowPlacement {
                x: 820,
                y: 120,
                width: 1100,
                height: 760,
                maximized: false,
            }
        );

        let title_above_top = WindowPlacement {
            x: 100,
            y: -40,
            width: 1000,
            height: 700,
            maximized: false,
        };
        assert_eq!(
            resolve_saved_placement(title_above_top, PRIMARY),
            WindowPlacement {
                x: 100,
                y: 0,
                width: 1000,
                height: 700,
                maximized: false,
            }
        );
    }

    #[test]
    fn clamps_oversized_and_undersized_dimensions_while_keeping_maximized_flag() {
        let oversized = WindowPlacement {
            x: 0,
            y: 0,
            width: 3000,
            height: 2000,
            maximized: true,
        };
        assert_eq!(
            resolve_saved_placement(oversized, PRIMARY),
            WindowPlacement {
                x: 0,
                y: 0,
                width: 1920,
                height: 1040,
                maximized: true,
            }
        );

        let undersized = WindowPlacement {
            x: 50,
            y: 50,
            width: 0,
            height: -10,
            maximized: false,
        };
        assert_eq!(
            resolve_saved_placement(undersized, PRIMARY),
            WindowPlacement {
                x: 50,
                y: 50,
                width: MIN_FRAME_WIDTH,
                height: MIN_FRAME_HEIGHT,
                maximized: false,
            }
        );
    }

    #[test]
    fn default_reset_centers_standard_frame_and_clamps_small_displays() {
        assert_eq!(
            default_reset_placement(PRIMARY),
            WindowPlacement {
                x: (1920 - DEFAULT_FRAME_WIDTH) / 2,
                y: (1040 - DEFAULT_FRAME_HEIGHT) / 2,
                width: DEFAULT_FRAME_WIDTH,
                height: DEFAULT_FRAME_HEIGHT,
                maximized: false,
            }
        );

        let small = WorkArea {
            left: 10,
            top: 20,
            right: 1034,
            bottom: 788,
        };
        assert_eq!(
            default_reset_placement(small),
            WindowPlacement {
                x: 10,
                y: 20,
                width: 1024,
                height: 768,
                maximized: false,
            }
        );
    }
}
