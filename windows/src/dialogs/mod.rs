use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateFontIndirectW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetMonitorInfoW, GetStockObject, InvalidateRect, LineTo, MonitorFromWindow, MoveToEx,
    RoundRect, SelectObject, SetBkColor, SetBkMode, SetDCBrushColor, SetDCPenColor, SetTextColor,
    DC_BRUSH, DC_PEN, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, LOGFONTW, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_SETREADONLY, EM_SETSEL, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, IsWindowEnabled, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect,
    GetWindowLongPtrW, GetWindowRect, IsWindowVisible, LoadCursorW, MoveWindow, PostMessageW,
    RegisterClassW, SendMessageW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    BS_OWNERDRAW, CS_DROPSHADOW, CW_USEDEFAULT, EN_CHANGE, ES_AUTOHSCROLL, GWLP_USERDATA,
    GWLP_WNDPROC, HMENU, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT,
    HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IDC_ARROW, MA_NOACTIVATE, MINMAXINFO, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CREATE,
    WM_CTLCOLOREDIT, WM_DESTROY, WM_DRAWITEM, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_GETTEXT,
    WM_GETTEXTLENGTH, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_MOVE, WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_SETFONT, WM_SIZE, WNDCLASSW,
    WNDPROC, WS_CHILD, WS_CLIPCHILDREN, WS_POPUP, WS_TABSTOP, WS_VISIBLE,
};
#[cfg(feature = "test-probe")]
use windows::Win32::UI::WindowsAndMessaging::{ES_MULTILINE, ES_READONLY};

pub(crate) const APPLY_ACTION_COMMAND: usize = 10;
pub(crate) const CANCEL_ACTION_COMMAND: usize = 11;
pub(crate) const ACTION_INPUT_CONTROL: usize = 12;
pub(crate) const ACTION_LINE_CONTROL: usize = 16;
pub(crate) const CLOSE_REVIEW_COMMAND: usize = 45;
pub(crate) const REVIEW_TEXT_CONTROL: usize = 48;

pub(crate) struct DoubleBuffer {
    target: HDC,
    mem_dc: HDC,
    bitmap: HBITMAP,
    prev: HGDIOBJ,
    width: i32,
    height: i32,
}

impl DoubleBuffer {
    /// SAFETY: `target` must be a valid GDI device context for the duration of the returned guard.
    pub(crate) unsafe fn new(target: HDC, width: i32, height: i32) -> Option<Self> {
        let mem_dc = unsafe { CreateCompatibleDC(Some(target)) };
        if mem_dc.is_invalid() {
            return None;
        }
        let bitmap = unsafe { CreateCompatibleBitmap(target, width, height) };
        if bitmap.is_invalid() {
            let _ = unsafe { DeleteDC(mem_dc) };
            return None;
        }
        let prev = unsafe { SelectObject(mem_dc, bitmap.into()) };
        if prev.is_invalid() {
            let _ = unsafe { DeleteObject(bitmap.into()) };
            let _ = unsafe { DeleteDC(mem_dc) };
            return None;
        }
        Some(Self {
            target,
            mem_dc,
            bitmap,
            prev,
            width,
            height,
        })
    }

    pub(crate) fn dc(&self) -> HDC {
        self.mem_dc
    }

    pub(crate) fn blit(&self) {
        // SAFETY: `target` and `mem_dc` are valid compatible DCs owned by this guard.
        unsafe {
            let _ = BitBlt(
                self.target,
                0,
                0,
                self.width,
                self.height,
                Some(self.mem_dc),
                0,
                0,
                SRCCOPY,
            );
        }
    }
}

impl Drop for DoubleBuffer {
    fn drop(&mut self) {
        // SAFETY: Restores previous bitmap before destroying owned bitmap and memory DC.
        unsafe {
            SelectObject(self.mem_dc, self.prev);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.mem_dc);
        }
    }
}

const ACTION_DIALOG_CLASS: PCWSTR = w!("SodaNativeActionDialogPopup");
const CL_DROPDOWN_CLASS: PCWSTR = w!("SodaNativeClDropdownPopup");
const BLAME_DIALOG_CLASS: PCWSTR = w!("SodaNativeBlameDialogPopup");

const BLAME_FILTER_CONTROL: isize = 201;
const BLAME_COPY_CONTROL: isize = 202;

pub(crate) const BLAME_COPY_MESSAGE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 52;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActionDialogKind {
    Assign,
    AssignLine,
    Revert,
    RevertChangelist,
    SubmitChangelist,
}

