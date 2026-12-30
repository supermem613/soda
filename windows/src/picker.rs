use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use soda_ui_contract::{NativeSourceEntry, SIDEQUEST_REVIEW_DETAIL};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontIndirectW, DeleteObject, DrawTextW, EndPaint, FillRect, GetMonitorInfoW,
    GetStockObject, InvalidateRect, MonitorFromWindow, RoundRect, SelectObject, SetBkColor,
    SetBkMode, SetDCBrushColor, SetDCPenColor, SetTextColor, DC_BRUSH, DC_PEN, DT_END_ELLIPSIS,
    DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, LoadCursorW,
    MoveWindow, PostMessageW, RegisterClassW, SendMessageW, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, CREATESTRUCTW, CS_DROPSHADOW, CW_USEDEFAULT, EN_CHANGE,
    ES_AUTOHSCROLL, GWLP_USERDATA, GWLP_WNDPROC, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SW_HIDE,
    SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_PAINT,
    WM_SETFONT, WM_USER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_POPUP, WS_TABSTOP, WS_VISIBLE,
};

pub(crate) const PICKER_SELECT_MESSAGE: u32 = WM_USER + 21;
const PICKER_SEARCH_ID: usize = 9001;
const PICKER_CLASS_NAME: PCWSTR = w!("SodaNativeSourcePickerPopup");

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PickerDisplayItem {
    Header(&'static str),
    Entry {
        source_index: usize,
        title: String,
        subtitle: String,
        is_working: bool,
        selected: bool,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PickerPalette {
    pub background: COLORREF,
    pub surface: COLORREF,
    pub raised: COLORREF,
    pub selected: COLORREF,
    pub border: COLORREF,
    pub foreground: COLORREF,
    pub muted: COLORREF,
    pub accent: COLORREF,
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | ((g as u32) << 8) | ((b as u32) << 16))
}

pub(crate) fn picker_palette(dark: bool) -> PickerPalette {
    if dark {
        PickerPalette {
            background: rgb(15, 19, 26),
            surface: rgb(22, 27, 36),
            raised: rgb(31, 38, 50),
            selected: rgb(33, 52, 82),
            border: rgb(52, 62, 79),
            foreground: rgb(232, 238, 248),
            muted: rgb(146, 158, 178),
            accent: rgb(106, 169, 255),
        }
    } else {
        PickerPalette {
            background: rgb(255, 255, 255),
            surface: rgb(246, 248, 250),
            raised: rgb(235, 240, 246),
            selected: rgb(219, 234, 254),
            border: rgb(208, 215, 222),
            foreground: rgb(31, 35, 40),
            muted: rgb(101, 109, 118),
            accent: rgb(9, 105, 218),
        }
    }
}

fn is_working_entry(entry: &NativeSourceEntry) -> bool {
    entry.id.eq_ignore_ascii_case("working")
        || entry.id.eq_ignore_ascii_case("working-set")
        || entry.id.starts_with("cl:")
}

pub(crate) fn entry_title_and_subtitle(entry: &NativeSourceEntry) -> (String, String) {
    let title = entry.label.trim().to_owned();
    let mut meta = Vec::new();
    if entry.id.eq_ignore_ascii_case("working") || entry.id.eq_ignore_ascii_case("working-set") {
        meta.push("Working tree".to_owned());
    } else if entry.id.starts_with("sidequest:") {
        meta.push(SIDEQUEST_REVIEW_DETAIL.to_owned());
    } else if let Some(cl) = entry.id.strip_prefix("cl:") {
        meta.push(format!("CL {cl}"));
    } else {
        let short = entry.id.chars().take(8).collect::<String>();
        if !short.is_empty() && !title.starts_with(&short) {
            meta.push(short);
        }
    }
    if let Some(author) = entry
        .author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        meta.push(author.to_owned());
    }
    if let Some(date) = entry
        .date
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        meta.push(date.to_owned());
    }
    let subtitle = if meta.is_empty() {
        entry.id.clone()
    } else {
        meta.join(" · ")
    };
    (title, subtitle)
}

pub(crate) fn trigger_button_text(
    entries: &[NativeSourceEntry],
    selected_index: Option<usize>,
) -> (String, String) {
    let Some(entry) = selected_index.and_then(|idx| entries.get(idx)) else {
        return ("Select change…".to_owned(), String::new());
    };
    let (title, _subtitle) = entry_title_and_subtitle(entry);
    let badge = if entry.id.eq_ignore_ascii_case("working")
        || entry.id.eq_ignore_ascii_case("working-set")
    {
        "Working".to_owned()
    } else if entry.id.starts_with("sidequest:") {
        "Sidequest".to_owned()
    } else if let Some(cl) = entry.id.strip_prefix("cl:") {
        format!("CL {cl}")
    } else {
        entry.id.chars().take(7).collect()
    };
    (title, badge)
}

