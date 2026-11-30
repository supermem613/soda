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

#[cfg(any(test, feature = "test-probe"))]
use crate::window::REVIEW_TEXT_CONTROL;
use crate::window::{
    ACTION_INPUT_CONTROL, ACTION_LINE_CONTROL, APPLY_ACTION_COMMAND, CANCEL_ACTION_COMMAND,
    CLOSE_REVIEW_COMMAND,
};

struct DoubleBuffer {
    target: HDC,
    mem_dc: HDC,
    bitmap: HBITMAP,
    prev: HGDIOBJ,
    width: i32,
    height: i32,
}

impl DoubleBuffer {
    /// SAFETY: `target` must be a valid GDI device context for the duration of the returned guard.
    unsafe fn new(target: HDC, width: i32, height: i32) -> Option<Self> {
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

    fn dc(&self) -> HDC {
        self.mem_dc
    }

    fn blit(&self) {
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

struct ActionPopupState {
    owner: HWND,
    hwnd: HWND,
    dropdown_hwnd: Cell<HWND>,
    input: HWND,
    line: HWND,
    apply: HWND,
    cancel: HWND,
    prev_input_proc: Cell<isize>,
    prev_line_proc: Cell<isize>,
    prev_apply_proc: Cell<isize>,
    prev_cancel_proc: Cell<isize>,
    kind: Cell<ActionDialogKind>,
    file: RefCell<String>,
    changelist: RefCell<String>,
    changelist_files: RefCell<Vec<String>>,
    existing_changelists: RefCell<Vec<String>>,
    assignable_files: RefCell<Vec<AssignableFileRow>>,
    close_rect: Cell<RECT>,
    close_hot: Cell<bool>,
    dropdown_btn_rect: Cell<RECT>,
    dropdown_btn_hot: Cell<bool>,
    dropdown_open: Cell<bool>,
    dropdown_filter_active: Cell<bool>,
    dropdown_hot: Cell<Option<usize>>,
    dropdown_scroll: Cell<i32>,
    dropdown_tracking_mouse: Cell<bool>,
    suppress_en_change: Cell<bool>,
    file_list_rect: Cell<RECT>,
    file_scroll: Cell<i32>,
    hovered_file_row: Cell<Option<usize>>,
    select_all_rect: Cell<RECT>,
    select_none_rect: Cell<RECT>,
    select_all_hot: Cell<bool>,
    select_none_hot: Cell<bool>,
    input_frame: Cell<RECT>,
    line_frame: Cell<RECT>,
    dark: Cell<bool>,
    dpi: Cell<u32>,
    tracking_mouse: Cell<bool>,
    title_font: Cell<HFONT>,
    body_font: Cell<HFONT>,
    label_font: Cell<HFONT>,
    mono_font: Cell<HFONT>,
    edit_brush: Cell<HBRUSH>,
    in_flight: Cell<bool>,
    apply_allowed: Cell<bool>,
}

impl ActionPopupState {
    fn scale(&self) -> f32 {
        (self.dpi.get() as f32 / 96.0).max(1.0)
    }

    fn px(&self, dips: f32) -> i32 {
        (dips * self.scale()).round() as i32
    }

    fn checked_file_count(&self) -> usize {
        self.assignable_files
            .borrow()
            .iter()
            .filter(|row| row.checked)
            .count()
    }

    fn selected_files(&self) -> Vec<String> {
        self.assignable_files
            .borrow()
            .iter()
            .filter(|row| row.checked)
            .map(|row| row.path.clone())
            .collect()
    }

    fn sync_apply_enabled(&self) {
        if self.apply.is_invalid() {
            return;
        }
        let has_files =
            self.kind.get() != ActionDialogKind::Assign || self.checked_file_count() > 0;
        let enabled = !self.in_flight.get() && self.apply_allowed.get() && has_files;
        // SAFETY: Valid owned child button HWND on UI thread.
        unsafe {
            let _ = EnableWindow(self.apply, enabled);
            let _ = InvalidateRect(Some(self.apply), None, false);
        }
    }

    fn dropdown_entries(&self) -> Vec<DropdownEntry> {
        let raw_input = unsafe { read_window_text(self.input) };
        let trimmed = raw_input.trim();
        let needle = trimmed.to_ascii_lowercase();
        let filter_active = self.dropdown_filter_active.get() && !needle.is_empty();
        let current_cl = self.changelist.borrow();
        let existing = self.existing_changelists.borrow();
        let mut entries = Vec::new();
        let mut exact_found = false;
        for name in existing.iter() {
            if name.is_empty() {
                continue;
            }
            if name == trimmed {
                exact_found = true;
            }
            if filter_active && !name.to_ascii_lowercase().contains(&needle) {
                continue;
            }
            entries.push(DropdownEntry {
                name: name.clone(),
                is_create: false,
                is_current_cl: name == current_cl.as_str(),
                is_exact_input: !trimmed.is_empty() && name == trimmed,
            });
        }
        if !trimmed.is_empty() && !exact_found {
            entries.push(DropdownEntry {
                name: trimmed.to_owned(),
                is_create: true,
                is_current_cl: false,
                is_exact_input: true,
            });
        }
        entries
    }

    fn position_and_show_dropdown(&self, entries_len: usize) {
        let dd = self.dropdown_hwnd.get();
        if dd.is_invalid() || entries_len == 0 {
            self.close_dropdown();
            return;
        }
        let frame = self.input_frame.get();
        let row_h = self.px(28.0).max(22);
        let visible_rows = entries_len.clamp(1, 6) as i32;
        let dd_h = visible_rows * row_h + self.px(8.0);
        let dd_w = (frame.right - frame.left).max(self.px(220.0));
        let mut anchor_bottom = POINT {
            x: frame.left,
            y: frame.bottom + self.px(3.0),
        };
        let mut anchor_top = POINT {
            x: frame.left,
            y: frame.top - self.px(3.0),
        };
        let mut monitor = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: Valid popup HWNDs and MONITORINFO struct with cbSize set.
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut anchor_bottom);
            let _ = ClientToScreen(self.hwnd, &mut anchor_top);
            let _ = GetMonitorInfoW(
                MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            );
            let work = monitor.rcWork;
            let x = anchor_bottom
                .x
                .clamp(work.left + 8, (work.right - dd_w - 8).max(work.left + 8));
            let y = if anchor_bottom.y + dd_h <= work.bottom - 8 {
                anchor_bottom.y
            } else {
                (anchor_top.y - dd_h).max(work.top + 8)
            };
            apply_dwm_popup_chrome(dd, self.dark.get());
            let _ = SetWindowPos(dd, None, x, y, dd_w, dd_h, SWP_NOACTIVATE | SWP_NOZORDER);
            let _ = ShowWindow(dd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(dd), None, false);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn open_dropdown(&self, filter_active: bool) {
        if !matches!(
            self.kind.get(),
            ActionDialogKind::Assign | ActionDialogKind::AssignLine
        ) {
            return;
        }
        self.dropdown_filter_active.set(filter_active);
        let entries = self.dropdown_entries();
        if entries.is_empty() {
            self.close_dropdown();
            return;
        }
        self.dropdown_open.set(true);
        let initial_hot = entries
            .iter()
            .position(|entry| entry.is_exact_input)
            .or(Some(0));
        self.dropdown_hot.set(initial_hot);
        let max_scroll = entries.len().saturating_sub(6) as i32;
        let scroll = initial_hot
            .map(|idx| (idx as i32).saturating_sub(5).clamp(0, max_scroll))
            .unwrap_or(0);
        self.dropdown_scroll.set(scroll);
        self.position_and_show_dropdown(entries.len());
    }

    fn refresh_dropdown_after_edit(&self) {
        if !self.dropdown_open.get() {
            return;
        }
        self.dropdown_filter_active.set(true);
        let entries = self.dropdown_entries();
        if entries.is_empty() {
            self.close_dropdown();
            return;
        }
        let hot = self
            .dropdown_hot
            .get()
            .map(|idx| idx.min(entries.len().saturating_sub(1)))
            .or(Some(0));
        self.dropdown_hot.set(hot);
        let max_scroll = entries.len().saturating_sub(6) as i32;
        self.dropdown_scroll
            .set(self.dropdown_scroll.get().clamp(0, max_scroll));
        self.position_and_show_dropdown(entries.len());
    }

    fn close_dropdown(&self) {
        let was_open = self.dropdown_open.replace(false);
        self.dropdown_filter_active.set(false);
        self.dropdown_hot.set(None);
        let dd = self.dropdown_hwnd.get();
        if !dd.is_invalid() {
            // SAFETY: Valid owned dropdown popup HWND on UI thread.
            unsafe {
                let _ = ShowWindow(dd, SW_HIDE);
            }
        }
        if was_open && !self.hwnd.is_invalid() {
            // SAFETY: Valid owned popup HWND on UI thread.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn pick_dropdown_entry(&self, idx: usize) {
        let entries = self.dropdown_entries();
        let Some(entry) = entries.get(idx) else {
            self.close_dropdown();
            return;
        };
        let wide = wide_null(&entry.name);
        self.suppress_en_change.set(true);
        // SAFETY: Valid owned child EDIT HWND on UI thread.
        unsafe {
            let _ = SetWindowTextW(self.input, PCWSTR(wide.as_ptr()));
            let _ = SetFocus(Some(self.input));
            let end = entry.name.encode_utf16().count();
            SendMessageW(
                self.input,
                EM_SETSEL,
                Some(WPARAM(end)),
                Some(LPARAM(end as isize)),
            );
        }
        self.suppress_en_change.set(false);
        self.close_dropdown();
    }

    fn move_dropdown_selection(&self, delta: i32) {
        let entries = self.dropdown_entries();
        if entries.is_empty() {
            self.close_dropdown();
            return;
        }
        let last = entries.len().saturating_sub(1) as i32;
        let next = match self.dropdown_hot.get() {
            Some(current) => (current as i32 + delta).clamp(0, last) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    last as usize
                }
            }
        };
        self.dropdown_hot.set(Some(next));
        let visible = entries.len().min(6) as i32;
        let mut scroll = self.dropdown_scroll.get();
        if (next as i32) < scroll {
            scroll = next as i32;
        } else if (next as i32) >= scroll + visible {
            scroll = (next as i32) - visible + 1;
        }
        let max_scroll = entries.len().saturating_sub(6) as i32;
        self.dropdown_scroll.set(scroll.clamp(0, max_scroll));
        let dd = self.dropdown_hwnd.get();
        if !dd.is_invalid() {
            // SAFETY: Valid owned dropdown popup HWND on UI thread.
            unsafe {
                let _ = InvalidateRect(Some(dd), None, false);
            }
        }
    }

    fn recreate_resources(&self) {
        let dpi = self.dpi.get().max(96) as i32;
        let palette = dialog_palette(self.dark.get());
        // SAFETY: STA owns all popup fonts and brushes.
        unsafe {
            for cell in [
                &self.title_font,
                &self.body_font,
                &self.label_font,
                &self.mono_font,
            ] {
                let old = cell.replace(HFONT::default());
                if !old.is_invalid() {
                    let _ = DeleteObject(old.into());
                }
            }
            let old_brush = self.edit_brush.replace(HBRUSH::default());
            if !old_brush.is_invalid() {
                let _ = DeleteObject(old_brush.into());
            }
            let title = make_gdi_font(dpi, 11, 600, "Segoe UI");
            let body = make_gdi_font(dpi, 9, 400, "Segoe UI");
            let label = make_gdi_font(dpi, 8, 600, "Segoe UI");
            let mono = make_gdi_font(dpi, 9, 400, "Consolas");
            self.title_font.set(title);
            self.body_font.set(body);
            self.label_font.set(label);
            self.mono_font.set(mono);
            self.edit_brush.set(CreateSolidBrush(palette.raised));
            for edit in [self.input, self.line] {
                if !edit.is_invalid() && !body.is_invalid() {
                    SendMessageW(
                        edit,
                        WM_SETFONT,
                        Some(WPARAM(body.0 as usize)),
                        Some(LPARAM(1)),
                    );
                }
            }
        }
    }

    fn desired_size(&self) -> (i32, i32) {
        let kind = self.kind.get();
        let width_dips = match kind {
            ActionDialogKind::Assign => 540.0,
            _ => 500.0,
        };
        let height_dips = match kind {
            ActionDialogKind::Assign => {
                let rows = self.assignable_files.borrow().len().clamp(1, 6) as f32;
                232.0 + rows * 28.0
            }
            ActionDialogKind::AssignLine => 232.0,
            ActionDialogKind::Revert => 228.0,
            ActionDialogKind::RevertChangelist | ActionDialogKind::SubmitChangelist => {
                let rows = self.changelist_files.borrow().len().clamp(1, 7) as f32;
                214.0 + rows * 24.0
            }
        };
        (self.px(width_dips), self.px(height_dips))
    }

    fn layout(&self) {
        let mut rect = RECT::default();
        // SAFETY: Valid popup HWND on UI thread.
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        let pad = self.px(20.0);
        let header_h = self.px(50.0);
        let footer_h = self.px(56.0);
        let close_sz = self.px(28.0);
        self.close_rect.set(RECT {
            left: rect.right - self.px(12.0) - close_sz,
            top: (header_h - close_sz) / 2,
            right: rect.right - self.px(12.0),
            bottom: (header_h + close_sz) / 2,
        });

        let kind = self.kind.get();
        let body_top = header_h + self.px(14.0);
        let body_w = (rect.right - pad * 2).max(120);
        let drop_btn_w = self.px(30.0);

        let mut input_frame = RECT::default();
        let mut line_frame = RECT::default();
        let mut dropdown_btn_rect = RECT::default();
        let mut file_list_rect = RECT::default();
        let mut select_all_rect = RECT::default();
        let mut select_none_rect = RECT::default();

        match kind {
            ActionDialogKind::Assign => {
                let field_top = body_top + self.px(18.0);
                let field_h = self.px(34.0);
                input_frame = RECT {
                    left: pad,
                    top: field_top,
                    right: pad + body_w,
                    bottom: field_top + field_h,
                };
                dropdown_btn_rect = RECT {
                    left: input_frame.right - drop_btn_w,
                    top: input_frame.top + 1,
                    right: input_frame.right - 1,
                    bottom: input_frame.bottom - 1,
                };
                let section_top = input_frame.bottom + self.px(16.0);
                let link_h = self.px(20.0);
                let clear_w = self.px(42.0);
                let all_w = self.px(64.0);
                let link_gap = self.px(6.0);
                select_none_rect = RECT {
                    left: pad + body_w - clear_w,
                    top: section_top,
                    right: pad + body_w,
                    bottom: section_top + link_h,
                };
                select_all_rect = RECT {
                    left: select_none_rect.left - link_gap - all_w,
                    top: section_top,
                    right: select_none_rect.left - link_gap,
                    bottom: section_top + link_h,
                };
                let list_top = section_top + link_h + self.px(6.0);
                let list_bottom = (rect.bottom - footer_h - self.px(14.0)).max(list_top + 36);
                file_list_rect = RECT {
                    left: pad,
                    top: list_top,
                    right: pad + body_w,
                    bottom: list_bottom,
                };
            }
            ActionDialogKind::AssignLine => {
                let field_top = body_top + self.px(56.0);
                let field_h = self.px(34.0);
                let gap = self.px(12.0);
                let line_w = self.px(136.0);
                let cl_w = (body_w - line_w - gap).max(140);
                input_frame = RECT {
                    left: pad,
                    top: field_top,
                    right: pad + cl_w,
                    bottom: field_top + field_h,
                };
                dropdown_btn_rect = RECT {
                    left: input_frame.right - drop_btn_w,
                    top: input_frame.top + 1,
                    right: input_frame.right - 1,
                    bottom: input_frame.bottom - 1,
                };
                line_frame = RECT {
                    left: input_frame.right + gap,
                    top: field_top,
                    right: pad + body_w,
                    bottom: field_top + field_h,
                };
            }
            ActionDialogKind::Revert => {}
            ActionDialogKind::RevertChangelist | ActionDialogKind::SubmitChangelist => {
                let list_top = body_top + self.px(54.0);
                let list_bottom = (rect.bottom - footer_h - self.px(14.0)).max(list_top + 48);
                file_list_rect = RECT {
                    left: pad,
                    top: list_top,
                    right: pad + body_w,
                    bottom: list_bottom,
                };
            }
        }
        self.input_frame.set(input_frame);
        self.line_frame.set(line_frame);
        self.dropdown_btn_rect.set(dropdown_btn_rect);
        self.file_list_rect.set(file_list_rect);
        self.select_all_rect.set(select_all_rect);
        self.select_none_rect.set(select_none_rect);

        let inset_x = self.px(10.0);
        let inset_y = self.px(7.0);
        // SAFETY: Valid owned child controls of this popup.
        unsafe {
            match kind {
                ActionDialogKind::Assign => {
                    let _ = MoveWindow(
                        self.input,
                        input_frame.left + inset_x,
                        input_frame.top + inset_y,
                        (dropdown_btn_rect.left - input_frame.left - inset_x - self.px(4.0))
                            .max(20),
                        (input_frame.bottom - input_frame.top - inset_y * 2).max(16),
                        true,
                    );
                    let _ = ShowWindow(self.input, SW_SHOW);
                    let _ = ShowWindow(self.line, SW_HIDE);
                }
                ActionDialogKind::AssignLine => {
                    let _ = MoveWindow(
                        self.input,
                        input_frame.left + inset_x,
                        input_frame.top + inset_y,
                        (dropdown_btn_rect.left - input_frame.left - inset_x - self.px(4.0))
                            .max(20),
                        (input_frame.bottom - input_frame.top - inset_y * 2).max(16),
                        true,
                    );
                    let _ = MoveWindow(
                        self.line,
                        line_frame.left + inset_x,
                        line_frame.top + inset_y,
                        (line_frame.right - line_frame.left - inset_x * 2).max(20),
                        (line_frame.bottom - line_frame.top - inset_y * 2).max(16),
                        true,
                    );
                    let _ = ShowWindow(self.input, SW_SHOW);
                    let _ = ShowWindow(self.line, SW_SHOW);
                }
                ActionDialogKind::Revert
                | ActionDialogKind::RevertChangelist
                | ActionDialogKind::SubmitChangelist => {
                    // Keep input off-layout while hidden so live probes can still read
                    // read-only changelist membership text from ACTION_INPUT_CONTROL.
                    let _ = ShowWindow(self.input, SW_HIDE);
                    let _ = ShowWindow(self.line, SW_HIDE);
                }
            }

            let btn_h = self.px(32.0);
            let btn_y = rect.bottom - footer_h + (footer_h - btn_h) / 2;
            let primary_w = match kind {
                ActionDialogKind::Assign
                | ActionDialogKind::RevertChangelist
                | ActionDialogKind::SubmitChangelist => self.px(138.0),
                _ => self.px(116.0),
            };
            let cancel_w = self.px(84.0);
            let gap = self.px(8.0);
            let primary_x = rect.right - pad - primary_w;
            let cancel_x = primary_x - gap - cancel_w;
            let _ = MoveWindow(self.apply, primary_x, btn_y, primary_w, btn_h, true);
            let _ = MoveWindow(self.cancel, cancel_x, btn_y, cancel_w, btn_h, true);
            let _ = ShowWindow(self.apply, SW_SHOW);
            let _ = ShowWindow(self.cancel, SW_SHOW);
        }
    }

    fn paint_into(&self, hdc: HDC, rect: &RECT) {
        let palette = dialog_palette(self.dark.get());
        let scale = self.scale();
        let pad = self.px(20.0);
        let header_h = self.px(50.0);
        let footer_h = self.px(56.0);
        let kind = self.kind.get();

        // SAFETY: All GDI objects belong to this popup and are cleaned up on this thread.
        unsafe {
            let bg = CreateSolidBrush(palette.surface);
            FillRect(hdc, rect, bg);
            let _ = DeleteObject(bg.into());

            let header_rect = RECT {
                left: 0,
                top: 0,
                right: rect.right,
                bottom: header_h,
            };
            let hdr_brush = CreateSolidBrush(palette.header);
            FillRect(hdc, &header_rect, hdr_brush);
            let _ = DeleteObject(hdr_brush.into());

            let div_brush = CreateSolidBrush(palette.divider);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: header_h - 1,
                    right: rect.right,
                    bottom: header_h,
                },
                div_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: rect.bottom - footer_h,
                    right: rect.right,
                    bottom: rect.bottom - footer_h + 1,
                },
                div_brush,
            );
            let _ = DeleteObject(div_brush.into());

            // Header title + badge pill.
            let title_text =
                if kind == ActionDialogKind::Assign && self.assignable_files.borrow().len() > 1 {
                    "Assign files to changelist"
                } else {
                    kind.title()
                };
            SetBkMode(hdc, TRANSPARENT);
            let prev_font = SelectObject(hdc, self.title_font.get().into());
            SetTextColor(hdc, palette.text);
            let mut title_calc = RECT {
                left: pad,
                top: 0,
                right: rect.right - self.px(140.0),
                bottom: header_h,
            };
            let _ = draw_text_str(
                hdc,
                title_text,
                &mut title_calc,
                windows::Win32::Graphics::Gdi::DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            let mut title_rect = RECT {
                left: pad,
                top: 0,
                right: (title_calc.right + self.px(4.0)).min(rect.right - self.px(140.0)),
                bottom: header_h,
            };
            let _ = draw_text_str(
                hdc,
                title_text,
                &mut title_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(hdc, prev_font);

            let badge_x = title_rect.right + self.px(10.0);
            let cl_badge = format!("[{}]", self.changelist.borrow());
            let (badge_bg, badge_fg) = if kind.is_destructive() {
                (palette.danger_tint, palette.danger)
            } else {
                (palette.badge_bg, palette.badge_text)
            };
            let badge_w = draw_pill(
                hdc,
                self.label_font.get(),
                badge_x,
                header_h / 2,
                &cl_badge,
                (badge_bg, badge_fg),
                scale,
            );
            if kind.is_changelist() {
                let count = self.changelist_files.borrow().len();
                let count_text = if count == 1 {
                    "1 file".to_owned()
                } else {
                    format!("{count} files")
                };
                let _ = draw_pill(
                    hdc,
                    self.label_font.get(),
                    badge_x + badge_w + self.px(6.0),
                    header_h / 2,
                    &count_text,
                    (palette.raised, palette.muted),
                    scale,
                );
            }

            // Close X button.
            let close_rect = self.close_rect.get();
            if self.close_hot.get() {
                draw_rounded_box(hdc, &close_rect, self.px(6.0), palette.hover, palette.hover);
            }
            let prev_font = SelectObject(hdc, self.title_font.get().into());
            SetTextColor(
                hdc,
                if self.close_hot.get() {
                    palette.text
                } else {
                    palette.muted
                },
            );
            let mut xr = close_rect;
            let _ = draw_text_str(
                hdc,
                "\u{00D7}",
                &mut xr,
                windows::Win32::Graphics::Gdi::DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(hdc, prev_font);

            // Body content.
            let body_top = header_h + self.px(14.0);
            let focused = GetFocus();

            match kind {
                ActionDialogKind::Assign => {
                    // Target changelist editable dropdown frame.
                    let input_frame = self.input_frame.get();
                    let prev_font = SelectObject(hdc, self.label_font.get().into());
                    SetTextColor(hdc, palette.muted);
                    let mut lr = RECT {
                        left: input_frame.left,
                        top: input_frame.top - self.px(18.0),
                        right: input_frame.right,
                        bottom: input_frame.top - self.px(2.0),
                    };
                    let _ = draw_text_str(
                        hdc,
                        "TARGET CHANGELIST (SELECT OR TYPE NEW)",
                        &mut lr,
                        DT_LEFT | DT_SINGLELINE,
                    );
                    SelectObject(hdc, prev_font);

                    let cl_border = if focused == self.input || self.dropdown_open.get() {
                        palette.accent
                    } else {
                        palette.border
                    };
                    draw_rounded_box(hdc, &input_frame, self.px(6.0), palette.raised, cl_border);
                    self.paint_dropdown_button(hdc, &palette);

                    // Multi-file section header.
                    let files = self.assignable_files.borrow();
                    let checked = files.iter().filter(|row| row.checked).count();
                    let all_rect = self.select_all_rect.get();
                    let none_rect = self.select_none_rect.get();
                    let prev_font = SelectObject(hdc, self.label_font.get().into());
                    SetTextColor(hdc, palette.muted);
                    let section_label =
                        format!("FILES TO ASSIGN  ({checked} of {} selected)", files.len());
                    let mut slr = RECT {
                        left: pad,
                        top: all_rect.top,
                        right: all_rect.left - self.px(8.0),
                        bottom: all_rect.bottom,
                    };
                    let _ = draw_text_str(
                        hdc,
                        &section_label,
                        &mut slr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );

                    // Select all / Clear buttons.
                    for (btn_rect, text, hot) in [
                        (all_rect, "Select all", self.select_all_hot.get()),
                        (none_rect, "Clear", self.select_none_hot.get()),
                    ] {
                        if hot {
                            draw_rounded_box(
                                hdc,
                                &btn_rect,
                                self.px(4.0),
                                palette.hover,
                                palette.hover,
                            );
                        }
                        SetTextColor(
                            hdc,
                            if hot {
                                palette.accent
                            } else {
                                palette.badge_text
                            },
                        );
                        let mut br = btn_rect;
                        let _ = draw_text_str(
                            hdc,
                            text,
                            &mut br,
                            windows::Win32::Graphics::Gdi::DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                    SelectObject(hdc, prev_font);

                    // Checkable file list.
                    let list_rect = self.file_list_rect.get();
                    draw_rounded_box(
                        hdc,
                        &list_rect,
                        self.px(6.0),
                        palette.raised,
                        palette.border,
                    );
                    let row_h = self.px(28.0).max(22);
                    let visible_rows =
                        ((list_rect.bottom - list_rect.top - self.px(8.0)) / row_h).max(1) as usize;
                    let max_scroll = files.len().saturating_sub(visible_rows) as i32;
                    let scroll = self.file_scroll.get().clamp(0, max_scroll);
                    self.file_scroll.set(scroll);
                    let has_scrollbar = files.len() > visible_rows;
                    let content_right = if has_scrollbar {
                        list_rect.right - self.px(12.0)
                    } else {
                        list_rect.right - self.px(6.0)
                    };
                    let hovered_row = self.hovered_file_row.get();
                    let box_sz = self.px(15.0).max(12);

                    for (slot, row) in files
                        .iter()
                        .skip(scroll as usize)
                        .take(visible_rows)
                        .enumerate()
                    {
                        let ry = list_rect.top + self.px(4.0) + (slot as i32) * row_h;
                        let row_rect = RECT {
                            left: list_rect.left + 2,
                            top: ry,
                            right: content_right,
                            bottom: ry + row_h,
                        };
                        let bg_color = if hovered_row == Some(slot) {
                            Some(palette.hover)
                        } else if row.checked {
                            Some(palette.selected)
                        } else if slot % 2 == 1 {
                            Some(palette.row_alt)
                        } else {
                            None
                        };
                        if let Some(fill) = bg_color {
                            let rb = CreateSolidBrush(fill);
                            FillRect(hdc, &row_rect, rb);
                            let _ = DeleteObject(rb.into());
                        }

                        // Checkbox.
                        let cb = RECT {
                            left: list_rect.left + self.px(10.0),
                            top: ry + (row_h - box_sz) / 2,
                            right: list_rect.left + self.px(10.0) + box_sz,
                            bottom: ry + (row_h + box_sz) / 2,
                        };
                        if row.checked {
                            draw_rounded_box(
                                hdc,
                                &cb,
                                self.px(4.0),
                                palette.accent,
                                palette.accent,
                            );
                            draw_checkmark(hdc, &cb, palette.accent_text, scale);
                        } else {
                            draw_rounded_box(
                                hdc,
                                &cb,
                                self.px(4.0),
                                palette.surface,
                                palette.border,
                            );
                        }

                        // Right-aligned changelist tag.
                        let mut path_right = content_right - self.px(8.0);
                        if !row.changelist.is_empty() {
                            let tag = format!("[{}]", row.changelist);
                            let prev = SelectObject(hdc, self.label_font.get().into());
                            let mut calc = RECT {
                                left: 0,
                                top: 0,
                                right: self.px(140.0),
                                bottom: self.px(18.0),
                            };
                            let _ = draw_text_str(
                                hdc,
                                &tag,
                                &mut calc,
                                windows::Win32::Graphics::Gdi::DT_CALCRECT
                                    | DT_SINGLELINE
                                    | DT_NOPREFIX,
                            );
                            SelectObject(hdc, prev);
                            let pill_w = (calc.right - calc.left) + self.px(14.0);
                            let pill_x = content_right - self.px(6.0) - pill_w;
                            if pill_x > cb.right + self.px(80.0) {
                                let pill_colors = if row.checked {
                                    (palette.badge_bg, palette.badge_text)
                                } else {
                                    (palette.surface, palette.muted)
                                };
                                let _ = draw_pill(
                                    hdc,
                                    self.label_font.get(),
                                    pill_x,
                                    ry + row_h / 2,
                                    &tag,
                                    pill_colors,
                                    scale,
                                );
                                path_right = pill_x - self.px(8.0);
                            }
                        }

                        // File path.
                        let prev = SelectObject(hdc, self.mono_font.get().into());
                        SetTextColor(hdc, palette.text);
                        let mut pr = RECT {
                            left: cb.right + self.px(9.0),
                            top: ry,
                            right: path_right,
                            bottom: ry + row_h,
                        };
                        let _ = draw_text_str(
                            hdc,
                            &row.path,
                            &mut pr,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                        SelectObject(hdc, prev);
                    }

                    // Thin scrollbar thumb when list overflows.
                    if has_scrollbar {
                        let track_h = (list_rect.bottom - list_rect.top - self.px(8.0)).max(20);
                        let thumb_h = ((visible_rows as f32 / files.len() as f32) * track_h as f32)
                            .round()
                            .max(self.px(20.0) as f32) as i32;
                        let thumb_y = list_rect.top
                            + self.px(4.0)
                            + ((scroll as f32 / max_scroll.max(1) as f32)
                                * (track_h - thumb_h) as f32)
                                .round() as i32;
                        let thumb = RECT {
                            left: list_rect.right - self.px(7.0),
                            top: thumb_y,
                            right: list_rect.right - self.px(3.0),
                            bottom: thumb_y + thumb_h,
                        };
                        draw_rounded_box(hdc, &thumb, self.px(4.0), palette.border, palette.border);
                    }
                }
                ActionDialogKind::AssignLine => {
                    // File path subtitle pill.
                    let file_bar = RECT {
                        left: pad,
                        top: body_top,
                        right: rect.right - pad,
                        bottom: body_top + self.px(28.0),
                    };
                    draw_rounded_box(
                        hdc,
                        &file_bar,
                        self.px(6.0),
                        palette.raised,
                        palette.divider,
                    );
                    let prev_font = SelectObject(hdc, self.mono_font.get().into());
                    SetTextColor(hdc, palette.text);
                    let mut fr = RECT {
                        left: file_bar.left + self.px(10.0),
                        top: file_bar.top,
                        right: file_bar.right - self.px(10.0),
                        bottom: file_bar.bottom,
                    };
                    let _ = draw_text_str(
                        hdc,
                        &self.file.borrow(),
                        &mut fr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    SelectObject(hdc, prev_font);

                    // Field labels + rounded input frames.
                    let input_frame = self.input_frame.get();
                    let prev_font = SelectObject(hdc, self.label_font.get().into());
                    SetTextColor(hdc, palette.muted);
                    let mut lr = RECT {
                        left: input_frame.left,
                        top: input_frame.top - self.px(18.0),
                        right: input_frame.right,
                        bottom: input_frame.top - self.px(2.0),
                    };
                    let _ =
                        draw_text_str(hdc, "TARGET CHANGELIST", &mut lr, DT_LEFT | DT_SINGLELINE);
                    let cl_border = if focused == self.input || self.dropdown_open.get() {
                        palette.accent
                    } else {
                        palette.border
                    };
                    draw_rounded_box(hdc, &input_frame, self.px(6.0), palette.raised, cl_border);
                    self.paint_dropdown_button(hdc, &palette);

                    let line_frame = self.line_frame.get();
                    let mut llr = RECT {
                        left: line_frame.left,
                        top: line_frame.top - self.px(18.0),
                        right: line_frame.right,
                        bottom: line_frame.top - self.px(2.0),
                    };
                    let _ = draw_text_str(hdc, "WORKTREE LINE", &mut llr, DT_LEFT | DT_SINGLELINE);
                    let ln_border = if focused == self.line {
                        palette.accent
                    } else {
                        palette.border
                    };
                    draw_rounded_box(hdc, &line_frame, self.px(6.0), palette.raised, ln_border);
                    SelectObject(hdc, prev_font);
                }
                ActionDialogKind::Revert => {
                    let card = RECT {
                        left: pad,
                        top: body_top,
                        right: rect.right - pad,
                        bottom: rect.bottom - footer_h - self.px(16.0),
                    };
                    draw_rounded_box(
                        hdc,
                        &card,
                        self.px(8.0),
                        palette.danger_tint,
                        palette.danger_border,
                    );
                    let prev_font = SelectObject(hdc, self.body_font.get().into());
                    SetTextColor(hdc, palette.text);
                    let msg = format!(
                        "Discard all working changes in this file and restore it to its base revision?\n\n{}",
                        self.file.borrow()
                    );
                    let mut mr = RECT {
                        left: card.left + self.px(14.0),
                        top: card.top + self.px(12.0),
                        right: card.right - self.px(14.0),
                        bottom: card.bottom - self.px(12.0),
                    };
                    let _ = draw_text_str(hdc, &msg, &mut mr, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);
                    SelectObject(hdc, prev_font);
                }
                ActionDialogKind::RevertChangelist | ActionDialogKind::SubmitChangelist => {
                    let is_revert = kind == ActionDialogKind::RevertChangelist;
                    let banner = RECT {
                        left: pad,
                        top: body_top,
                        right: rect.right - pad,
                        bottom: body_top + self.px(42.0),
                    };
                    draw_rounded_box(
                        hdc,
                        &banner,
                        self.px(6.0),
                        if is_revert {
                            palette.danger_tint
                        } else {
                            palette.badge_bg
                        },
                        if is_revert {
                            palette.danger_border
                        } else {
                            palette.border
                        },
                    );
                    let prev_font = SelectObject(hdc, self.body_font.get().into());
                    SetTextColor(hdc, palette.text);
                    let summary = if is_revert {
                        format!(
                            "Discard working changes in all {} file(s) listed below.",
                            self.changelist_files.borrow().len()
                        )
                    } else {
                        format!(
                            "Create a local commit containing all {} file(s) listed below.",
                            self.changelist_files.borrow().len()
                        )
                    };
                    let mut sr = RECT {
                        left: banner.left + self.px(12.0),
                        top: banner.top,
                        right: banner.right - self.px(12.0),
                        bottom: banner.bottom,
                    };
                    let _ = draw_text_str(
                        hdc,
                        &summary,
                        &mut sr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    SelectObject(hdc, prev_font);

                    let list_rect = self.file_list_rect.get();
                    draw_rounded_box(
                        hdc,
                        &list_rect,
                        self.px(6.0),
                        palette.raised,
                        palette.border,
                    );
                    let files = self.changelist_files.borrow();
                    let row_h = self.px(24.0).max(18);
                    let visible_rows =
                        ((list_rect.bottom - list_rect.top - self.px(8.0)) / row_h).max(1) as usize;
                    let max_scroll = files.len().saturating_sub(visible_rows) as i32;
                    let scroll = self.file_scroll.get().clamp(0, max_scroll);
                    self.file_scroll.set(scroll);
                    let prev_font = SelectObject(hdc, self.mono_font.get().into());
                    for (slot, file) in files
                        .iter()
                        .skip(scroll as usize)
                        .take(visible_rows)
                        .enumerate()
                    {
                        let ry = list_rect.top + self.px(4.0) + (slot as i32) * row_h;
                        if slot % 2 == 1 {
                            let rb = CreateSolidBrush(palette.row_alt);
                            FillRect(
                                hdc,
                                &RECT {
                                    left: list_rect.left + 2,
                                    top: ry,
                                    right: list_rect.right - 2,
                                    bottom: ry + row_h,
                                },
                                rb,
                            );
                            let _ = DeleteObject(rb.into());
                        }
                        let dot = RECT {
                            left: list_rect.left + self.px(10.0),
                            top: ry + (row_h - self.px(6.0)) / 2,
                            right: list_rect.left + self.px(16.0),
                            bottom: ry + (row_h + self.px(6.0)) / 2,
                        };
                        let dot_color = if is_revert {
                            palette.danger
                        } else {
                            palette.accent
                        };
                        draw_rounded_box(hdc, &dot, self.px(6.0), dot_color, dot_color);
                        SetTextColor(hdc, palette.text);
                        let mut fr = RECT {
                            left: dot.right + self.px(8.0),
                            top: ry,
                            right: list_rect.right - self.px(10.0),
                            bottom: ry + row_h,
                        };
                        let _ = draw_text_str(
                            hdc,
                            file,
                            &mut fr,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                    }
                    SelectObject(hdc, prev_font);
                }
            }

            // Footer keyboard hint.
            let prev_font = SelectObject(hdc, self.label_font.get().into());
            SetTextColor(hdc, palette.muted);
            let hint = if self.in_flight.get() {
                "Applying action..."
            } else if kind == ActionDialogKind::Assign && self.checked_file_count() == 0 {
                "Select at least one file"
            } else if matches!(
                kind,
                ActionDialogKind::Assign | ActionDialogKind::AssignLine
            ) {
                "Down for list  |  Enter to confirm  |  Esc to cancel"
            } else {
                "Enter to confirm  |  Esc to cancel"
            };
            let mut hr = RECT {
                left: pad,
                top: rect.bottom - footer_h,
                right: rect.right - self.px(250.0),
                bottom: rect.bottom,
            };
            let _ = draw_text_str(
                hdc,
                hint,
                &mut hr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(hdc, prev_font);

            // Outer hairline border.
            let border_brush = CreateSolidBrush(palette.border);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: rect.right,
                    bottom: 1,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: rect.bottom - 1,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: 1,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: rect.right - 1,
                    top: 0,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            let _ = DeleteObject(border_brush.into());
        }
    }

    unsafe fn paint_dropdown_button(&self, hdc: HDC, palette: &DialogPalette) {
        let btn = self.dropdown_btn_rect.get();
        if btn.right <= btn.left {
            return;
        }
        // SAFETY: Valid paint HDC and GDI brushes cleaned up locally.
        unsafe {
            if self.dropdown_btn_hot.get() || self.dropdown_open.get() {
                let fill = if self.dropdown_open.get() {
                    palette.selected
                } else {
                    palette.hover
                };
                draw_rounded_box(hdc, &btn, self.px(4.0), fill, fill);
            }
            let div = CreateSolidBrush(palette.divider);
            FillRect(
                hdc,
                &RECT {
                    left: btn.left,
                    top: btn.top + self.px(5.0),
                    right: btn.left + 1,
                    bottom: btn.bottom - self.px(5.0),
                },
                div,
            );
            let _ = DeleteObject(div.into());
            let color = if self.dropdown_open.get() || self.dropdown_btn_hot.get() {
                palette.text
            } else {
                palette.muted
            };
            draw_chevron(hdc, &btn, self.dropdown_open.get(), color, self.scale());
        }
    }

    fn paint(&self, hdc: HDC) {
        let mut rect = RECT::default();
        // SAFETY: Double-buffered GDI paint on owned popup window with RAII cleanup.
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
            let w = (rect.right - rect.left).max(1);
            let h = (rect.bottom - rect.top).max(1);
            if let Some(buffer) = DoubleBuffer::new(hdc, w, h) {
                self.paint_into(buffer.dc(), &rect);
                buffer.blit();
            } else {
                self.paint_into(hdc, &rect);
            }
        }
    }

    fn paint_dropdown(&self, hdc: HDC, dd: HWND) {
        let mut rect = RECT::default();
        // SAFETY: Double-buffered GDI paint on owned dropdown popup window with RAII cleanup.
        unsafe {
            let _ = GetClientRect(dd, &mut rect);
            let w = (rect.right - rect.left).max(1);
            let h = (rect.bottom - rect.top).max(1);
            if let Some(buffer) = DoubleBuffer::new(hdc, w, h) {
                self.paint_dropdown_into(buffer.dc(), &rect);
                buffer.blit();
            } else {
                self.paint_dropdown_into(hdc, &rect);
            }
        }
    }

    fn paint_dropdown_into(&self, hdc: HDC, rect: &RECT) {
        let palette = dialog_palette(self.dark.get());
        let scale = self.scale();
        let entries = self.dropdown_entries();
        let row_h = self.px(28.0).max(22);
        let pad_y = self.px(4.0);
        let visible_rows = ((rect.bottom - rect.top - pad_y * 2) / row_h).max(1) as usize;
        let max_scroll = entries.len().saturating_sub(visible_rows) as i32;
        let scroll = self.dropdown_scroll.get().clamp(0, max_scroll);
        self.dropdown_scroll.set(scroll);
        let has_scrollbar = entries.len() > visible_rows;
        let content_right = if has_scrollbar {
            rect.right - self.px(10.0)
        } else {
            rect.right - self.px(4.0)
        };
        let hot = self.dropdown_hot.get();

        // SAFETY: Valid memory HDC and popup fonts owned by this thread.
        unsafe {
            let bg = CreateSolidBrush(palette.header);
            FillRect(hdc, rect, bg);
            let _ = DeleteObject(bg.into());
            SetBkMode(hdc, TRANSPARENT);

            for (slot, entry) in entries
                .iter()
                .skip(scroll as usize)
                .take(visible_rows)
                .enumerate()
            {
                let idx = scroll as usize + slot;
                let ry = pad_y + (slot as i32) * row_h;
                let row_rect = RECT {
                    left: self.px(4.0),
                    top: ry,
                    right: content_right,
                    bottom: ry + row_h,
                };
                if hot == Some(idx) {
                    draw_rounded_box(
                        hdc,
                        &row_rect,
                        self.px(5.0),
                        palette.selected,
                        palette.selected,
                    );
                }
                let mut text_right = row_rect.right - self.px(8.0);
                if entry.is_current_cl {
                    let prev = SelectObject(hdc, self.label_font.get().into());
                    let tag = "current";
                    let mut calc = RECT {
                        left: 0,
                        top: 0,
                        right: self.px(80.0),
                        bottom: self.px(18.0),
                    };
                    let _ = draw_text_str(
                        hdc,
                        tag,
                        &mut calc,
                        windows::Win32::Graphics::Gdi::DT_CALCRECT | DT_SINGLELINE,
                    );
                    SelectObject(hdc, prev);
                    let pill_w = (calc.right - calc.left) + self.px(14.0);
                    let pill_x = row_rect.right - self.px(6.0) - pill_w;
                    let _ = draw_pill(
                        hdc,
                        self.label_font.get(),
                        pill_x,
                        ry + row_h / 2,
                        tag,
                        (palette.raised, palette.muted),
                        scale,
                    );
                    text_right = pill_x - self.px(6.0);
                } else if entry.is_exact_input && !entry.is_create {
                    let check_box = RECT {
                        left: row_rect.right - self.px(22.0),
                        top: ry + (row_h - self.px(14.0)) / 2,
                        right: row_rect.right - self.px(8.0),
                        bottom: ry + (row_h + self.px(14.0)) / 2,
                    };
                    draw_checkmark(hdc, &check_box, palette.accent, scale);
                    text_right = check_box.left - self.px(6.0);
                }

                let prev = SelectObject(hdc, self.body_font.get().into());
                let label = if entry.is_create {
                    format!("+ Create changelist \"{}\"", entry.name)
                } else {
                    entry.name.clone()
                };
                SetTextColor(
                    hdc,
                    if entry.is_create {
                        palette.badge_text
                    } else {
                        palette.text
                    },
                );
                let mut tr = RECT {
                    left: row_rect.left + self.px(8.0),
                    top: ry,
                    right: text_right,
                    bottom: ry + row_h,
                };
                let _ = draw_text_str(
                    hdc,
                    &label,
                    &mut tr,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(hdc, prev);
            }

            if has_scrollbar {
                let track_h = (rect.bottom - rect.top - pad_y * 2).max(20);
                let thumb_h = ((visible_rows as f32 / entries.len() as f32) * track_h as f32)
                    .round()
                    .max(self.px(18.0) as f32) as i32;
                let thumb_y = pad_y
                    + ((scroll as f32 / max_scroll.max(1) as f32) * (track_h - thumb_h) as f32)
                        .round() as i32;
                let thumb = RECT {
                    left: rect.right - self.px(6.0),
                    top: thumb_y,
                    right: rect.right - self.px(2.0),
                    bottom: thumb_y + thumb_h,
                };
                draw_rounded_box(hdc, &thumb, self.px(4.0), palette.border, palette.border);
            }

            // Outer border.
            let border_brush = CreateSolidBrush(palette.accent);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: rect.right,
                    bottom: 1,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: rect.bottom - 1,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: 1,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: rect.right - 1,
                    top: 0,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            let _ = DeleteObject(border_brush.into());
        }
    }

    fn draw_button(&self, dis: &DRAWITEMSTRUCT) {
        let palette = dialog_palette(self.dark.get());
        let is_primary = dis.CtlID == APPLY_ACTION_COMMAND as u32;
        let disabled = !unsafe { IsWindowEnabled(dis.hwndItem).as_bool() };
        let pressed = (dis.itemState.0 & 1) != 0; // ODS_SELECTED
        let focused = (dis.itemState.0 & 16) != 0; // ODS_FOCUS
        let dynamic_label;
        let label = if is_primary {
            if self.kind.get() == ActionDialogKind::Assign {
                let checked = self.checked_file_count();
                dynamic_label = match checked {
                    0 => "Assign".to_owned(),
                    1 => "Assign 1 file".to_owned(),
                    n => format!("Assign {n} files"),
                };
                dynamic_label.as_str()
            } else {
                self.kind.get().primary_label()
            }
        } else {
            "Cancel"
        };
        let (bg, border, fg) = if disabled {
            (palette.disabled_bg, palette.divider, palette.disabled_text)
        } else if is_primary {
            let destructive = self.kind.get().is_destructive();
            let fill = if destructive {
                if pressed {
                    palette.danger_hover
                } else {
                    palette.danger
                }
            } else if pressed {
                palette.accent_hover
            } else {
                palette.accent
            };
            (
                fill,
                if focused { palette.text } else { fill },
                palette.accent_text,
            )
        } else {
            let fill = if pressed {
                palette.button_hover
            } else {
                palette.button_bg
            };
            (
                fill,
                if focused {
                    palette.accent
                } else {
                    palette.border
                },
                palette.text,
            )
        };
        // SAFETY: Valid DRAWITEMSTRUCT HDC and RECT provided by WM_DRAWITEM.
        unsafe {
            let bg_brush = CreateSolidBrush(palette.surface);
            FillRect(dis.hDC, &dis.rcItem, bg_brush);
            let _ = DeleteObject(bg_brush.into());
            draw_rounded_box(dis.hDC, &dis.rcItem, self.px(6.0), bg, border);
            SetBkMode(dis.hDC, TRANSPARENT);
            let prev_font = SelectObject(dis.hDC, self.body_font.get().into());
            SetTextColor(dis.hDC, fg);
            let mut tr = dis.rcItem;
            let _ = draw_text_str(
                dis.hDC,
                label,
                &mut tr,
                windows::Win32::Graphics::Gdi::DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dis.hDC, prev_font);
        }
    }

    fn forward_command(&self, command: usize) {
        if command == APPLY_ACTION_COMMAND
            && !self.apply.is_invalid()
            && !unsafe { IsWindowEnabled(self.apply).as_bool() }
        {
            return;
        }
        self.close_dropdown();
        // SAFETY: Valid owner frame HWND on this UI thread.
        unsafe {
            SendMessageW(self.owner, WM_COMMAND, Some(WPARAM(command)), None);
        }
    }
}

unsafe extern "system" fn cl_dropdown_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe {
            &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW)
        };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ActionPopupState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &*ptr };

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                state.paint_dropdown(hdc, hwnd);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if !state.dropdown_tracking_mouse.get() {
                state.dropdown_tracking_mouse.set(true);
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            let pad_y = state.px(4.0);
            let row_h = state.px(28.0).max(22);
            let entries_len = state.dropdown_entries().len();
            let new_hot = if y >= pad_y {
                let idx = state.dropdown_scroll.get() as usize + ((y - pad_y) / row_h) as usize;
                (idx < entries_len).then_some(idx)
            } else {
                None
            };
            if state.dropdown_hot.replace(new_hot) != new_hot {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.dropdown_tracking_mouse.set(false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let pad_y = state.px(4.0);
            let row_h = state.px(28.0).max(22);
            if y >= pad_y {
                let idx = state.dropdown_scroll.get() as usize + ((y - pad_y) / row_h) as usize;
                if idx < state.dropdown_entries().len() {
                    state.pick_dropdown_entry(idx);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16 as i16) as i32;
            let step = if delta > 0 { -1 } else { 1 };
            let max_scroll = state.dropdown_entries().len().saturating_sub(6) as i32;
            state
                .dropdown_scroll
                .set((state.dropdown_scroll.get() + step).clamp(0, max_scroll));
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn action_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let parent =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }.unwrap_or_default();
    let ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const ActionPopupState;
    if !ptr.is_null() {
        let state = unsafe { &*ptr };
        let is_cl_input = hwnd == state.input;
        let prev = if is_cl_input {
            state.prev_input_proc.get()
        } else {
            state.prev_line_proc.get()
        };
        match msg {
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_DOWN.0 && is_cl_input {
                    if !state.dropdown_open.get() {
                        state.open_dropdown(false);
                    } else {
                        state.move_dropdown_selection(1);
                    }
                    return LRESULT(0);
                }
                if vk == VK_UP.0 && is_cl_input && state.dropdown_open.get() {
                    state.move_dropdown_selection(-1);
                    return LRESULT(0);
                }
                if vk == VK_ESCAPE.0 {
                    if state.dropdown_open.get() {
                        state.close_dropdown();
                    } else {
                        state.forward_command(CANCEL_ACTION_COMMAND);
                    }
                    return LRESULT(0);
                }
                if vk == VK_RETURN.0 {
                    if is_cl_input && state.dropdown_open.get() {
                        if let Some(hot) = state.dropdown_hot.get() {
                            state.pick_dropdown_entry(hot);
                        } else {
                            state.close_dropdown();
                        }
                        return LRESULT(0);
                    }
                    state.forward_command(APPLY_ACTION_COMMAND);
                    return LRESULT(0);
                }
                if vk == VK_TAB.0 && state.kind.get() == ActionDialogKind::AssignLine {
                    state.close_dropdown();
                    let target = if is_cl_input { state.line } else { state.input };
                    unsafe {
                        let _ = SetFocus(Some(target));
                        SendMessageW(target, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                        let _ = InvalidateRect(Some(state.hwnd), None, false);
                    }
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                let ch = wparam.0 as u32;
                if ch == 13 || ch == 27 || ch == 9 {
                    return LRESULT(0);
                }
            }
            windows::Win32::UI::WindowsAndMessaging::WM_SETFOCUS => unsafe {
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            },
            windows::Win32::UI::WindowsAndMessaging::WM_KILLFOCUS => {
                if is_cl_input {
                    state.close_dropdown();
                }
                unsafe {
                    let _ = InvalidateRect(Some(state.hwnd), None, false);
                }
            }
            _ => {}
        }
        if prev != 0 {
            let proc: WNDPROC = unsafe { std::mem::transmute(prev) };
            return unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) };
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn action_button_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let parent =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }.unwrap_or_default();
    let ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const ActionPopupState;
    if !ptr.is_null() {
        let state = unsafe { &*ptr };
        let prev = if hwnd == state.apply {
            state.prev_apply_proc.get()
        } else {
            state.prev_cancel_proc.get()
        };
        if msg == WM_KEYDOWN && (wparam.0 as u16) == VK_ESCAPE.0 {
            if state.dropdown_open.get() {
                state.close_dropdown();
            } else {
                state.forward_command(CANCEL_ACTION_COMMAND);
            }
            return LRESULT(0);
        }
        if prev != 0 {
            let proc: WNDPROC = unsafe { std::mem::transmute(prev) };
            return unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) };
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn action_dialog_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe {
            &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW)
        };
        let slot = cs.lpCreateParams as *mut Option<Box<ActionPopupState>>;
        if !slot.is_null() {
            unsafe {
                if let Some(mut state) = (*slot).take() {
                    state.hwnd = hwnd;
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
                }
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut ActionPopupState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &*ptr };

    match msg {
        WM_CREATE => {
            unsafe {
                let instance = GetModuleHandleW(None).unwrap_or_default();
                let hinst: HINSTANCE = instance.into();
                let dd_wc = WNDCLASSW {
                    style: CS_DROPSHADOW,
                    lpfnWndProc: Some(cl_dropdown_wnd_proc),
                    hInstance: hinst,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: CL_DROPDOWN_CLASS,
                    ..Default::default()
                };
                let _ = RegisterClassW(&dd_wc);
                let dd_hwnd = CreateWindowExW(
                    Default::default(),
                    CL_DROPDOWN_CLASS,
                    w!(""),
                    WS_POPUP,
                    0,
                    0,
                    240,
                    120,
                    Some(hwnd),
                    None,
                    Some(hinst),
                    Some(ptr as *const c_void),
                )
                .unwrap_or_default();
                state.dropdown_hwnd.set(dd_hwnd);

                let input = CreateWindowExW(
                    Default::default(),
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            ES_AUTOHSCROLL as u32,
                        ),
                    0,
                    0,
                    100,
                    24,
                    Some(hwnd),
                    Some(HMENU(ACTION_INPUT_CONTROL as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let line = CreateWindowExW(
                    Default::default(),
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            ES_AUTOHSCROLL as u32,
                        ),
                    0,
                    0,
                    100,
                    24,
                    Some(hwnd),
                    Some(HMENU(ACTION_LINE_CONTROL as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let apply = CreateWindowExW(
                    Default::default(),
                    w!("BUTTON"),
                    w!("Apply action"),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_OWNERDRAW as u32,
                        ),
                    0,
                    0,
                    100,
                    30,
                    Some(hwnd),
                    Some(HMENU(APPLY_ACTION_COMMAND as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let cancel = CreateWindowExW(
                    Default::default(),
                    w!("BUTTON"),
                    w!("Cancel action"),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_OWNERDRAW as u32,
                        ),
                    0,
                    0,
                    80,
                    30,
                    Some(hwnd),
                    Some(HMENU(CANCEL_ACTION_COMMAND as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                (*ptr).input = input;
                (*ptr).line = line;
                (*ptr).apply = apply;
                (*ptr).cancel = cancel;
                if !input.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        input,
                        GWLP_WNDPROC,
                        action_edit_subclass_proc as *const () as isize,
                    );
                    state.prev_input_proc.set(prev);
                }
                if !line.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        line,
                        GWLP_WNDPROC,
                        action_edit_subclass_proc as *const () as isize,
                    );
                    state.prev_line_proc.set(prev);
                }
                if !apply.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        apply,
                        GWLP_WNDPROC,
                        action_button_subclass_proc as *const () as isize,
                    );
                    state.prev_apply_proc.set(prev);
                }
                if !cancel.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        cancel,
                        GWLP_WNDPROC,
                        action_button_subclass_proc as *const () as isize,
                    );
                    state.prev_cancel_proc.set(prev);
                }
                state.recreate_resources();
                apply_dwm_popup_chrome(hwnd, state.dark.get());
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                state.paint(hdc);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            state.layout();
            LRESULT(0)
        }
        WM_MOVE => {
            state.close_dropdown();
            LRESULT(0)
        }
        WM_DRAWITEM => {
            let dis = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
            state.draw_button(dis);
            LRESULT(1)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut c_void);
            let palette = dialog_palette(state.dark.get());
            unsafe {
                SetTextColor(hdc, palette.text);
                SetBkColor(hdc, palette.raised);
            }
            LRESULT(state.edit_brush.get().0 as isize)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if code == 0 && (id == APPLY_ACTION_COMMAND || id == CANCEL_ACTION_COMMAND) {
                state.forward_command(id);
                return LRESULT(0);
            }
            if id == ACTION_INPUT_CONTROL && code == EN_CHANGE && !state.suppress_en_change.get() {
                state.refresh_dropdown_after_edit();
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                if state.dropdown_open.get() {
                    state.close_dropdown();
                } else {
                    state.forward_command(CANCEL_ACTION_COMMAND);
                }
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                state.forward_command(APPLY_ACTION_COMMAND);
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let pt_screen = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let mut wr = RECT::default();
            unsafe {
                let _ = GetWindowRect(hwnd, &mut wr);
            }
            let x = pt_screen.x - wr.left;
            let y = pt_screen.y - wr.top;
            if y < state.px(50.0) && !pt_in_rect(&state.close_rect.get(), x, y) {
                return LRESULT(HTCAPTION as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if !state.tracking_mouse.get() {
                state.tracking_mouse.set(true);
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            let new_close_hot = pt_in_rect(&state.close_rect.get(), x, y);
            let new_dd_hot = matches!(
                state.kind.get(),
                ActionDialogKind::Assign | ActionDialogKind::AssignLine
            ) && pt_in_rect(&state.dropdown_btn_rect.get(), x, y);
            let is_assign = state.kind.get() == ActionDialogKind::Assign;
            let new_all_hot = is_assign && pt_in_rect(&state.select_all_rect.get(), x, y);
            let new_none_hot = is_assign && pt_in_rect(&state.select_none_rect.get(), x, y);
            let new_file_hot = if is_assign {
                let list_rect = state.file_list_rect.get();
                if pt_in_rect(&list_rect, x, y) {
                    let row_h = state.px(28.0).max(22);
                    let rel_y = y - (list_rect.top + state.px(4.0));
                    if rel_y >= 0 {
                        let slot = (rel_y / row_h) as usize;
                        let visible_rows = ((list_rect.bottom - list_rect.top - state.px(8.0))
                            / row_h)
                            .max(1) as usize;
                        let idx = state.file_scroll.get() as usize + slot;
                        (slot < visible_rows && idx < state.assignable_files.borrow().len())
                            .then_some(slot)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if state.close_hot.replace(new_close_hot) != new_close_hot
                || state.dropdown_btn_hot.replace(new_dd_hot) != new_dd_hot
                || state.select_all_hot.replace(new_all_hot) != new_all_hot
                || state.select_none_hot.replace(new_none_hot) != new_none_hot
                || state.hovered_file_row.replace(new_file_hot) != new_file_hot
            {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse.set(false);
            let changed = state.close_hot.replace(false)
                || state.dropdown_btn_hot.replace(false)
                || state.select_all_hot.replace(false)
                || state.select_none_hot.replace(false)
                || state.hovered_file_row.replace(None).is_some();
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if pt_in_rect(&state.close_rect.get(), x, y) {
                state.forward_command(CANCEL_ACTION_COMMAND);
                return LRESULT(0);
            }
            if matches!(
                state.kind.get(),
                ActionDialogKind::Assign | ActionDialogKind::AssignLine
            ) && pt_in_rect(&state.dropdown_btn_rect.get(), x, y)
            {
                if state.dropdown_open.get() {
                    state.close_dropdown();
                } else {
                    unsafe {
                        let _ = SetFocus(Some(state.input));
                    }
                    state.open_dropdown(false);
                }
                return LRESULT(0);
            }
            if state.dropdown_open.get() {
                state.close_dropdown();
            }
            if state.kind.get() == ActionDialogKind::Assign && !state.in_flight.get() {
                if pt_in_rect(&state.select_all_rect.get(), x, y) {
                    for row in state.assignable_files.borrow_mut().iter_mut() {
                        row.checked = true;
                    }
                    state.sync_apply_enabled();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                if pt_in_rect(&state.select_none_rect.get(), x, y) {
                    for row in state.assignable_files.borrow_mut().iter_mut() {
                        row.checked = false;
                    }
                    state.sync_apply_enabled();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                let list_rect = state.file_list_rect.get();
                if pt_in_rect(&list_rect, x, y) {
                    let row_h = state.px(28.0).max(22);
                    let rel_y = y - (list_rect.top + state.px(4.0));
                    if rel_y >= 0 {
                        let slot = (rel_y / row_h) as usize;
                        let idx = state.file_scroll.get() as usize + slot;
                        let toggled = {
                            let mut files = state.assignable_files.borrow_mut();
                            if let Some(row) = files.get_mut(idx) {
                                row.checked = !row.checked;
                                true
                            } else {
                                false
                            }
                        };
                        if toggled {
                            state.sync_apply_enabled();
                            unsafe {
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                            return LRESULT(0);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let kind = state.kind.get();
            if kind == ActionDialogKind::Assign || kind.is_changelist() {
                let delta = ((wparam.0 >> 16) as u16 as i16) as i32;
                let step = if delta > 0 { -1 } else { 1 };
                state
                    .file_scroll
                    .set((state.file_scroll.get() + step).max(0));
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            state.forward_command(CANCEL_ACTION_COMMAND);
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let dd = state.dropdown_hwnd.replace(HWND::default());
                if !dd.is_invalid() {
                    let _ = DestroyWindow(dd);
                }
                for (child, prev) in [
                    (state.input, state.prev_input_proc.replace(0)),
                    (state.line, state.prev_line_proc.replace(0)),
                    (state.apply, state.prev_apply_proc.replace(0)),
                    (state.cancel, state.prev_cancel_proc.replace(0)),
                ] {
                    if !child.is_invalid() && prev != 0 {
                        SetWindowLongPtrW(child, GWLP_WNDPROC, prev);
                    }
                }
                for cell in [
                    &state.title_font,
                    &state.body_font,
                    &state.label_font,
                    &state.mono_font,
                ] {
                    let old = cell.replace(HFONT::default());
                    if !old.is_invalid() {
                        let _ = DeleteObject(old.into());
                    }
                }
                let old_brush = state.edit_brush.replace(HBRUSH::default());
                if !old_brush.is_invalid() {
                    let _ = DeleteObject(old_brush.into());
                }
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // Free popup state only after all child controls have finished WM_DESTROY/WM_NCDESTROY.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub(crate) struct ActionDialogPopup {
    hwnd: HWND,
}

impl ActionDialogPopup {
    pub(crate) fn create(owner: HWND) -> windows::core::Result<Self> {
        // SAFETY: Registers popup class once and creates hidden WS_POPUP owned by frame.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(action_dialog_wnd_proc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: ACTION_DIALOG_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let mut create_state = Some(Box::new(ActionPopupState {
                owner,
                hwnd: HWND::default(),
                dropdown_hwnd: Cell::new(HWND::default()),
                input: HWND::default(),
                line: HWND::default(),
                apply: HWND::default(),
                cancel: HWND::default(),
                prev_input_proc: Cell::new(0),
                prev_line_proc: Cell::new(0),
                prev_apply_proc: Cell::new(0),
                prev_cancel_proc: Cell::new(0),
                kind: Cell::new(ActionDialogKind::Assign),
                file: RefCell::new(String::new()),
                changelist: RefCell::new(String::new()),
                changelist_files: RefCell::new(Vec::new()),
                existing_changelists: RefCell::new(Vec::new()),
                assignable_files: RefCell::new(Vec::new()),
                close_rect: Cell::new(RECT::default()),
                close_hot: Cell::new(false),
                dropdown_btn_rect: Cell::new(RECT::default()),
                dropdown_btn_hot: Cell::new(false),
                dropdown_open: Cell::new(false),
                dropdown_filter_active: Cell::new(false),
                dropdown_hot: Cell::new(None),
                dropdown_scroll: Cell::new(0),
                dropdown_tracking_mouse: Cell::new(false),
                suppress_en_change: Cell::new(false),
                file_list_rect: Cell::new(RECT::default()),
                file_scroll: Cell::new(0),
                hovered_file_row: Cell::new(None),
                select_all_rect: Cell::new(RECT::default()),
                select_none_rect: Cell::new(RECT::default()),
                select_all_hot: Cell::new(false),
                select_none_hot: Cell::new(false),
                input_frame: Cell::new(RECT::default()),
                line_frame: Cell::new(RECT::default()),
                dark: Cell::new(true),
                dpi: Cell::new(GetDpiForWindow(owner).max(96)),
                tracking_mouse: Cell::new(false),
                title_font: Cell::new(HFONT::default()),
                body_font: Cell::new(HFONT::default()),
                label_font: Cell::new(HFONT::default()),
                mono_font: Cell::new(HFONT::default()),
                edit_brush: Cell::new(HBRUSH::default()),
                in_flight: Cell::new(false),
                apply_allowed: Cell::new(true),
            }));
            // Stack-slot ownership transfer prevents double-free if CreateWindowExW fails after WM_NCCREATE.
            let hwnd = CreateWindowExW(
                Default::default(),
                ACTION_DIALOG_CLASS,
                w!(""),
                WS_POPUP | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                520,
                320,
                Some(owner),
                None,
                Some(instance.into()),
                Some((&mut create_state as *mut Option<Box<ActionPopupState>>).cast::<c_void>()),
            )?;
            Ok(Self { hwnd })
        }
    }

    pub(crate) fn is_visible(&self) -> bool {
        if self.hwnd.is_invalid() {
            return false;
        }
        // SAFETY: Valid owned popup HWND.
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    pub(crate) fn hide(&self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Valid owned popup HWND on UI thread.
            unsafe {
                let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
                if !ptr.is_null() {
                    (*ptr).close_dropdown();
                }
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub(crate) fn set_theme(&self, dark: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return;
            }
            let state = &*ptr;
            state.dark.set(dark);
            state.recreate_resources();
            apply_dwm_popup_chrome(self.hwnd, dark);
            let dd = state.dropdown_hwnd.get();
            if !dd.is_invalid() {
                apply_dwm_popup_chrome(dd, dark);
                let _ = InvalidateRect(Some(dd), None, true);
            }
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    pub(crate) fn set_enabled(&self, enabled: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return;
            }
            let state = &*ptr;
            state.in_flight.set(!enabled);
            if !enabled {
                state.close_dropdown();
            }
            for control in [state.cancel, state.input, state.line] {
                if !control.is_invalid() {
                    let _ = EnableWindow(control, enabled);
                }
            }
            state.sync_apply_enabled();
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub(crate) fn input_text(&self) -> String {
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return String::new();
            }
            read_window_text((*ptr).input)
        }
    }

    pub(crate) fn line_text(&self) -> String {
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return String::new();
            }
            read_window_text((*ptr).line)
        }
    }

    pub(crate) fn selected_files(&self) -> Vec<String> {
        if self.hwnd.is_invalid() {
            return Vec::new();
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return Vec::new();
            }
            (*ptr).selected_files()
        }
    }

    pub(crate) fn open(&self, req: ActionDialogRequest) -> windows::core::Result<()> {
        if self.hwnd.is_invalid() {
            return Ok(());
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return Ok(());
            }
            let state = &*ptr;
            state.close_dropdown();
            let dpi = GetDpiForWindow(state.owner).max(96);
            let theme_or_dpi_changed =
                state.dpi.replace(dpi) != dpi || state.dark.replace(req.dark) != req.dark;
            state.kind.set(req.kind);
            state.file.replace(req.file.clone());
            state.changelist.replace(req.changelist.clone());
            state.changelist_files.replace(req.changelist_files.clone());
            state.existing_changelists.replace(req.existing_changelists);

            let mut rows: Vec<AssignableFileRow> = req
                .assignable_files
                .into_iter()
                .map(|item| {
                    let checked = item.path == req.file;
                    AssignableFileRow {
                        path: item.path,
                        changelist: item.changelist,
                        checked,
                    }
                })
                .collect();
            if !rows.iter().any(|row| row.checked) && !req.file.is_empty() {
                rows.insert(
                    0,
                    AssignableFileRow {
                        path: req.file.clone(),
                        changelist: req.changelist.clone(),
                        checked: true,
                    },
                );
            }
            let initial_checked_pos = rows.iter().position(|row| row.checked).unwrap_or(0);
            let initial_scroll = if rows.len() > 6 && initial_checked_pos >= 6 {
                (initial_checked_pos + 1 - 6) as i32
            } else {
                0
            };
            state.assignable_files.replace(rows);
            state.file_scroll.set(initial_scroll);
            state.hovered_file_row.set(None);
            state.in_flight.set(false);
            state.apply_allowed.set(true);
            if theme_or_dpi_changed || state.title_font.get().is_invalid() {
                state.recreate_resources();
            }
            apply_dwm_popup_chrome(self.hwnd, req.dark);

            let changelist_action = req.kind.is_changelist();
            let input_value = if changelist_action {
                req.changelist_files.join("; ")
            } else {
                req.changelist
            };
            SendMessageW(
                state.input,
                EM_SETREADONLY,
                Some(WPARAM(usize::from(changelist_action))),
                None,
            );
            let input_w = wide_null(&input_value);
            let line_w = wide_null(&req.initial_line);
            state.suppress_en_change.set(true);
            SetWindowTextW(state.input, PCWSTR(input_w.as_ptr()))?;
            SetWindowTextW(state.line, PCWSTR(line_w.as_ptr()))?;
            state.suppress_en_change.set(false);
            for control in [state.cancel, state.input, state.line] {
                if !control.is_invalid() {
                    let _ = EnableWindow(control, true);
                }
            }

            let (desired_w, desired_h) = state.desired_size();
            let (x, y, w, h) = center_in_owner_work_area(state.owner, desired_w, desired_h);
            SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER)?;
            state.layout();
            state.sync_apply_enabled();
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = InvalidateRect(Some(self.hwnd), None, true);

            match req.kind {
                ActionDialogKind::Assign | ActionDialogKind::AssignLine => {
                    let _ = SetFocus(Some(state.input));
                    SendMessageW(state.input, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                }
                ActionDialogKind::Revert
                | ActionDialogKind::RevertChangelist
                | ActionDialogKind::SubmitChangelist => {
                    let _ = SetFocus(Some(self.hwnd));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn set_apply_enabled(&self, enabled: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return;
            }
            let state = &*ptr;
            state.apply_allowed.set(enabled);
            state.sync_apply_enabled();
        }
    }

    pub(crate) fn destroy(&self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Valid owned popup HWND.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Blame parsing & BlameDialogPopup
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BlameRow {
    pub line: String,
    pub source: String,
    pub sha: String,
    pub short_sha: String,
    pub author: String,
    pub email: String,
    pub date: String,
    pub summary: String,
    pub uncommitted: bool,
    pub same_commit_as_prev: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ParsedBlame {
    pub side_label: String,
    pub file: String,
    pub changelist: String,
    pub rows: Vec<BlameRow>,
    pub message: Option<String>,
}

pub(crate) fn parse_blame_text(raw: &str) -> ParsedBlame {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedBlame {
            message: Some("Loading blame...".to_owned()),
            ..Default::default()
        };
    }

    let mut lines = raw.lines();
    let Some(header) = lines.next() else {
        return ParsedBlame {
            message: Some(trimmed.to_owned()),
            ..Default::default()
        };
    };

    let Some(rest) = header.strip_prefix("Blame ") else {
        return ParsedBlame {
            message: Some(trimmed.to_owned()),
            ..Default::default()
        };
    };

    // Header format: "Blame <side> — <file> [<cl>]"
    let (side_label, file, changelist) = if let Some((side, tail)) = rest.split_once(" \u{2014} ") {
        if let Some((f, cl_part)) = tail.rsplit_once(" [") {
            (
                side.trim().to_owned(),
                f.trim().to_owned(),
                cl_part.trim_end_matches(']').to_owned(),
            )
        } else {
            (
                side.trim().to_owned(),
                tail.trim().to_owned(),
                String::new(),
            )
        }
    } else {
        (rest.trim().to_owned(), String::new(), String::new())
    };

    let mut rows = Vec::new();
    let mut prev_key: Option<String> = None;
    let remaining: Vec<&str> = lines.collect();
    if remaining.len() == 1 && remaining[0].trim() == "This source side is empty." {
        return ParsedBlame {
            side_label,
            file,
            changelist,
            rows,
            message: Some("This source side is empty.".to_owned()),
        };
    }

    let mut idx = 0;
    while idx < remaining.len() {
        let code_line = remaining[idx];
        let Some((line_no, source)) = code_line.split_once(": ") else {
            idx += 1;
            continue;
        };
        let meta = remaining.get(idx + 1).copied().unwrap_or("");
        idx += 2;

        let (sha, short_sha, author, email, date, summary, uncommitted, commit_key) =
            if meta.trim() == "Uncommitted in this source" || meta.is_empty() {
                (
                    String::new(),
                    "Local".to_owned(),
                    "Uncommitted".to_owned(),
                    String::new(),
                    String::new(),
                    "Uncommitted in this source".to_owned(),
                    true,
                    "__uncommitted__".to_owned(),
                )
            } else {
                parse_blame_meta_line(meta)
            };

        let same_commit_as_prev = prev_key.as_deref() == Some(commit_key.as_str());
        prev_key = Some(commit_key);

        rows.push(BlameRow {
            line: line_no.trim().to_owned(),
            source: source.to_owned(),
            sha,
            short_sha,
            author,
            email,
            date,
            summary,
            uncommitted,
            same_commit_as_prev,
        });
    }

    let message = if rows.is_empty() {
        Some(trimmed.to_owned())
    } else {
        None
    };

    ParsedBlame {
        side_label,
        file,
        changelist,
        rows,
        message,
    }
}

fn parse_blame_meta_line(
    meta: &str,
) -> (String, String, String, String, String, String, bool, String) {
    // Format: "<sha> <author> <<email>> <date> <summary>"
    let mut parts = meta.splitn(2, ' ');
    let sha = parts.next().unwrap_or("").trim().to_owned();
    let rest = parts.next().unwrap_or("").trim();
    let short_sha: String = sha.chars().take(7).collect();

    let (author, email, after_email) = if let Some((before_lt, after_lt)) = rest.split_once(" <") {
        if let Some((em, tail)) = after_lt.split_once('>') {
            (
                before_lt.trim().to_owned(),
                em.trim().to_owned(),
                tail.trim(),
            )
        } else {
            (rest.to_owned(), String::new(), "")
        }
    } else {
        (rest.to_owned(), String::new(), "")
    };

    let (date, summary) = if let Some((d, s)) = after_email.split_once(' ') {
        (d.trim().to_owned(), s.trim().to_owned())
    } else {
        (after_email.trim().to_owned(), String::new())
    };
    let short_date = date.get(..10).unwrap_or(&date).to_owned();
    let key = sha.clone();
    (
        sha, short_sha, author, email, short_date, summary, false, key,
    )
}

pub(crate) fn filter_blame_rows(rows: &[BlameRow], query: &str) -> Vec<usize> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return (0..rows.len()).collect();
    }
    rows.iter()
        .enumerate()
        .filter(|(_, row)| {
            row.source.to_ascii_lowercase().contains(&needle)
                || row.author.to_ascii_lowercase().contains(&needle)
                || row.sha.to_ascii_lowercase().contains(&needle)
                || row.summary.to_ascii_lowercase().contains(&needle)
                || row.line.contains(&needle)
                || row.date.contains(&needle)
        })
        .map(|(i, _)| i)
        .collect()
}

struct BlamePopupState {
    owner: HWND,
    hwnd: HWND,
    raw_edit: HWND,
    filter_edit: HWND,
    copy_btn: HWND,
    close_btn: HWND,
    prev_filter_proc: Cell<isize>,
    prev_copy_proc: Cell<isize>,
    prev_close_proc: Cell<isize>,
    raw_text: RefCell<String>,
    parsed: RefCell<ParsedBlame>,
    filtered_indices: RefCell<Vec<usize>>,
    scroll_row: Cell<usize>,
    selected_visible: Cell<Option<usize>>,
    hovered_visible: Cell<Option<usize>>,
    copied_flash: Cell<bool>,
    dark: Cell<bool>,
    dpi: Cell<u32>,
    tracking_mouse: Cell<bool>,
    filter_frame: Cell<RECT>,
    table_rect: Cell<RECT>,
    title_font: Cell<HFONT>,
    body_font: Cell<HFONT>,
    label_font: Cell<HFONT>,
    mono_font: Cell<HFONT>,
    mono_bold_font: Cell<HFONT>,
    edit_brush: Cell<HBRUSH>,
}

impl BlamePopupState {
    fn scale(&self) -> f32 {
        (self.dpi.get() as f32 / 96.0).max(1.0)
    }

    fn px(&self, dips: f32) -> i32 {
        (dips * self.scale()).round() as i32
    }

    fn row_height(&self) -> i32 {
        self.px(23.0).max(18)
    }

    fn recreate_resources(&self) {
        let dpi = self.dpi.get().max(96) as i32;
        let palette = dialog_palette(self.dark.get());
        // SAFETY: STA owns all popup fonts and brushes.
        unsafe {
            for cell in [
                &self.title_font,
                &self.body_font,
                &self.label_font,
                &self.mono_font,
                &self.mono_bold_font,
            ] {
                let old = cell.replace(HFONT::default());
                if !old.is_invalid() {
                    let _ = DeleteObject(old.into());
                }
            }
            let old_brush = self.edit_brush.replace(HBRUSH::default());
            if !old_brush.is_invalid() {
                let _ = DeleteObject(old_brush.into());
            }
            let title = make_gdi_font(dpi, 11, 600, "Segoe UI");
            let body = make_gdi_font(dpi, 9, 400, "Segoe UI");
            let label = make_gdi_font(dpi, 8, 600, "Segoe UI");
            let mono = make_gdi_font(dpi, 9, 400, "Consolas");
            let mono_bold = make_gdi_font(dpi, 9, 600, "Consolas");
            self.title_font.set(title);
            self.body_font.set(body);
            self.label_font.set(label);
            self.mono_font.set(mono);
            self.mono_bold_font.set(mono_bold);
            self.edit_brush.set(CreateSolidBrush(palette.raised));
            if !self.filter_edit.is_invalid() && !body.is_invalid() {
                SendMessageW(
                    self.filter_edit,
                    WM_SETFONT,
                    Some(WPARAM(body.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
    }

    fn rebuild_filter(&self) {
        let query = unsafe { read_window_text(self.filter_edit) };
        let parsed = self.parsed.borrow();
        let indices = filter_blame_rows(&parsed.rows, &query);
        let len = indices.len();
        self.filtered_indices.replace(indices);
        self.scroll_row.set(0);
        self.selected_visible
            .set(if len > 0 { Some(0) } else { None });
        self.hovered_visible.set(None);
    }

    fn layout(&self) {
        let mut rect = RECT::default();
        // SAFETY: Valid popup HWND on UI thread.
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        let pad = self.px(16.0);
        let header_h = self.px(50.0);
        let col_hdr_h = self.px(26.0);
        let footer_h = self.px(36.0);

        let btn_h = self.px(28.0);
        let btn_y = (header_h - btn_h) / 2;
        let close_w = self.px(66.0);
        let copy_w = self.px(68.0);
        let filter_w = self.px(190.0).min((rect.right / 3).max(self.px(110.0)));
        let gap = self.px(8.0);

        let close_x = rect.right - pad - close_w;
        let copy_x = close_x - gap - copy_w;
        let filter_frame = RECT {
            left: (copy_x - gap - filter_w).max(pad + self.px(180.0)),
            top: btn_y,
            right: copy_x - gap,
            bottom: btn_y + btn_h,
        };
        self.filter_frame.set(filter_frame);
        self.table_rect.set(RECT {
            left: 1,
            top: header_h + col_hdr_h,
            right: (rect.right - 1).max(2),
            bottom: (rect.bottom - footer_h).max(header_h + col_hdr_h + 24),
        });

        let inset_x = self.px(8.0);
        let inset_y = self.px(5.0);
        // SAFETY: Valid owned child controls of blame popup.
        unsafe {
            if filter_frame.right - filter_frame.left > self.px(60.0) {
                let _ = MoveWindow(
                    self.filter_edit,
                    filter_frame.left + inset_x,
                    filter_frame.top + inset_y,
                    (filter_frame.right - filter_frame.left - inset_x * 2).max(20),
                    (filter_frame.bottom - filter_frame.top - inset_y * 2).max(16),
                    true,
                );
                let _ = ShowWindow(self.filter_edit, SW_SHOW);
            } else {
                let _ = ShowWindow(self.filter_edit, SW_HIDE);
            }
            let _ = MoveWindow(self.copy_btn, copy_x, btn_y, copy_w, btn_h, true);
            let _ = MoveWindow(self.close_btn, close_x, btn_y, close_w, btn_h, true);
            let _ = ShowWindow(self.copy_btn, SW_SHOW);
            let _ = ShowWindow(self.close_btn, SW_SHOW);
            let _ = ShowWindow(self.raw_edit, SW_HIDE);
        }
    }

    fn visible_row_capacity(&self) -> usize {
        let tr = self.table_rect.get();
        ((tr.bottom - tr.top) / self.row_height()).max(1) as usize
    }

    fn scroll_by(&self, delta: isize) {
        let total = self.filtered_indices.borrow().len();
        let cap = self.visible_row_capacity();
        let max_scroll = total.saturating_sub(cap);
        let current = self.scroll_row.get() as isize;
        let next = (current + delta).clamp(0, max_scroll as isize) as usize;
        if next != self.scroll_row.get() {
            self.scroll_row.set(next);
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn select_and_reveal(&self, next_visible: usize) {
        let total = self.filtered_indices.borrow().len();
        if total == 0 {
            self.selected_visible.set(None);
            return;
        }
        let target = next_visible.min(total - 1);
        self.selected_visible.set(Some(target));
        let cap = self.visible_row_capacity();
        let mut scroll = self.scroll_row.get();
        if target < scroll {
            scroll = target;
        } else if target >= scroll + cap {
            scroll = target + 1 - cap;
        }
        self.scroll_row.set(scroll);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn paint_into(&self, hdc: HDC, rect: &RECT) {
        let palette = dialog_palette(self.dark.get());
        let dark = self.dark.get();
        let scale = self.scale();
        let pad = self.px(16.0);
        let header_h = self.px(50.0);
        let col_hdr_h = self.px(26.0);
        let footer_h = self.px(36.0);
        let table = self.table_rect.get();
        let parsed = self.parsed.borrow();
        let filtered = self.filtered_indices.borrow();

        // SAFETY: Valid memory or paint HDC and GDI handles owned by popup.
        unsafe {
            let bg = CreateSolidBrush(palette.surface);
            FillRect(hdc, rect, bg);
            let _ = DeleteObject(bg.into());

            // Header bar.
            let hdr_brush = CreateSolidBrush(palette.header);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: rect.right,
                    bottom: header_h,
                },
                hdr_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: rect.bottom - footer_h,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                hdr_brush,
            );
            let _ = DeleteObject(hdr_brush.into());

            // Column header strip.
            let sub_brush = CreateSolidBrush(palette.raised);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: header_h,
                    right: rect.right,
                    bottom: header_h + col_hdr_h,
                },
                sub_brush,
            );
            let _ = DeleteObject(sub_brush.into());

            // Dividers.
            let div = CreateSolidBrush(palette.divider);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: header_h - 1,
                    right: rect.right,
                    bottom: header_h,
                },
                div,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: header_h + col_hdr_h - 1,
                    right: rect.right,
                    bottom: header_h + col_hdr_h,
                },
                div,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: rect.bottom - footer_h,
                    right: rect.right,
                    bottom: rect.bottom - footer_h + 1,
                },
                div,
            );
            let _ = DeleteObject(div.into());

            // Header title, side pill, file path.
            SetBkMode(hdc, TRANSPARENT);
            let filter_frame = self.filter_frame.get();
            let title_max_x = (filter_frame.left - self.px(12.0)).max(pad + self.px(80.0));
            let prev_font = SelectObject(hdc, self.title_font.get().into());
            SetTextColor(hdc, palette.text);
            let mut tr = RECT {
                left: pad,
                top: 0,
                right: pad + self.px(56.0),
                bottom: header_h,
            };
            let _ = draw_text_str(hdc, "Blame", &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            SelectObject(hdc, prev_font);

            let mut cx = tr.right + self.px(4.0);
            if !parsed.side_label.is_empty() && cx + self.px(44.0) < title_max_x {
                let is_old = parsed.side_label.eq_ignore_ascii_case("old");
                let pill_text = if is_old { "Old" } else { "New" };
                let (pbg, pfg) = if is_old {
                    (palette.warn_bg, palette.warn_text)
                } else {
                    (palette.badge_bg, palette.badge_text)
                };
                let pw = draw_pill(
                    hdc,
                    self.label_font.get(),
                    cx,
                    header_h / 2,
                    pill_text,
                    (pbg, pfg),
                    scale,
                );
                cx += pw + self.px(10.0);
            }

            if !parsed.file.is_empty() && cx + self.px(40.0) < title_max_x {
                let prev_font = SelectObject(hdc, self.mono_font.get().into());
                SetTextColor(hdc, palette.muted);
                let label = if parsed.changelist.is_empty() {
                    parsed.file.clone()
                } else {
                    format!("{}  [{}]", parsed.file, parsed.changelist)
                };
                let mut fr = RECT {
                    left: cx,
                    top: 0,
                    right: title_max_x,
                    bottom: header_h,
                };
                let _ = draw_text_str(
                    hdc,
                    &label,
                    &mut fr,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(hdc, prev_font);
            }

            // Filter rounded frame + placeholder text when empty.
            if filter_frame.right - filter_frame.left > self.px(60.0) {
                let focused = GetFocus() == self.filter_edit;
                draw_rounded_box(
                    hdc,
                    &filter_frame,
                    self.px(6.0),
                    palette.raised,
                    if focused {
                        palette.accent
                    } else {
                        palette.border
                    },
                );
            }

            // Column layout.
            let stripe_w = self.px(4.0);
            let col_sha_x = self.px(12.0);
            let col_sha_w = self.px(68.0);
            let col_author_x = col_sha_x + col_sha_w + self.px(8.0);
            let col_author_w = self.px(128.0);
            let col_date_x = col_author_x + col_author_w + self.px(8.0);
            let col_date_w = self.px(84.0);
            let col_line_x = col_date_x + col_date_w + self.px(8.0);
            let col_line_w = self.px(46.0);
            let col_code_x = col_line_x + col_line_w + self.px(14.0);
            let scrollbar_w = self.px(10.0);
            let col_code_right = (table.right - scrollbar_w - self.px(8.0)).max(col_code_x + 40);

            // Paint column headers.
            let prev_font = SelectObject(hdc, self.label_font.get().into());
            SetTextColor(hdc, palette.muted);
            for (title, x, w, right_align) in [
                ("COMMIT", col_sha_x, col_sha_w, false),
                ("AUTHOR", col_author_x, col_author_w, false),
                ("DATE", col_date_x, col_date_w, false),
                ("LINE", col_line_x, col_line_w, true),
                ("SOURCE", col_code_x, col_code_right - col_code_x, false),
            ] {
                let mut hr = RECT {
                    left: x,
                    top: header_h,
                    right: x + w,
                    bottom: header_h + col_hdr_h,
                };
                let align = if right_align { DT_RIGHT } else { DT_LEFT };
                let _ = draw_text_str(hdc, title, &mut hr, align | DT_VCENTER | DT_SINGLELINE);
            }
            SelectObject(hdc, prev_font);

            // Table body or empty/loading message.
            if let Some(message) = parsed.message.as_deref() {
                let prev_font = SelectObject(hdc, self.body_font.get().into());
                SetTextColor(hdc, palette.muted);
                let mut mr = RECT {
                    left: pad * 2,
                    top: table.top + self.px(32.0),
                    right: rect.right - pad * 2,
                    bottom: table.bottom - self.px(16.0),
                };
                let _ = draw_text_str(hdc, message, &mut mr, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);
                SelectObject(hdc, prev_font);
            } else if filtered.is_empty() {
                let prev_font = SelectObject(hdc, self.body_font.get().into());
                SetTextColor(hdc, palette.muted);
                let mut mr = RECT {
                    left: pad * 2,
                    top: table.top + self.px(32.0),
                    right: rect.right - pad * 2,
                    bottom: table.bottom - self.px(16.0),
                };
                let _ = draw_text_str(
                    hdc,
                    "No blame lines match the filter.",
                    &mut mr,
                    DT_LEFT | DT_SINGLELINE,
                );
                SelectObject(hdc, prev_font);
            } else {
                let row_h = self.row_height();
                let cap = self.visible_row_capacity();
                let scroll = self.scroll_row.get().min(filtered.len().saturating_sub(1));
                let selected = self.selected_visible.get();
                let hovered = self.hovered_visible.get();

                // Vertical separator between line number gutter and source code.
                let gutter_div = CreateSolidBrush(palette.divider);
                FillRect(
                    hdc,
                    &RECT {
                        left: col_code_x - self.px(7.0),
                        top: table.top,
                        right: col_code_x - self.px(6.0),
                        bottom: table.bottom,
                    },
                    gutter_div,
                );
                let _ = DeleteObject(gutter_div.into());

                for slot in 0..cap {
                    let vis_idx = scroll + slot;
                    let Some(&row_idx) = filtered.get(vis_idx) else {
                        break;
                    };
                    let row = &parsed.rows[row_idx];
                    let ry = table.top + (slot as i32) * row_h;
                    if ry + row_h > table.bottom {
                        break;
                    }
                    let row_rect = RECT {
                        left: table.left,
                        top: ry,
                        right: table.right - scrollbar_w,
                        bottom: ry + row_h,
                    };

                    let row_bg = if selected == Some(vis_idx) {
                        Some(palette.selected)
                    } else if hovered == Some(vis_idx) {
                        Some(palette.hover)
                    } else if vis_idx % 2 == 1 {
                        Some(palette.row_alt)
                    } else {
                        None
                    };
                    if let Some(bg_col) = row_bg {
                        let rb = CreateSolidBrush(bg_col);
                        FillRect(hdc, &row_rect, rb);
                        let _ = DeleteObject(rb.into());
                    }

                    // Commit color stripe.
                    let stripe_col = commit_stripe_color(&row.sha, row.uncommitted, dark);
                    let sb = CreateSolidBrush(stripe_col);
                    FillRect(
                        hdc,
                        &RECT {
                            left: table.left + self.px(3.0),
                            top: ry
                                + if row.same_commit_as_prev && slot > 0 {
                                    0
                                } else {
                                    2
                                },
                            right: table.left + self.px(3.0) + stripe_w,
                            bottom: ry + row_h,
                        },
                        sb,
                    );
                    let _ = DeleteObject(sb.into());

                    // Show commit/author/date on the first line of each commit block (or first visible row).
                    let show_meta = !row.same_commit_as_prev || slot == 0;
                    if show_meta {
                        let prev = SelectObject(hdc, self.mono_bold_font.get().into());
                        SetTextColor(
                            hdc,
                            if row.uncommitted {
                                palette.warn_text
                            } else {
                                stripe_col
                            },
                        );
                        let mut sr = RECT {
                            left: col_sha_x,
                            top: ry,
                            right: col_sha_x + col_sha_w,
                            bottom: ry + row_h,
                        };
                        let _ = draw_text_str(
                            hdc,
                            &row.short_sha,
                            &mut sr,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                        SelectObject(hdc, prev);

                        let prev = SelectObject(hdc, self.body_font.get().into());
                        SetTextColor(hdc, palette.muted);
                        let mut ar = RECT {
                            left: col_author_x,
                            top: ry,
                            right: col_author_x + col_author_w,
                            bottom: ry + row_h,
                        };
                        let _ = draw_text_str(
                            hdc,
                            &row.author,
                            &mut ar,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                        let mut dr = RECT {
                            left: col_date_x,
                            top: ry,
                            right: col_date_x + col_date_w,
                            bottom: ry + row_h,
                        };
                        let _ = draw_text_str(
                            hdc,
                            &row.date,
                            &mut dr,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                        SelectObject(hdc, prev);
                    }

                    // Line number + source code.
                    let prev = SelectObject(hdc, self.mono_font.get().into());
                    SetTextColor(hdc, palette.muted);
                    let mut lr = RECT {
                        left: col_line_x,
                        top: ry,
                        right: col_line_x + col_line_w,
                        bottom: ry + row_h,
                    };
                    let _ = draw_text_str(
                        hdc,
                        &row.line,
                        &mut lr,
                        DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
                    );

                    SetTextColor(hdc, palette.text);
                    let display_src = row.source.replace('\t', "    ");
                    let mut cr = RECT {
                        left: col_code_x,
                        top: ry,
                        right: col_code_right,
                        bottom: ry + row_h,
                    };
                    let _ = draw_text_str(
                        hdc,
                        &display_src,
                        &mut cr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    SelectObject(hdc, prev);
                }

                // Minimalist scrollbar thumb.
                if filtered.len() > cap {
                    let track_h = (table.bottom - table.top - self.px(8.0)).max(24);
                    let thumb_h = ((cap as f32 / filtered.len() as f32) * track_h as f32)
                        .round()
                        .max(self.px(24.0) as f32) as i32;
                    let max_scroll = filtered.len().saturating_sub(cap).max(1);
                    let thumb_y = table.top
                        + self.px(4.0)
                        + ((scroll as f32 / max_scroll as f32) * (track_h - thumb_h) as f32).round()
                            as i32;
                    let thumb = RECT {
                        left: table.right - self.px(8.0),
                        top: thumb_y,
                        right: table.right - self.px(3.0),
                        bottom: thumb_y + thumb_h,
                    };
                    draw_rounded_box(hdc, &thumb, self.px(5.0), palette.border, palette.border);
                }
            }

            // Footer commit detail bar.
            let active_row = self
                .hovered_visible
                .get()
                .or_else(|| self.selected_visible.get())
                .and_then(|vis| filtered.get(vis).copied())
                .and_then(|idx| parsed.rows.get(idx));
            let detail_text = match active_row {
                Some(row) if row.uncommitted => {
                    format!("Line {}  |  Uncommitted in this source", row.line)
                }
                Some(row) => {
                    let email_part = if row.email.is_empty() {
                        String::new()
                    } else {
                        format!(" <{}>", row.email)
                    };
                    let summary_part = if row.summary.is_empty() {
                        String::new()
                    } else {
                        format!("  |  {}", row.summary)
                    };
                    format!(
                        "{}  |  {}{}{}  |  {}",
                        row.short_sha, row.author, email_part, summary_part, row.date
                    )
                }
                None => "Esc to close".to_owned(),
            };
            let count_text = if parsed.rows.is_empty() {
                String::new()
            } else if filtered.len() == parsed.rows.len() {
                format!("{} lines", parsed.rows.len())
            } else {
                format!("{} / {} lines", filtered.len(), parsed.rows.len())
            };
            let count_w = self.px(110.0);
            let prev = SelectObject(hdc, self.body_font.get().into());
            SetTextColor(hdc, palette.text);
            let mut dr = RECT {
                left: pad,
                top: rect.bottom - footer_h,
                right: rect.right - pad - count_w,
                bottom: rect.bottom,
            };
            let _ = draw_text_str(
                hdc,
                &detail_text,
                &mut dr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SetTextColor(hdc, palette.muted);
            let mut cntr = RECT {
                left: rect.right - pad - count_w,
                top: rect.bottom - footer_h,
                right: rect.right - pad,
                bottom: rect.bottom,
            };
            let _ = draw_text_str(
                hdc,
                &count_text,
                &mut cntr,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(hdc, prev);

            // Outer border.
            let border_brush = CreateSolidBrush(palette.border);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: rect.right,
                    bottom: 1,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: rect.bottom - 1,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: 1,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: rect.right - 1,
                    top: 0,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            let _ = DeleteObject(border_brush.into());
        }
    }

    fn paint(&self, hdc: HDC) {
        let mut rect = RECT::default();
        // SAFETY: Double-buffered GDI paint on owned popup window with RAII cleanup.
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
            let w = (rect.right - rect.left).max(1);
            let h = (rect.bottom - rect.top).max(1);
            if let Some(buffer) = DoubleBuffer::new(hdc, w, h) {
                self.paint_into(buffer.dc(), &rect);
                buffer.blit();
            } else {
                self.paint_into(hdc, &rect);
            }
        }
    }

    fn draw_button(&self, dis: &DRAWITEMSTRUCT) {
        let palette = dialog_palette(self.dark.get());
        let is_copy = dis.CtlID == BLAME_COPY_CONTROL as u32;
        let pressed = (dis.itemState.0 & 1) != 0;
        let label = if is_copy {
            if self.copied_flash.get() {
                "Copied"
            } else {
                "Copy"
            }
        } else {
            "Close"
        };
        let fill = if pressed {
            palette.button_hover
        } else {
            palette.button_bg
        };
        let border = if is_copy && self.copied_flash.get() {
            palette.accent
        } else {
            palette.border
        };
        // SAFETY: Valid DRAWITEMSTRUCT HDC and RECT provided by WM_DRAWITEM.
        unsafe {
            let bg = CreateSolidBrush(palette.header);
            FillRect(dis.hDC, &dis.rcItem, bg);
            let _ = DeleteObject(bg.into());
            draw_rounded_box(dis.hDC, &dis.rcItem, self.px(6.0), fill, border);
            SetBkMode(dis.hDC, TRANSPARENT);
            let prev = SelectObject(dis.hDC, self.body_font.get().into());
            SetTextColor(
                dis.hDC,
                if is_copy && self.copied_flash.get() {
                    palette.badge_text
                } else {
                    palette.text
                },
            );
            let mut tr = dis.rcItem;
            let _ = draw_text_str(
                dis.hDC,
                label,
                &mut tr,
                windows::Win32::Graphics::Gdi::DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(dis.hDC, prev);
        }
    }

    fn request_close(&self) {
        // SAFETY: Valid owner frame HWND on UI thread.
        unsafe {
            SendMessageW(
                self.owner,
                WM_COMMAND,
                Some(WPARAM(CLOSE_REVIEW_COMMAND)),
                None,
            );
        }
    }
}

unsafe extern "system" fn blame_filter_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let parent =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }.unwrap_or_default();
    let ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const BlamePopupState;
    if !ptr.is_null() {
        let state = unsafe { &*ptr };
        let prev = state.prev_filter_proc.get();
        match msg {
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    state.request_close();
                    return LRESULT(0);
                }
                if vk == VK_DOWN.0 {
                    let cur = state.selected_visible.get().unwrap_or(0);
                    state.select_and_reveal(cur.saturating_add(1));
                    return LRESULT(0);
                }
                if vk == VK_UP.0 {
                    let cur = state.selected_visible.get().unwrap_or(0);
                    state.select_and_reveal(cur.saturating_sub(1));
                    return LRESULT(0);
                }
            }
            windows::Win32::UI::WindowsAndMessaging::WM_SETFOCUS
            | windows::Win32::UI::WindowsAndMessaging::WM_KILLFOCUS => unsafe {
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            },
            _ => {}
        }
        if prev != 0 {
            let proc: WNDPROC = unsafe { std::mem::transmute(prev) };
            return unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) };
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn blame_button_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let parent =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }.unwrap_or_default();
    let ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const BlamePopupState;
    if !ptr.is_null() {
        let state = unsafe { &*ptr };
        let prev = if hwnd == state.copy_btn {
            state.prev_copy_proc.get()
        } else {
            state.prev_close_proc.get()
        };
        if msg == WM_KEYDOWN && (wparam.0 as u16) == VK_ESCAPE.0 {
            state.request_close();
            return LRESULT(0);
        }
        if prev != 0 {
            let proc: WNDPROC = unsafe { std::mem::transmute(prev) };
            return unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) };
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn blame_dialog_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe {
            &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW)
        };
        let slot = cs.lpCreateParams as *mut Option<Box<BlamePopupState>>;
        if !slot.is_null() {
            unsafe {
                if let Some(mut state) = (*slot).take() {
                    state.hwnd = hwnd;
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
                }
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut BlamePopupState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &*ptr };

    match msg {
        WM_CREATE => {
            unsafe {
                let instance = GetModuleHandleW(None).unwrap_or_default();
                let hinst: HINSTANCE = instance.into();
                // Hidden read-only EDIT exists only under `test-probe` for live-probe harness reads.
                #[cfg(feature = "test-probe")]
                let raw_edit = CreateWindowExW(
                    Default::default(),
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            (ES_MULTILINE | ES_READONLY) as u32,
                        ),
                    0,
                    0,
                    0,
                    0,
                    Some(hwnd),
                    Some(HMENU(REVIEW_TEXT_CONTROL as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                #[cfg(not(feature = "test-probe"))]
                let raw_edit = HWND::default();
                let filter_edit = CreateWindowExW(
                    Default::default(),
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            ES_AUTOHSCROLL as u32,
                        ),
                    0,
                    0,
                    160,
                    24,
                    Some(hwnd),
                    Some(HMENU(BLAME_FILTER_CONTROL as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let copy_btn = CreateWindowExW(
                    Default::default(),
                    w!("BUTTON"),
                    w!("Copy blame"),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_OWNERDRAW as u32,
                        ),
                    0,
                    0,
                    68,
                    28,
                    Some(hwnd),
                    Some(HMENU(BLAME_COPY_CONTROL as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let close_btn = CreateWindowExW(
                    Default::default(),
                    w!("BUTTON"),
                    w!("Close"),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_OWNERDRAW as u32,
                        ),
                    0,
                    0,
                    66,
                    28,
                    Some(hwnd),
                    Some(HMENU(CLOSE_REVIEW_COMMAND as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                (*ptr).raw_edit = raw_edit;
                (*ptr).filter_edit = filter_edit;
                (*ptr).copy_btn = copy_btn;
                (*ptr).close_btn = close_btn;
                if !filter_edit.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        filter_edit,
                        GWLP_WNDPROC,
                        blame_filter_subclass_proc as *const () as isize,
                    );
                    state.prev_filter_proc.set(prev);
                    let cue = wide_null("Filter author, commit, code...");
                    SendMessageW(
                        filter_edit,
                        windows::Win32::UI::Controls::EM_SETCUEBANNER,
                        Some(WPARAM(1)),
                        Some(LPARAM(cue.as_ptr() as isize)),
                    );
                }
                if !copy_btn.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        copy_btn,
                        GWLP_WNDPROC,
                        blame_button_subclass_proc as *const () as isize,
                    );
                    state.prev_copy_proc.set(prev);
                }
                if !close_btn.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        close_btn,
                        GWLP_WNDPROC,
                        blame_button_subclass_proc as *const () as isize,
                    );
                    state.prev_close_proc.set(prev);
                }
                state.recreate_resources();
                apply_dwm_popup_chrome(hwnd, state.dark.get());
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                state.paint(hdc);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            state.layout();
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_DRAWITEM => {
            let dis = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
            state.draw_button(dis);
            LRESULT(1)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut c_void);
            let palette = dialog_palette(state.dark.get());
            unsafe {
                SetTextColor(hdc, palette.text);
                SetBkColor(hdc, palette.raised);
            }
            LRESULT(state.edit_brush.get().0 as isize)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == BLAME_FILTER_CONTROL && code == EN_CHANGE {
                state.rebuild_filter();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            if code == 0 && id == CLOSE_REVIEW_COMMAND as isize {
                state.request_close();
                return LRESULT(0);
            }
            if code == 0 && id == BLAME_COPY_CONTROL {
                state.copied_flash.set(true);
                unsafe {
                    let _ =
                        PostMessageW(Some(state.owner), BLAME_COPY_MESSAGE, WPARAM(0), LPARAM(0));
                    let _ = InvalidateRect(Some(state.copy_btn), None, false);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                state.request_close();
                return LRESULT(0);
            }
            if vk == VK_DOWN.0 {
                let cur = state.selected_visible.get().unwrap_or(0);
                state.select_and_reveal(cur.saturating_add(1));
                return LRESULT(0);
            }
            if vk == VK_UP.0 {
                let cur = state.selected_visible.get().unwrap_or(0);
                state.select_and_reveal(cur.saturating_sub(1));
                return LRESULT(0);
            }
            if vk == VK_NEXT.0 {
                let cap = state.visible_row_capacity();
                let cur = state.selected_visible.get().unwrap_or(0);
                state.select_and_reveal(cur.saturating_add(cap));
                return LRESULT(0);
            }
            if vk == VK_PRIOR.0 {
                let cap = state.visible_row_capacity();
                let cur = state.selected_visible.get().unwrap_or(0);
                state.select_and_reveal(cur.saturating_sub(cap));
                return LRESULT(0);
            }
            if vk == VK_HOME.0 {
                state.select_and_reveal(0);
                return LRESULT(0);
            }
            if vk == VK_END.0 {
                let total = state.filtered_indices.borrow().len();
                if total > 0 {
                    state.select_and_reveal(total - 1);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            mmi.ptMinTrackSize.x = state.px(560.0);
            mmi.ptMinTrackSize.y = state.px(320.0);
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let pt_screen = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let mut wr = RECT::default();
            unsafe {
                let _ = GetWindowRect(hwnd, &mut wr);
            }
            let x = pt_screen.x - wr.left;
            let y = pt_screen.y - wr.top;
            let w = wr.right - wr.left;
            let h = wr.bottom - wr.top;
            let edge = state.px(6.0).max(5);
            let left = x < edge;
            let right = x >= w - edge;
            let top = y < edge;
            let bottom = y >= h - edge;
            if top && left {
                return LRESULT(HTTOPLEFT as isize);
            }
            if top && right {
                return LRESULT(HTTOPRIGHT as isize);
            }
            if bottom && left {
                return LRESULT(HTBOTTOMLEFT as isize);
            }
            if bottom && right {
                return LRESULT(HTBOTTOMRIGHT as isize);
            }
            if left {
                return LRESULT(HTLEFT as isize);
            }
            if right {
                return LRESULT(HTRIGHT as isize);
            }
            if top {
                return LRESULT(HTTOP as isize);
            }
            if bottom {
                return LRESULT(HTBOTTOM as isize);
            }
            let filter_outer = state.filter_frame.get();
            if y < state.px(50.0) && x < filter_outer.left {
                return LRESULT(HTCAPTION as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if !state.tracking_mouse.get() {
                state.tracking_mouse.set(true);
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            let table = state.table_rect.get();
            let new_hover = if pt_in_rect(&table, x, y) {
                let slot = ((y - table.top) / state.row_height()).max(0) as usize;
                let vis = state.scroll_row.get() + slot;
                if vis < state.filtered_indices.borrow().len() {
                    Some(vis)
                } else {
                    None
                }
            } else {
                None
            };
            if state.hovered_visible.replace(new_hover) != new_hover {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse.set(false);
            if state.hovered_visible.replace(None).is_some() {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let table = state.table_rect.get();
            if pt_in_rect(&table, x, y) {
                let slot = ((y - table.top) / state.row_height()).max(0) as usize;
                let vis = state.scroll_row.get() + slot;
                if vis < state.filtered_indices.borrow().len() {
                    state.selected_visible.set(Some(vis));
                    unsafe {
                        let _ = SetFocus(Some(hwnd));
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16 as i16) as i32;
            let lines = if delta > 0 { -3 } else { 3 };
            state.scroll_by(lines);
            LRESULT(0)
        }
        WM_CLOSE => {
            state.request_close();
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                for (child, prev) in [
                    (state.filter_edit, state.prev_filter_proc.replace(0)),
                    (state.copy_btn, state.prev_copy_proc.replace(0)),
                    (state.close_btn, state.prev_close_proc.replace(0)),
                ] {
                    if !child.is_invalid() && prev != 0 {
                        SetWindowLongPtrW(child, GWLP_WNDPROC, prev);
                    }
                }
                for cell in [
                    &state.title_font,
                    &state.body_font,
                    &state.label_font,
                    &state.mono_font,
                    &state.mono_bold_font,
                ] {
                    let old = cell.replace(HFONT::default());
                    if !old.is_invalid() {
                        let _ = DeleteObject(old.into());
                    }
                }
                let old_brush = state.edit_brush.replace(HBRUSH::default());
                if !old_brush.is_invalid() {
                    let _ = DeleteObject(old_brush.into());
                }
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // Free popup state only after all child controls have finished WM_DESTROY/WM_NCDESTROY.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub(crate) struct BlameDialogPopup {
    hwnd: HWND,
}

impl BlameDialogPopup {
    pub(crate) fn create(owner: HWND) -> windows::core::Result<Self> {
        // SAFETY: Registers popup class once and creates hidden resizable WS_POPUP owned by frame.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(blame_dialog_wnd_proc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: BLAME_DIALOG_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let mut create_state = Some(Box::new(BlamePopupState {
                owner,
                hwnd: HWND::default(),
                raw_edit: HWND::default(),
                filter_edit: HWND::default(),
                copy_btn: HWND::default(),
                close_btn: HWND::default(),
                prev_filter_proc: Cell::new(0),
                prev_copy_proc: Cell::new(0),
                prev_close_proc: Cell::new(0),
                raw_text: RefCell::new(String::new()),
                parsed: RefCell::new(ParsedBlame::default()),
                filtered_indices: RefCell::new(Vec::new()),
                scroll_row: Cell::new(0),
                selected_visible: Cell::new(None),
                hovered_visible: Cell::new(None),
                copied_flash: Cell::new(false),
                dark: Cell::new(true),
                dpi: Cell::new(GetDpiForWindow(owner).max(96)),
                tracking_mouse: Cell::new(false),
                filter_frame: Cell::new(RECT::default()),
                table_rect: Cell::new(RECT::default()),
                title_font: Cell::new(HFONT::default()),
                body_font: Cell::new(HFONT::default()),
                label_font: Cell::new(HFONT::default()),
                mono_font: Cell::new(HFONT::default()),
                mono_bold_font: Cell::new(HFONT::default()),
                edit_brush: Cell::new(HBRUSH::default()),
            }));
            // Stack-slot ownership transfer prevents double-free if CreateWindowExW fails after WM_NCCREATE.
            let hwnd = CreateWindowExW(
                Default::default(),
                BLAME_DIALOG_CLASS,
                w!(""),
                WS_POPUP | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                900,
                560,
                Some(owner),
                None,
                Some(instance.into()),
                Some((&mut create_state as *mut Option<Box<BlamePopupState>>).cast::<c_void>()),
            )?;
            Ok(Self { hwnd })
        }
    }

    pub(crate) fn open(&self, dark: bool) -> windows::core::Result<()> {
        if self.hwnd.is_invalid() {
            return Ok(());
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const BlamePopupState;
            if ptr.is_null() {
                return Ok(());
            }
            let state = &*ptr;
            let dpi = GetDpiForWindow(state.owner).max(96);
            let changed = state.dpi.replace(dpi) != dpi || state.dark.replace(dark) != dark;
            state.copied_flash.set(false);
            if changed || state.title_font.get().is_invalid() {
                state.recreate_resources();
            }
            apply_dwm_popup_chrome(self.hwnd, dark);

            let _ = SetWindowTextW(state.filter_edit, w!(""));
            if !IsWindowVisible(self.hwnd).as_bool() {
                let (x, y, w, h) =
                    center_in_owner_work_area(state.owner, state.px(920.0), state.px(560.0));
                SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE)?;
            }
            state.layout();
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetFocus(Some(self.hwnd));
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
        Ok(())
    }

    pub(crate) fn set_text(&self, text: &str) -> windows::core::Result<()> {
        if self.hwnd.is_invalid() {
            return Ok(());
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const BlamePopupState;
            if ptr.is_null() {
                return Ok(());
            }
            let state = &*ptr;
            state.copied_flash.set(false);
            state.raw_text.replace(text.to_owned());
            let parsed = parse_blame_text(text);
            state.parsed.replace(parsed);
            state.rebuild_filter();
            if !state.raw_edit.is_invalid() {
                let wide = wide_null(text);
                SetWindowTextW(state.raw_edit, PCWSTR(wide.as_ptr()))?;
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        Ok(())
    }

    pub(crate) fn raw_text(&self) -> String {
        if self.hwnd.is_invalid() {
            return String::new();
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const BlamePopupState;
            if ptr.is_null() {
                return String::new();
            }
            (*ptr).raw_text.borrow().clone()
        }
    }

    pub(crate) fn set_theme(&self, dark: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const BlamePopupState;
            if ptr.is_null() {
                return;
            }
            let state = &*ptr;
            state.dark.set(dark);
            state.recreate_resources();
            apply_dwm_popup_chrome(self.hwnd, dark);
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    pub(crate) fn hide(&self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Valid owned popup HWND.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub(crate) fn destroy(&self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Valid owned popup HWND.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_blame_text_extracts_header_rows_and_commit_groups() {
        let raw = concat!(
            "Blame new \u{2014} windows/src/window.rs [default]\r\n",
            "1: use std::cell::Cell;\r\n",
            "ab02f6f89d0f113f75516529b9f0c7b53fa2ed42 Marcus Markiewicz <marcus@example.com> 2026-11-28 Persist window placement\r\n",
            "2: use std::rc::Rc;\r\n",
            "ab02f6f89d0f113f75516529b9f0c7b53fa2ed42 Marcus Markiewicz <marcus@example.com> 2026-11-28 Persist window placement\r\n",
            "3: fn draft() {}\r\n",
            "Uncommitted in this source\r\n",
        );
        let parsed = parse_blame_text(raw);
        assert_eq!(parsed.side_label, "new");
        assert_eq!(parsed.file, "windows/src/window.rs");
        assert_eq!(parsed.changelist, "default");
        assert!(parsed.message.is_none());
        assert_eq!(parsed.rows.len(), 3);

        assert_eq!(parsed.rows[0].line, "1");
        assert_eq!(parsed.rows[0].source, "use std::cell::Cell;");
        assert_eq!(parsed.rows[0].short_sha, "ab02f6f");
        assert_eq!(parsed.rows[0].author, "Marcus Markiewicz");
        assert_eq!(parsed.rows[0].email, "marcus@example.com");
        assert_eq!(parsed.rows[0].date, "2026-11-28");
        assert_eq!(parsed.rows[0].summary, "Persist window placement");
        assert!(!parsed.rows[0].same_commit_as_prev);

        assert!(parsed.rows[1].same_commit_as_prev);

        assert!(parsed.rows[2].uncommitted);
        assert_eq!(parsed.rows[2].short_sha, "Local");
        assert!(!parsed.rows[2].same_commit_as_prev);
    }

    #[test]
    fn filter_blame_rows_matches_author_sha_and_code() {
        let raw = concat!(
            "Blame old \u{2014} src/lib.rs [default]\r\n",
            "1: fn alpha() {}\r\n",
            "1111111222222233333334444444555555566666 Alice <a@x.test> 2026-01-01 Init alpha\r\n",
            "2: fn beta() {}\r\n",
            "Uncommitted in this source\r\n",
        );
        let parsed = parse_blame_text(raw);
        assert_eq!(filter_blame_rows(&parsed.rows, ""), vec![0, 1]);
        assert_eq!(filter_blame_rows(&parsed.rows, "alice"), vec![0]);
        assert_eq!(filter_blame_rows(&parsed.rows, "1111111"), vec![0]);
        assert_eq!(filter_blame_rows(&parsed.rows, "beta"), vec![1]);
        assert_eq!(filter_blame_rows(&parsed.rows, "uncommitted"), vec![1]);
    }

    #[test]
    fn blame_dialog_popup_opens_and_syncs_raw_edit() {
        unsafe {
            let instance = GetModuleHandleW(None).expect("module");
            let owner = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("owner"),
                windows::Win32::UI::WindowsAndMessaging::WS_OVERLAPPEDWINDOW,
                100,
                100,
                800,
                600,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .expect("owner");
            let popup = BlameDialogPopup::create(owner).expect("create blame popup");
            popup.set_text("").expect("clear");
            popup.open(true).expect("open");
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(popup.hwnd);
            let sample = concat!(
                "Blame old \u{2014} tracked.txt [default]\r\n",
                "1: before\r\n",
                "1111111222222233333334444444555555566666 Alice <a@x.test> 2026-01-01 Init\r\n",
                "2: \r\n",
                "Uncommitted in this source\r\n",
            );
            popup.set_text(sample).expect("set blame text");
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(popup.hwnd);
            popup.set_theme(false);
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(popup.hwnd);
            assert_eq!(popup.raw_text(), sample);
            #[cfg(feature = "test-probe")]
            {
                let raw_ctrl = windows::Win32::UI::WindowsAndMessaging::GetDlgItem(
                    Some(popup.hwnd),
                    REVIEW_TEXT_CONTROL as i32,
                )
                .expect("raw edit control under test-probe");
                assert_eq!(read_window_text(raw_ctrl), sample);
            }
            #[cfg(not(feature = "test-probe"))]
            {
                assert!(
                    windows::Win32::UI::WindowsAndMessaging::GetDlgItem(
                        Some(popup.hwnd),
                        REVIEW_TEXT_CONTROL as i32,
                    )
                    .is_err(),
                    "default build must not create hidden REVIEW_TEXT_CONTROL edit control"
                );
            }
            popup.hide();
            popup.destroy();
            let _ = DestroyWindow(owner);
        }
    }

    #[test]
    fn action_dialog_popup_paints_all_kinds_in_both_themes() {
        unsafe {
            let instance = GetModuleHandleW(None).expect("module");
            let owner = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("owner"),
                windows::Win32::UI::WindowsAndMessaging::WS_OVERLAPPEDWINDOW,
                100,
                100,
                800,
                600,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .expect("owner");
            let popup = ActionDialogPopup::create(owner).expect("create action popup");
            let kinds = [
                ActionDialogKind::Assign,
                ActionDialogKind::AssignLine,
                ActionDialogKind::Revert,
                ActionDialogKind::RevertChangelist,
                ActionDialogKind::SubmitChangelist,
            ];
            for dark in [true, false] {
                for kind in kinds {
                    let req = ActionDialogRequest {
                        kind,
                        file: "src/lib.rs".to_owned(),
                        changelist: "default".to_owned(),
                        changelist_files: vec!["src/a.rs".to_owned(), "src/b.rs".to_owned()],
                        existing_changelists: vec!["default".to_owned(), "feature-cl".to_owned()],
                        assignable_files: vec![
                            AssignableFileItem {
                                path: "src/lib.rs".to_owned(),
                                changelist: "default".to_owned(),
                            },
                            AssignableFileItem {
                                path: "src/other.rs".to_owned(),
                                changelist: "feature-cl".to_owned(),
                            },
                        ],
                        initial_line: if kind == ActionDialogKind::AssignLine {
                            "12".to_owned()
                        } else {
                            String::new()
                        },
                        dark,
                    };
                    popup.open(req).expect("open action popup");
                    let _ = windows::Win32::Graphics::Gdi::UpdateWindow(popup.hwnd);
                    assert!(popup.is_visible());
                    if kind == ActionDialogKind::Assign {
                        assert_eq!(popup.selected_files(), vec!["src/lib.rs".to_owned()]);
                    }
                    if kind == ActionDialogKind::AssignLine {
                        assert_eq!(popup.line_text(), "12");
                    }
                    if kind.is_changelist() {
                        assert_eq!(popup.input_text(), "src/a.rs; src/b.rs");
                    }
                    popup.set_apply_enabled(false);
                    popup.set_apply_enabled(true);
                }
            }
            popup.hide();
            assert!(!popup.is_visible());
            popup.destroy();
            let _ = DestroyWindow(owner);
        }
    }

    #[test]
    fn action_dialog_dropdown_picks_existing_cl_and_toggles_multiple_files() {
        unsafe {
            let instance = GetModuleHandleW(None).expect("module");
            let owner = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("owner"),
                windows::Win32::UI::WindowsAndMessaging::WS_OVERLAPPEDWINDOW,
                100,
                100,
                800,
                600,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .expect("owner");
            let popup = ActionDialogPopup::create(owner).expect("create action popup");
            popup
                .open(ActionDialogRequest {
                    kind: ActionDialogKind::Assign,
                    file: "src/a.rs".to_owned(),
                    changelist: "default".to_owned(),
                    changelist_files: vec!["src/a.rs".to_owned()],
                    existing_changelists: vec![
                        "default".to_owned(),
                        "alpha-cl".to_owned(),
                        "empty-cl".to_owned(),
                    ],
                    assignable_files: vec![
                        AssignableFileItem {
                            path: "src/a.rs".to_owned(),
                            changelist: "default".to_owned(),
                        },
                        AssignableFileItem {
                            path: "src/b.rs".to_owned(),
                            changelist: "default".to_owned(),
                        },
                        AssignableFileItem {
                            path: "src/c.rs".to_owned(),
                            changelist: "alpha-cl".to_owned(),
                        },
                    ],
                    initial_line: String::new(),
                    dark: true,
                })
                .expect("open assign popup");
            let state = &*(GetWindowLongPtrW(popup.hwnd, GWLP_USERDATA) as *const ActionPopupState);

            // Open dropdown via chevron click and pick "empty-cl".
            let btn = state.dropdown_btn_rect.get();
            let click_btn = LPARAM(
                (((btn.left + btn.right) / 2) as u16 as u32
                    | ((((btn.top + btn.bottom) / 2) as u16 as u32) << 16))
                    as isize,
            );
            SendMessageW(popup.hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(click_btn));
            assert!(state.dropdown_open.get());
            let dd = state.dropdown_hwnd.get();
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(dd);
            assert!(IsWindowVisible(dd).as_bool());
            let entries = state.dropdown_entries();
            assert_eq!(entries.len(), 3);
            assert_eq!(entries[2].name, "empty-cl");
            state.pick_dropdown_entry(2);
            assert!(!state.dropdown_open.get());
            assert_eq!(popup.input_text(), "empty-cl");

            // Typing a brand-new CL name appends a "+ Create" entry in the dropdown.
            let new_name = wide_null("brand-new-cl");
            SetWindowTextW(state.input, PCWSTR(new_name.as_ptr())).expect("type new cl");
            state.open_dropdown(true);
            let typed_entries = state.dropdown_entries();
            assert_eq!(typed_entries.len(), 1);
            assert!(typed_entries[0].is_create);
            assert_eq!(typed_entries[0].name, "brand-new-cl");
            state.close_dropdown();

            // Click "Select all" -> all 3 files checked; "Clear" -> 0 files checked and apply disabled.
            let all = state.select_all_rect.get();
            let click_all = LPARAM(
                (((all.left + all.right) / 2) as u16 as u32
                    | ((((all.top + all.bottom) / 2) as u16 as u32) << 16))
                    as isize,
            );
            SendMessageW(popup.hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(click_all));
            assert_eq!(
                popup.selected_files(),
                vec![
                    "src/a.rs".to_owned(),
                    "src/b.rs".to_owned(),
                    "src/c.rs".to_owned()
                ]
            );
            assert!(IsWindowEnabled(state.apply).as_bool());

            let clear = state.select_none_rect.get();
            let click_clear = LPARAM(
                (((clear.left + clear.right) / 2) as u16 as u32
                    | ((((clear.top + clear.bottom) / 2) as u16 as u32) << 16))
                    as isize,
            );
            SendMessageW(
                popup.hwnd,
                WM_LBUTTONDOWN,
                Some(WPARAM(0)),
                Some(click_clear),
            );
            assert!(popup.selected_files().is_empty());
            assert!(!IsWindowEnabled(state.apply).as_bool());

            // Click row 1 ("src/b.rs") and row 2 ("src/c.rs") -> 2 files checked and apply re-enabled.
            let list = state.file_list_rect.get();
            let row_h = state.px(28.0).max(22);
            for row_idx in [1i32, 2i32] {
                let y = list.top + state.px(4.0) + row_idx * row_h + row_h / 2;
                let x = list.left + state.px(20.0);
                let pt = LPARAM((x as u16 as u32 | ((y as u16 as u32) << 16)) as isize);
                SendMessageW(popup.hwnd, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(pt));
            }
            assert_eq!(
                popup.selected_files(),
                vec!["src/b.rs".to_owned(), "src/c.rs".to_owned()]
            );
            assert!(IsWindowEnabled(state.apply).as_bool());

            popup.hide();
            popup.destroy();
            let _ = DestroyWindow(owner);
        }
    }
}