impl ActionDialogKind {
    fn title(self) -> &'static str {
        match self {
            Self::Assign => "Assign file to changelist",
            Self::AssignLine => "Assign changed line",
            Self::Revert => "Revert file",
            Self::RevertChangelist => "Revert changelist",
            Self::SubmitChangelist => "Submit changelist",
        }
    }

    fn primary_label(self) -> &'static str {
        match self {
            Self::Assign => "Assign file",
            Self::AssignLine => "Assign line",
            Self::Revert => "Revert file",
            Self::RevertChangelist => "Revert changelist",
            Self::SubmitChangelist => "Submit changelist",
        }
    }

    fn is_destructive(self) -> bool {
        matches!(self, Self::Revert | Self::RevertChangelist)
    }

    fn is_changelist(self) -> bool {
        matches!(self, Self::RevertChangelist | Self::SubmitChangelist)
    }
}

pub(crate) struct AssignableFileItem {
    pub path: String,
    pub changelist: String,
}

pub(crate) struct ActionDialogRequest {
    pub kind: ActionDialogKind,
    pub file: String,
    pub changelist: String,
    pub changelist_files: Vec<String>,
    pub existing_changelists: Vec<String>,
    pub assignable_files: Vec<AssignableFileItem>,
    pub initial_line: String,
    pub dark: bool,
}

#[derive(Clone, Copy)]
struct DialogPalette {
    surface: COLORREF,
    header: COLORREF,
    raised: COLORREF,
    row_alt: COLORREF,
    hover: COLORREF,
    selected: COLORREF,
    border: COLORREF,
    divider: COLORREF,
    text: COLORREF,
    muted: COLORREF,
    accent: COLORREF,
    accent_hover: COLORREF,
    accent_text: COLORREF,
    danger: COLORREF,
    danger_hover: COLORREF,
    danger_tint: COLORREF,
    danger_border: COLORREF,
    badge_bg: COLORREF,
    badge_text: COLORREF,
    warn_bg: COLORREF,
    warn_text: COLORREF,
    button_bg: COLORREF,
    button_hover: COLORREF,
    disabled_bg: COLORREF,
    disabled_text: COLORREF,
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

fn dialog_palette(dark: bool) -> DialogPalette {
    if dark {
        DialogPalette {
            surface: rgb(0x16, 0x1B, 0x24),
            header: rgb(0x1B, 0x22, 0x2E),
            raised: rgb(0x1F, 0x27, 0x35),
            row_alt: rgb(0x1A, 0x20, 0x2B),
            hover: rgb(0x25, 0x2F, 0x40),
            selected: rgb(0x21, 0x35, 0x54),
            border: rgb(0x34, 0x3E, 0x4F),
            divider: rgb(0x28, 0x31, 0x40),
            text: rgb(0xE8, 0xEE, 0xF8),
            muted: rgb(0x8D, 0x99, 0xAE),
            accent: rgb(0x2F, 0x81, 0xF7),
            accent_hover: rgb(0x46, 0x93, 0xFA),
            accent_text: rgb(0xFF, 0xFF, 0xFF),
            danger: rgb(0xDA, 0x36, 0x33),
            danger_hover: rgb(0xEE, 0x4C, 0x49),
            danger_tint: rgb(0x2E, 0x1A, 0x1E),
            danger_border: rgb(0x7A, 0x2E, 0x34),
            badge_bg: rgb(0x21, 0x34, 0x52),
            badge_text: rgb(0x79, 0xC0, 0xFF),
            warn_bg: rgb(0x3A, 0x2D, 0x19),
            warn_text: rgb(0xE3, 0xB3, 0x41),
            button_bg: rgb(0x24, 0x2D, 0x3C),
            button_hover: rgb(0x2E, 0x39, 0x4C),
            disabled_bg: rgb(0x20, 0x26, 0x31),
            disabled_text: rgb(0x63, 0x6E, 0x7E),
        }
    } else {
        DialogPalette {
            surface: rgb(0xFF, 0xFF, 0xFF),
            header: rgb(0xF5, 0xF8, 0xFB),
            raised: rgb(0xF6, 0xF8, 0xFA),
            row_alt: rgb(0xF8, 0xFA, 0xFC),
            hover: rgb(0xEC, 0xF2, 0xF8),
            selected: rgb(0xDD, 0xF0, 0xFF),
            border: rgb(0xD0, 0xD7, 0xDE),
            divider: rgb(0xE4, 0xE9, 0xEF),
            text: rgb(0x1F, 0x23, 0x28),
            muted: rgb(0x57, 0x60, 0x6A),
            accent: rgb(0x09, 0x69, 0xDA),
            accent_hover: rgb(0x05, 0x50, 0xAE),
            accent_text: rgb(0xFF, 0xFF, 0xFF),
            danger: rgb(0xCF, 0x22, 0x2E),
            danger_hover: rgb(0xA4, 0x0E, 0x26),
            danger_tint: rgb(0xFF, 0xEB, 0xE9),
            danger_border: rgb(0xF2, 0x99, 0x99),
            badge_bg: rgb(0xDD, 0xF4, 0xFF),
            badge_text: rgb(0x09, 0x69, 0xDA),
            warn_bg: rgb(0xFF, 0xF8, 0xC5),
            warn_text: rgb(0x9A, 0x67, 0x00),
            button_bg: rgb(0xF3, 0xF6, 0xF9),
            button_hover: rgb(0xE7, 0xEE, 0xF5),
            disabled_bg: rgb(0xEE, 0xF1, 0xF5),
            disabled_text: rgb(0x8C, 0x95, 0x9F),
        }
    }
}

const COMMIT_STRIPE_DARK: [COLORREF; 8] = [
    rgb(0x58, 0xA6, 0xFF),
    rgb(0x56, 0xD3, 0x64),
    rgb(0xD2, 0xA8, 0xFF),
    rgb(0xFF, 0xA6, 0x57),
    rgb(0xF7, 0x78, 0xBA),
    rgb(0x39, 0xC5, 0xCF),
    rgb(0xE3, 0xB3, 0x41),
    rgb(0xA5, 0xD6, 0xFF),
];

const COMMIT_STRIPE_LIGHT: [COLORREF; 8] = [
    rgb(0x09, 0x69, 0xDA),
    rgb(0x1A, 0x7F, 0x37),
    rgb(0x82, 0x50, 0xDF),
    rgb(0xBC, 0x4C, 0x00),
    rgb(0xBF, 0x39, 0x89),
    rgb(0x1B, 0x7C, 0x83),
    rgb(0x9A, 0x67, 0x00),
    rgb(0x21, 0x8B, 0xFF),
];

fn commit_stripe_color(sha: &str, uncommitted: bool, dark: bool) -> COLORREF {
    if uncommitted {
        return if dark {
            rgb(0xE3, 0xB3, 0x41)
        } else {
            rgb(0xBF, 0x87, 0x00)
        };
    }
    let mut hash: u32 = 2166136261;
    for byte in sha.bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(16777619);
    }
    let palette = if dark {
        &COMMIT_STRIPE_DARK
    } else {
        &COMMIT_STRIPE_LIGHT
    };
    palette[(hash as usize) % palette.len()]
}