pub(crate) fn build_picker_items(
    entries: &[NativeSourceEntry],
    selected_index: Option<usize>,
    query: &str,
) -> Vec<PickerDisplayItem> {
    let needle = query.trim().to_ascii_lowercase();
    let matches_query = |entry: &NativeSourceEntry, title: &str, subtitle: &str| {
        if needle.is_empty() {
            return true;
        }
        title.to_ascii_lowercase().contains(&needle)
            || subtitle.to_ascii_lowercase().contains(&needle)
            || entry.id.to_ascii_lowercase().contains(&needle)
            || entry.label.to_ascii_lowercase().contains(&needle)
    };

    let mut working = Vec::new();
    let mut sidequests = Vec::new();
    let mut history = Vec::new();

    for (index, entry) in entries.iter().enumerate() {
        let (title, subtitle) = entry_title_and_subtitle(entry);
        if !matches_query(entry, &title, &subtitle) {
            continue;
        }
        let is_working = is_working_entry(entry);
        let item = PickerDisplayItem::Entry {
            source_index: index,
            title,
            subtitle,
            is_working,
            selected: selected_index == Some(index),
        };
        if is_working {
            working.push(item);
        } else if entry.id.starts_with("sidequest:") {
            sidequests.push(item);
        } else {
            history.push(item);
        }
    }

    let mut items = Vec::new();
    for (heading, group) in [
        ("WORKING CHANGES", working),
        ("SIDEQUESTS", sidequests),
        ("HISTORY", history),
    ] {
        if !group.is_empty() {
            items.push(PickerDisplayItem::Header(heading));
            items.extend(group);
        }
    }
    items
}

pub(crate) struct TriggerButtonDraw<'a> {
    pub title: &'a str,
    pub badge: &'a str,
    pub hot: bool,
    pub open: bool,
    pub dark: bool,
    pub font: HFONT,
    pub dpi: u32,
}

/// Custom-draws the source picker trigger button inside the left sidebar header.
pub(crate) unsafe fn draw_trigger_button(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rect: &RECT,
    spec: &TriggerButtonDraw<'_>,
) {
    let TriggerButtonDraw {
        title,
        badge,
        hot,
        open,
        dark,
        font,
        dpi,
    } = *spec;
    let palette = picker_palette(dark);
    let scale = (dpi as f32 / 96.0).max(1.0);
    // SAFETY: Caller passes a valid owner-draw HDC and rectangle.
    unsafe {
        let bg = if open {
            palette.selected
        } else if hot {
            palette.raised
        } else {
            palette.surface
        };
        let border = if open || hot {
            palette.accent
        } else {
            palette.border
        };
        let prev_brush = SelectObject(hdc, GetStockObject(DC_BRUSH));
        let prev_pen = SelectObject(hdc, GetStockObject(DC_PEN));
        SetDCBrushColor(hdc, bg);
        SetDCPenColor(hdc, border);
        let radius = (5.0 * scale).round() as i32;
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

        let prev_font = SelectObject(hdc, font.into());
        SetBkMode(hdc, TRANSPARENT);
        let pad_x = (8.0 * scale).round() as i32;
        let chevron_w = (16.0 * scale).round() as i32;

        // Draw subtle right chevron.
        SetTextColor(hdc, palette.muted);
        let mut chev_rect = RECT {
            left: (rect.right - chevron_w - pad_x / 2).max(rect.left),
            top: rect.top,
            right: rect.right - pad_x / 2,
            bottom: rect.bottom,
        };
        let mut chev: Vec<u16> = "▾".encode_utf16().collect();
        DrawTextW(
            hdc,
            &mut chev,
            &mut chev_rect,
            DT_SINGLELINE | DT_VCENTER | DT_LEFT,
        );

        let mut text_left = rect.left + pad_x;
        let text_right = (chev_rect.left - (4.0 * scale).round() as i32).max(text_left);

        // Draw compact monospace-style badge on the left when room permits.
        if !badge.is_empty() && text_right - text_left > (110.0 * scale).round() as i32 {
            let badge_w = ((badge.chars().count() as f32 * 6.5 + 12.0) * scale)
                .round()
                .min((88.0 * scale).round()) as i32;
            let badge_rect = RECT {
                left: text_left,
                top: rect.top + (4.0 * scale).round() as i32,
                right: (text_left + badge_w).min(text_right),
                bottom: rect.bottom - (4.0 * scale).round() as i32,
            };
            let prev_b = SelectObject(hdc, GetStockObject(DC_BRUSH));
            let prev_p = SelectObject(hdc, GetStockObject(DC_PEN));
            SetDCBrushColor(hdc, palette.raised);
            SetDCPenColor(hdc, palette.border);
            let _ = RoundRect(
                hdc,
                badge_rect.left,
                badge_rect.top,
                badge_rect.right,
                badge_rect.bottom,
                (3.0 * scale).round() as i32,
                (3.0 * scale).round() as i32,
            );
            SelectObject(hdc, prev_b);
            SelectObject(hdc, prev_p);

            SetTextColor(hdc, palette.accent);
            let mut b_text_rect = RECT {
                left: badge_rect.left + (4.0 * scale).round() as i32,
                right: badge_rect.right - (4.0 * scale).round() as i32,
                ..badge_rect
            };
            let mut b_wide: Vec<u16> = badge.encode_utf16().collect();
            DrawTextW(
                hdc,
                &mut b_wide,
                &mut b_text_rect,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            text_left = badge_rect.right + (6.0 * scale).round() as i32;
        }

        SetTextColor(hdc, palette.foreground);
        let mut title_rect = RECT {
            left: text_left,
            top: rect.top,
            right: text_right,
            bottom: rect.bottom,
        };
        let mut t_wide: Vec<u16> = title.encode_utf16().collect();
        DrawTextW(
            hdc,
            &mut t_wide,
            &mut title_rect,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(hdc, prev_font);
    }
}

struct PopupState {
    owner: HWND,
    hwnd: HWND,
    search_edit: Cell<HWND>,
    prev_edit_proc: Cell<isize>,
    entries: RefCell<Vec<NativeSourceEntry>>,
    selected_source: Cell<Option<usize>>,
    items: RefCell<Vec<PickerDisplayItem>>,
    highlighted_item: Cell<Option<usize>>,
    scroll_y: Cell<i32>,
    dark: Cell<bool>,
    dpi: Cell<u32>,
    title_font: Cell<HFONT>,
    meta_font: Cell<HFONT>,
    header_font: Cell<HFONT>,
    tracking_mouse: Cell<bool>,
}

impl PopupState {
    fn scale(&self) -> f32 {
        (self.dpi.get() as f32 / 96.0).max(1.0)
    }

    fn search_area_height(&self) -> i32 {
        (44.0 * self.scale()).round() as i32
    }

    fn item_height(&self, item: &PickerDisplayItem) -> i32 {
        match item {
            PickerDisplayItem::Header(_) => (24.0 * self.scale()).round() as i32,
            PickerDisplayItem::Entry { .. } => (46.0 * self.scale()).round() as i32,
        }
    }

    fn rebuild_items(&self, query: &str) {
        let entries = self.entries.borrow();
        let items = build_picker_items(&entries, self.selected_source.get(), query);
        let default_highlight = items
            .iter()
            .position(|item| matches!(item, PickerDisplayItem::Entry { selected: true, .. }))
            .or_else(|| {
                items
                    .iter()
                    .position(|item| matches!(item, PickerDisplayItem::Entry { .. }))
            });
        self.items.replace(items);
        self.highlighted_item.set(default_highlight);
        self.scroll_y.set(0);
    }

    fn total_list_height(&self) -> i32 {
        self.items
            .borrow()
            .iter()
            .map(|item| self.item_height(item))
            .sum::<i32>()
            + (8.0 * self.scale()).round() as i32
    }

    fn max_scroll(&self, client_height: i32) -> i32 {
        let list_viewport = (client_height - self.search_area_height()).max(1);
        (self.total_list_height() - list_viewport).max(0)
    }

    fn hit_test_item(&self, y_client: i32) -> Option<usize> {
        let top = self.search_area_height();
        if y_client < top {
            return None;
        }
        let mut cursor_y = top - self.scroll_y.get() + (4.0 * self.scale()).round() as i32;
        for (idx, item) in self.items.borrow().iter().enumerate() {
            let h = self.item_height(item);
            if y_client >= cursor_y && y_client < cursor_y + h {
                return matches!(item, PickerDisplayItem::Entry { .. }).then_some(idx);
            }
            cursor_y += h;
        }
        None
    }

    fn move_highlight(&self, delta: isize) {
        let items = self.items.borrow();
        let entry_indices: Vec<usize> = items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| matches!(it, PickerDisplayItem::Entry { .. }).then_some(i))
            .collect();
        if entry_indices.is_empty() {
            return;
        }
        let next = match self
            .highlighted_item
            .get()
            .and_then(|cur| entry_indices.iter().position(|&idx| idx == cur))
        {
            Some(pos) => {
                let len = entry_indices.len() as isize;
                let target = (pos as isize + delta).clamp(0, len - 1) as usize;
                entry_indices[target]
            }
            None => entry_indices[0],
        };
        self.highlighted_item.set(Some(next));

        // Keep highlighted row inside viewport.
        let mut y = (4.0 * self.scale()).round() as i32;
        let mut item_top = 0;
        let mut item_h = 0;
        for (i, item) in items.iter().enumerate() {
            let h = self.item_height(item);
            if i == next {
                item_top = y;
                item_h = h;
                break;
            }
            y += h;
        }
        let mut client = RECT::default();
        // SAFETY: Valid owned popup HWND.
        if unsafe { GetClientRect(self.hwnd, &mut client) }.is_ok() {
            let viewport = (client.bottom - self.search_area_height()).max(1);
            let mut scroll = self.scroll_y.get();
            if item_top < scroll {
                scroll = item_top;
            } else if item_top + item_h > scroll + viewport {
                scroll = item_top + item_h - viewport;
            }
            self.scroll_y
                .set(scroll.clamp(0, self.max_scroll(client.bottom)));
        }
        // SAFETY: Valid owned popup HWND.
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn confirm_highlighted(&self) {
        let selected_source = self.highlighted_item.get().and_then(|idx| {
            self.items.borrow().get(idx).and_then(|item| match item {
                PickerDisplayItem::Entry { source_index, .. } => Some(*source_index),
                PickerDisplayItem::Header(_) => None,
            })
        });
        // SAFETY: Hide popup before posting selection back to owner frame.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            if let Some(source_index) = selected_source {
                let _ = PostMessageW(
                    Some(self.owner),
                    PICKER_SELECT_MESSAGE,
                    WPARAM(source_index),
                    LPARAM(0),
                );
            }
        }
    }

    fn recreate_fonts(&self) {
        let dpi = self.dpi.get().max(96) as i32;
        // SAFETY: GDI font creation and deletion for owned popup.
        unsafe {
            for cell in [&self.title_font, &self.meta_font, &self.header_font] {
                let old = cell.replace(HFONT::default());
                if !old.is_invalid() {
                    let _ = DeleteObject(old.into());
                }
            }
            let make_font = |pt: i32, weight: i32, face: &str| {
                let mut lf = windows::Win32::Graphics::Gdi::LOGFONTW {
                    lfHeight: -((pt * dpi + 36) / 72),
                    lfWeight: weight,
                    ..Default::default()
                };
                for (dst, src) in lf.lfFaceName.iter_mut().zip(face.encode_utf16()) {
                    *dst = src;
                }
                CreateFontIndirectW(&lf)
            };
            let title = make_font(10, 600, "Segoe UI");
            let meta = make_font(9, 400, "Consolas");
            let header = make_font(8, 700, "Segoe UI");
            self.title_font.set(title);
            self.meta_font.set(meta);
            self.header_font.set(header);
            let search_edit = self.search_edit.get();
            if !search_edit.is_invalid() && !title.is_invalid() {
                SendMessageW(
                    search_edit,
                    WM_SETFONT,
                    Some(WPARAM(title.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
    }
}

pub(crate) struct SourcePickerPopup {
    hwnd: HWND,
}

impl SourcePickerPopup {
    pub(crate) fn create(owner: HWND) -> windows::core::Result<Self> {
        // SAFETY: Registers popup class once per process and creates hidden WS_POPUP owned by frame.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(popup_wnd_proc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: PICKER_CLASS_NAME,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let mut create_state = Some(Box::new(PopupState {
                owner,
                hwnd: HWND::default(),
                search_edit: Cell::new(HWND::default()),
                prev_edit_proc: Cell::new(0),
                entries: RefCell::new(Vec::new()),
                selected_source: Cell::new(None),
                items: RefCell::new(Vec::new()),
                highlighted_item: Cell::new(None),
                scroll_y: Cell::new(0),
                dark: Cell::new(true),
                dpi: Cell::new(GetDpiForWindow(owner).max(96)),
                title_font: Cell::new(HFONT::default()),
                meta_font: Cell::new(HFONT::default()),
                header_font: Cell::new(HFONT::default()),
                tracking_mouse: Cell::new(false),
            }));
            // Transfer ownership via stack slot so WM_NCCREATE takes the Box exactly once;
            // if CreateWindowExW fails after WM_NCCREATE, WM_NCDESTROY frees it and the
            // empty slot drops without double-freeing.
            let hwnd = CreateWindowExW(
                Default::default(),
                PICKER_CLASS_NAME,
                w!(""),
                WS_POPUP | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                380,
                360,
                Some(owner),
                None,
                Some(instance.into()),
                Some((&mut create_state as *mut Option<Box<PopupState>>).cast::<c_void>()),
            )?;
            Ok(Self { hwnd })
        }
    }

    pub(crate) fn is_visible(&self) -> bool {
        // SAFETY: Read-only Win32 visibility check on owned popup.
        unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(self.hwnd).as_bool() }
    }

    pub(crate) fn hide(&self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Valid owned popup HWND.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub(crate) fn open_below(
        &self,
        anchor: HWND,
        entries: &[NativeSourceEntry],
        selected: Option<usize>,
        dark: bool,
    ) -> windows::core::Result<()> {
        // SAFETY: Valid owned popup and anchor HWNDs on the UI STA thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const PopupState;
            if ptr.is_null() {
                return Ok(());
            }
            let state = &*ptr;
            let dpi = GetDpiForWindow(anchor).max(96);
            let dpi_changed = state.dpi.replace(dpi) != dpi;
            state.dark.set(dark);
            state.entries.replace(entries.to_vec());
            state.selected_source.set(selected);
            if dpi_changed || state.title_font.get().is_invalid() {
                state.recreate_fonts();
            }
            let search_edit = state.search_edit.get();
            let _ = SetWindowTextW(search_edit, w!(""));
            state.rebuild_items("");

            let mut anchor_rect = RECT::default();
            GetWindowRect(anchor, &mut anchor_rect)?;
            let mut monitor = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(
                MonitorFromWindow(anchor, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            );
            let scale = state.scale();
            let width = ((anchor_rect.right - anchor_rect.left)
                .max((400.0 * scale).round() as i32))
            .min((monitor.rcWork.right - monitor.rcWork.left - 16).max(260));
            let desired_height = state.search_area_height()
                + state.total_list_height()
                + (8.0 * scale).round() as i32;
            let max_height = ((440.0 * scale).round() as i32)
                .min((monitor.rcWork.bottom - anchor_rect.bottom - 12).max(220));
            let height = desired_height.clamp((110.0 * scale).round() as i32, max_height);

            let mut left = anchor_rect.left;
            if left + width > monitor.rcWork.right - 8 {
                left = (monitor.rcWork.right - width - 8).max(monitor.rcWork.left + 8);
            }
            let mut top = anchor_rect.bottom + (4.0 * scale).round() as i32;
            if top + height > monitor.rcWork.bottom - 8 {
                top = (anchor_rect.top - height - (4.0 * scale).round() as i32)
                    .max(monitor.rcWork.top + 8);
            }

            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                left,
                top,
                width,
                height,
                SWP_NOACTIVATE,
            );
            let pad = (10.0 * scale).round() as i32;
            let edit_h = (26.0 * scale).round() as i32;
            let _ = MoveWindow(
                search_edit,
                pad,
                (state.search_area_height() - edit_h) / 2,
                (width - pad * 2).max(40),
                edit_h,
                true,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = InvalidateRect(Some(self.hwnd), None, true);
            let _ = SetFocus(Some(search_edit));
            Ok(())
        }
    }
}

impl Drop for SourcePickerPopup {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Destroy owned popup HWND on drop.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn search_edit_subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Subclass proc forwards messages to original EDIT proc after intercepting navigation keys.
    unsafe {
        let popup = windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd).unwrap_or_default();
        let ptr = GetWindowLongPtrW(popup, GWLP_USERDATA) as *const PopupState;
        if !ptr.is_null() {
            let state = &*ptr;
            if message == WM_KEYDOWN {
                let vk = wparam.0 as u16;
                if vk == VK_DOWN.0 {
                    state.move_highlight(1);
                    return LRESULT(0);
                } else if vk == VK_UP.0 {
                    state.move_highlight(-1);
                    return LRESULT(0);
                } else if vk == VK_RETURN.0 {
                    state.confirm_highlighted();
                    return LRESULT(0);
                } else if vk == VK_ESCAPE.0 {
                    let _ = ShowWindow(popup, SW_HIDE);
                    let _ = SetFocus(Some(state.owner));
                    return LRESULT(0);
                }
            }
            let prev = state.prev_edit_proc.get();
            if prev != 0 {
                let proc: windows::Win32::UI::WindowsAndMessaging::WNDPROC =
                    std::mem::transmute(prev);
                return CallWindowProcW(proc, hwnd, message, wparam, lparam);
            }
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Standard Win32 popup window procedure bound to PopupState stored in GWLP_USERDATA.
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            let slot = create.lpCreateParams as *mut Option<Box<PopupState>>;
            if !slot.is_null() {
                if let Some(mut state) = (*slot).take() {
                    state.hwnd = hwnd;
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
                }
            }
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }

        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PopupState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        // Use a shared reference across reentrant Win32 calls; all interior fields use Cell/RefCell.
        let state = &*ptr;

        match message {
            WM_CREATE => {
                if let Ok(instance) = GetModuleHandleW(None) {
                    if let Ok(edit) = CreateWindowExW(
                        Default::default(),
                        w!("EDIT"),
                        w!(""),
                        WS_CHILD
                            | WS_VISIBLE
                            | WS_TABSTOP
                            | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                                ES_AUTOHSCROLL as u32,
                            ),
                        10,
                        8,
                        360,
                        26,
                        Some(hwnd),
                        Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                            PICKER_SEARCH_ID as *mut c_void,
                        )),
                        Some(instance.into()),
                        None,
                    ) {
                        state.search_edit.set(edit);
                        let cue: Vec<u16> = "Find a CL, sidequest, or commit…"
                            .encode_utf16()
                            .chain([0])
                            .collect();
                        const EM_SETCUEBANNER: u32 = 0x1501;
                        SendMessageW(
                            edit,
                            EM_SETCUEBANNER,
                            Some(WPARAM(1)),
                            Some(LPARAM(cue.as_ptr() as isize)),
                        );
                        let prev = SetWindowLongPtrW(
                            edit,
                            GWLP_WNDPROC,
                            search_edit_subclass_proc as *const () as isize,
                        );
                        state.prev_edit_proc.set(prev);
                        state.recreate_fonts();
                    }
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xffff) as u32 == WA_INACTIVE {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_CTLCOLOREDIT => {
                let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut c_void);
                let palette = picker_palette(state.dark.get());
                SetTextColor(hdc, palette.foreground);
                SetBkColor(hdc, palette.raised);
                SetDCBrushColor(hdc, palette.raised);
                LRESULT(GetStockObject(DC_BRUSH).0 as isize)
            }
            WM_COMMAND
                if (wparam.0 & 0xffff) == PICKER_SEARCH_ID
                    && ((wparam.0 >> 16) as u32) == EN_CHANGE =>
            {
                let search_edit = state.search_edit.get();
                let len = GetWindowTextLengthW(search_edit).max(0) as usize;
                let mut buf = vec![0u16; len + 1];
                let copied = GetWindowTextW(search_edit, &mut buf).max(0) as usize;
                let query = String::from_utf16_lossy(&buf[..copied]);
                state.rebuild_items(&query);
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if !state.tracking_mouse.replace(true) {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
                let y = ((lparam.0 >> 16) as u16 as i16) as i32;
                let hit = state.hit_test_item(y);
                if hit.is_some() && state.highlighted_item.get() != hit {
                    state.highlighted_item.set(hit);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                state.tracking_mouse.set(false);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let y = ((lparam.0 >> 16) as u16 as i16) as i32;
                if let Some(idx) = state.hit_test_item(y) {
                    state.highlighted_item.set(Some(idx));
                    state.confirm_highlighted();
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as u16 as i16) as i32;
                let step = (46.0 * state.scale()).round() as i32;
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                let next = (state.scroll_y.get() - (delta * step) / 120)
                    .clamp(0, state.max_scroll(client.bottom));
                if next != state.scroll_y.get() {
                    state.scroll_y.set(next);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    let _ = SetFocus(Some(state.owner));
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                paint_popup(hdc, &client, state);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_NCDESTROY => {
                for cell in [&state.title_font, &state.meta_font, &state.header_font] {
                    let old = cell.replace(HFONT::default());
                    if !old.is_invalid() {
                        let _ = DeleteObject(old.into());
                    }
                }
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

unsafe fn paint_popup(hdc: windows::Win32::Graphics::Gdi::HDC, client: &RECT, state: &PopupState) {
    let palette = picker_palette(state.dark.get());
    let scale = state.scale();
    // SAFETY: Valid PAINTSTRUCT HDC inside WM_PAINT.
    unsafe {
        let fill_rect = |rect: &RECT, color: COLORREF| {
            SetDCBrushColor(hdc, color);
            let _ = FillRect(
                hdc,
                rect,
                windows::Win32::Graphics::Gdi::HBRUSH(GetStockObject(DC_BRUSH).0),
            );
        };

        fill_rect(client, palette.background);
        let search_bottom = state.search_area_height();
        fill_rect(
            &RECT {
                left: client.left,
                top: client.top,
                right: client.right,
                bottom: search_bottom,
            },
            palette.surface,
        );
        // Rounded search input outline.
        let pad = (8.0 * scale).round() as i32;
        let search_box = RECT {
            left: client.left + pad,
            top: client.top + (7.0 * scale).round() as i32,
            right: client.right - pad,
            bottom: search_bottom - (7.0 * scale).round() as i32,
        };
        let pb = SelectObject(hdc, GetStockObject(DC_BRUSH));
        let pp = SelectObject(hdc, GetStockObject(DC_PEN));
        SetDCBrushColor(hdc, palette.raised);
        SetDCPenColor(hdc, palette.border);
        let _ = RoundRect(
            hdc,
            search_box.left,
            search_box.top,
            search_box.right,
            search_box.bottom,
            (5.0 * scale).round() as i32,
            (5.0 * scale).round() as i32,
        );
        SelectObject(hdc, pb);
        SelectObject(hdc, pp);

        // Separator line under search header.
        fill_rect(
            &RECT {
                left: client.left,
                top: search_bottom - 1,
                right: client.right,
                bottom: search_bottom,
            },
            palette.border,
        );

        let saved = windows::Win32::Graphics::Gdi::SaveDC(hdc);
        windows::Win32::Graphics::Gdi::IntersectClipRect(
            hdc,
            client.left + 1,
            search_bottom,
            client.right - 1,
            client.bottom - 1,
        );
        SetBkMode(hdc, TRANSPARENT);

        let items = state.items.borrow();
        let highlighted = state.highlighted_item.get();
        let mut y = search_bottom - state.scroll_y.get() + (4.0 * scale).round() as i32;
        let inset_x = (12.0 * scale).round() as i32;

        if items.is_empty() {
            let prev = SelectObject(hdc, state.meta_font.get().into());
            SetTextColor(hdc, palette.muted);
            let mut empty_rect = RECT {
                left: client.left + inset_x,
                top: search_bottom + (12.0 * scale).round() as i32,
                right: client.right - inset_x,
                bottom: search_bottom + (36.0 * scale).round() as i32,
            };
            let mut msg: Vec<u16> = "No matching sources".encode_utf16().collect();
            DrawTextW(
                hdc,
                &mut msg,
                &mut empty_rect,
                DT_SINGLELINE | DT_LEFT | DT_NOPREFIX,
            );
            SelectObject(hdc, prev);
        } else {
            for (idx, item) in items.iter().enumerate() {
                let h = state.item_height(item);
                let row_rect = RECT {
                    left: client.left + 1,
                    top: y,
                    right: client.right - 1,
                    bottom: y + h,
                };
                if row_rect.bottom >= search_bottom && row_rect.top <= client.bottom {
                    match item {
                        PickerDisplayItem::Header(label) => {
                            let prev = SelectObject(hdc, state.header_font.get().into());
                            SetTextColor(hdc, palette.muted);
                            let mut r = RECT {
                                left: row_rect.left + inset_x,
                                top: row_rect.top + (4.0 * scale).round() as i32,
                                right: row_rect.right - inset_x,
                                bottom: row_rect.bottom,
                            };
                            let mut wide: Vec<u16> = label.encode_utf16().collect();
                            DrawTextW(hdc, &mut wide, &mut r, DT_SINGLELINE | DT_VCENTER | DT_LEFT);
                            SelectObject(hdc, prev);
                        }
                        PickerDisplayItem::Entry {
                            title,
                            subtitle,
                            selected,
                            ..
                        } => {
                            let is_hot = highlighted == Some(idx);
                            if *selected || is_hot {
                                let pill = RECT {
                                    left: row_rect.left + (5.0 * scale).round() as i32,
                                    top: row_rect.top + (2.0 * scale).round() as i32,
                                    right: row_rect.right - (5.0 * scale).round() as i32,
                                    bottom: row_rect.bottom - (2.0 * scale).round() as i32,
                                };
                                let fill = if *selected {
                                    palette.selected
                                } else {
                                    palette.raised
                                };
                                let pb2 = SelectObject(hdc, GetStockObject(DC_BRUSH));
                                let pp2 = SelectObject(hdc, GetStockObject(DC_PEN));
                                SetDCBrushColor(hdc, fill);
                                SetDCPenColor(hdc, if *selected { palette.accent } else { fill });
                                let _ = RoundRect(
                                    hdc,
                                    pill.left,
                                    pill.top,
                                    pill.right,
                                    pill.bottom,
                                    (5.0 * scale).round() as i32,
                                    (5.0 * scale).round() as i32,
                                );
                                SelectObject(hdc, pb2);
                                SelectObject(hdc, pp2);
                            }

                            // Active indicator bar on left.
                            if *selected {
                                fill_rect(
                                    &RECT {
                                        left: row_rect.left + (6.0 * scale).round() as i32,
                                        top: row_rect.top + (8.0 * scale).round() as i32,
                                        right: row_rect.left + (9.0 * scale).round() as i32,
                                        bottom: row_rect.bottom - (8.0 * scale).round() as i32,
                                    },
                                    palette.accent,
                                );
                            }

                            let text_left = row_rect.left + inset_x + (4.0 * scale).round() as i32;
                            let text_right = row_rect.right - inset_x;
                            let mid = row_rect.top + (24.0 * scale).round() as i32;

                            // Row 1: Primary title.
                            let prev = SelectObject(hdc, state.title_font.get().into());
                            SetTextColor(hdc, palette.foreground);
                            let mut r1 = RECT {
                                left: text_left,
                                top: row_rect.top + (4.0 * scale).round() as i32,
                                right: text_right,
                                bottom: mid,
                            };
                            let mut w1: Vec<u16> = title.encode_utf16().collect();
                            DrawTextW(
                                hdc,
                                &mut w1,
                                &mut r1,
                                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );

                            // Row 2: Muted monospace id · author · date.
                            SelectObject(hdc, state.meta_font.get().into());
                            SetTextColor(hdc, palette.muted);
                            let mut r2 = RECT {
                                left: text_left,
                                top: mid,
                                right: text_right,
                                bottom: row_rect.bottom - (4.0 * scale).round() as i32,
                            };
                            let mut w2: Vec<u16> = subtitle.encode_utf16().collect();
                            DrawTextW(
                                hdc,
                                &mut w2,
                                &mut r2,
                                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );
                            SelectObject(hdc, prev);
                        }
                    }
                }
                y += h;
            }
        }
        let _ = windows::Win32::Graphics::Gdi::RestoreDC(hdc, saved);

        // Outer crisp border.
        let pb3 = SelectObject(
            hdc,
            GetStockObject(windows::Win32::Graphics::Gdi::NULL_BRUSH),
        );
        let pp3 = SelectObject(hdc, GetStockObject(DC_PEN));
        SetDCPenColor(hdc, palette.border);
        let _ = windows::Win32::Graphics::Gdi::Rectangle(
            hdc,
            client.left,
            client.top,
            client.right,
            client.bottom,
        );
        SelectObject(hdc, pb3);
        SelectObject(hdc, pp3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entries() -> Vec<NativeSourceEntry> {
        vec![
            NativeSourceEntry {
                id: "working".to_owned(),
                label: "Working changes (4 files)".to_owned(),
                author: None,
                date: None,
            },
            NativeSourceEntry {
                id: "cl:auth-fix".to_owned(),
                label: "Fix token refresh race".to_owned(),
                author: None,
                date: None,
            },
            NativeSourceEntry {
                id: "abc12345def".to_owned(),
                label: "Add native vdiff review cards".to_owned(),
                author: Some("Marcus Markiewicz".to_owned()),
                date: Some("2026-04-12".to_owned()),
            },
        ]
    }

    #[test]
    fn sidequest_section_preserves_filtered_source_binding() {
        let mut entries = sample_entries();
        entries.push(NativeSourceEntry::new(
            "sidequest:local",
            "Sidequest: local",
        ));
        let all = build_picker_items(&entries, Some(3), "");
        assert!(
            matches!(
                all.as_slice(),
                [
                    PickerDisplayItem::Header("WORKING CHANGES"),
                    PickerDisplayItem::Entry { source_index: 0, .. },
                    PickerDisplayItem::Entry { source_index: 1, .. },
                    PickerDisplayItem::Header("SIDEQUESTS"),
                    PickerDisplayItem::Entry { source_index: 3, selected: true, subtitle, .. },
                    PickerDisplayItem::Header("HISTORY"),
                    PickerDisplayItem::Entry { source_index: 2, .. },
                ] if subtitle == "Committed + working changes (read-only)"
            ),
            "{all:?}"
        );
        assert_eq!(build_picker_items(&entries, Some(3), "local"), &all[3..5]);
    }

    #[test]
    fn groups_working_and_history_entries_and_filters_by_author_id_or_summary() {
        let entries = sample_entries();
        let all = build_picker_items(&entries, Some(1), "");
        assert_eq!(all.len(), 5);
        assert_eq!(all[0], PickerDisplayItem::Header("WORKING CHANGES"));
        assert_eq!(all[3], PickerDisplayItem::Header("HISTORY"));
        assert!(matches!(
            all[2],
            PickerDisplayItem::Entry {
                source_index: 1,
                selected: true,
                ..
            }
        ));

        let by_author = build_picker_items(&entries, Some(0), "marcus");
        assert_eq!(by_author.len(), 2);
        assert_eq!(by_author[0], PickerDisplayItem::Header("HISTORY"));
        match &by_author[1] {
            PickerDisplayItem::Entry {
                source_index,
                title,
                subtitle,
                ..
            } => {
                assert_eq!(*source_index, 2);
                assert_eq!(title, "Add native vdiff review cards");
                assert!(subtitle.contains("abc12345"));
                assert!(subtitle.contains("Marcus Markiewicz"));
                assert!(subtitle.contains("2026-04-12"));
            }
            other => panic!("expected Entry, got {other:?}"),
        }

        let (trigger_title, trigger_badge) = trigger_button_text(&entries, Some(2));
        assert_eq!(trigger_title, "Add native vdiff review cards");
        assert_eq!(trigger_badge, "abc1234");
    }
}