unsafe fn apply_dwm_popup_chrome(hwnd: HWND, dark: bool) {
    let dark_flag = i32::from(dark);
    let corner = DWMWCP_ROUND;
    // SAFETY: Valid popup HWND and stack-allocated DWM attribute values.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_flag as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            std::mem::size_of_val(&corner) as u32,
        );
    }
}

fn wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe fn read_window_text(hwnd: HWND) -> String {
    if hwnd.is_invalid() {
        return String::new();
    }
    // SAFETY: Caller passes a valid Win32 window handle on this thread.
    unsafe {
        let len = SendMessageW(hwnd, WM_GETTEXTLENGTH, None, None).0.max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let copied = SendMessageW(
            hwnd,
            WM_GETTEXT,
            Some(WPARAM(buf.len())),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        )
        .0
        .max(0) as usize;
        String::from_utf16_lossy(&buf[..copied.min(buf.len())])
    }
}

unsafe fn make_gdi_font(dpi: i32, pt: i32, weight: i32, face: &str) -> HFONT {
    let mut lf = LOGFONTW {
        lfHeight: -((pt * dpi + 36) / 72),
        lfWeight: weight,
        ..Default::default()
    };
    for (dst, src) in lf.lfFaceName.iter_mut().zip(face.encode_utf16()) {
        *dst = src;
    }
    // SAFETY: Valid LOGFONTW descriptor.
    unsafe { CreateFontIndirectW(&lf) }
}

unsafe fn draw_rounded_box(hdc: HDC, rect: &RECT, radius: i32, fill: COLORREF, border: COLORREF) {
    // SAFETY: Valid GDI device context and stock DC brush/pen.
    unsafe {
        let prev_brush = SelectObject(hdc, GetStockObject(DC_BRUSH));
        let prev_pen = SelectObject(hdc, GetStockObject(DC_PEN));
        SetDCBrushColor(hdc, fill);
        SetDCPenColor(hdc, border);
        let _ = RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius,
            radius,
        );
        SelectObject(hdc, prev_brush);
        SelectObject(hdc, prev_pen);
    }
}

unsafe fn draw_text_str(
    hdc: HDC,
    text: &str,
    rect: &mut RECT,
    format: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: Non-empty UTF-16 slice avoids passing Rust's dangling pointer with len 0 to DrawTextW.
    unsafe { DrawTextW(hdc, &mut wide, rect, format) }
}

unsafe fn draw_pill(
    hdc: HDC,
    font: HFONT,
    x: i32,
    cy: i32,
    text: &str,
    colors: (COLORREF, COLORREF),
    scale: f32,
) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let (bg, fg) = colors;
    let pad_x = (8.0 * scale).round() as i32;
    let height = (20.0 * scale).round() as i32;
    // SAFETY: Valid GDI device context and font handle.
    unsafe {
        let prev_font = SelectObject(hdc, font.into());
        let mut calc = RECT {
            left: 0,
            top: 0,
            right: (260.0 * scale).round() as i32,
            bottom: height,
        };
        let _ = draw_text_str(
            hdc,
            text,
            &mut calc,
            windows::Win32::Graphics::Gdi::DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        let width = (calc.right - calc.left) + pad_x * 2;
        let rect = RECT {
            left: x,
            top: cy - height / 2,
            right: x + width,
            bottom: cy - height / 2 + height,
        };
        draw_rounded_box(hdc, &rect, height, bg, bg);
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, fg);
        let mut text_rect = rect;
        let _ = draw_text_str(
            hdc,
            text,
            &mut text_rect,
            windows::Win32::Graphics::Gdi::DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(hdc, prev_font);
        width
    }
}

fn center_in_owner_work_area(owner: HWND, width: i32, height: i32) -> (i32, i32, i32, i32) {
    let mut owner_rect = RECT::default();
    let mut monitor = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Valid owner HWND and MONITORINFO struct with cbSize set.
    unsafe {
        let _ = GetWindowRect(owner, &mut owner_rect);
        let _ = GetMonitorInfoW(
            MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        );
    }
    let work = monitor.rcWork;
    let work_w = (work.right - work.left).max(320);
    let work_h = (work.bottom - work.top).max(240);
    let w = width.min(work_w - 24).max(280);
    let h = height.min(work_h - 24).max(180);
    let ox = owner_rect.left + ((owner_rect.right - owner_rect.left) - w) / 2;
    let oy = owner_rect.top + ((owner_rect.bottom - owner_rect.top) - h) / 2;
    let x = ox.clamp(work.left + 12, (work.right - w - 12).max(work.left + 12));
    let y = oy.clamp(work.top + 12, (work.bottom - h - 12).max(work.top + 12));
    (x, y, w, h)
}

fn pt_in_rect(rect: &RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

// ---------------------------------------------------------------------------
// ActionDialogPopup + ClDropdownPopup
// ---------------------------------------------------------------------------

struct AssignableFileRow {
    path: String,
    changelist: String,
    checked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DropdownEntry {
    name: String,
    is_create: bool,
    is_current_cl: bool,
    is_exact_input: bool,
}

unsafe fn draw_checkmark(hdc: HDC, rect: &RECT, color: COLORREF, scale: f32) {
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);
    let pen_w = (1.6 * scale).round().max(1.0) as i32;
    let x0 = rect.left + (w * 24) / 100;
    let y0 = rect.top + (h * 52) / 100;
    let x1 = rect.left + (w * 44) / 100;
    let y1 = rect.top + (h * 72) / 100;
    let x2 = rect.left + (w * 78) / 100;
    let y2 = rect.top + (h * 30) / 100;
    // SAFETY: Valid GDI HDC and temporary pen cleaned up before return.
    unsafe {
        let pen = CreatePen(PS_SOLID, pen_w, color);
        let prev = SelectObject(hdc, pen.into());
        let _ = MoveToEx(hdc, x0, y0, None);
        let _ = LineTo(hdc, x1, y1);
        let _ = LineTo(hdc, x2, y2);
        SelectObject(hdc, prev);
        let _ = DeleteObject(pen.into());
    }
}

unsafe fn draw_chevron(hdc: HDC, rect: &RECT, up: bool, color: COLORREF, scale: f32) {
    let cx = (rect.left + rect.right) / 2;
    let cy = (rect.top + rect.bottom) / 2;
    let half_w = (4.0 * scale).round().max(3.0) as i32;
    let half_h = (2.2 * scale).round().max(2.0) as i32;
    let pen_w = (1.4 * scale).round().max(1.0) as i32;
    let (y_edge, y_tip) = if up {
        (cy + half_h, cy - half_h)
    } else {
        (cy - half_h, cy + half_h)
    };
    // SAFETY: Valid GDI HDC and temporary pen cleaned up before return.
    unsafe {
        let pen = CreatePen(PS_SOLID, pen_w, color);
        let prev = SelectObject(hdc, pen.into());
        let _ = MoveToEx(hdc, cx - half_w, y_edge, None);
        let _ = LineTo(hdc, cx, y_tip);
        let _ = LineTo(hdc, cx + half_w, y_edge);
        SelectObject(hdc, prev);
        let _ = DeleteObject(pen.into());
    }
}

mod action_popup;
mod action_state;
mod blame_popup;

pub(crate) use action_popup::ActionDialogPopup;
pub(crate) use blame_popup::BlameDialogPopup;
#[cfg(test)]
pub(super) use blame_popup::{filter_blame_rows, parse_blame_text};

#[cfg(test)]
mod tests;
