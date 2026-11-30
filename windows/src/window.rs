use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Range;
use std::os::windows::io::AsRawHandle;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use soda_ui_contract::{
    NativeActionContext, NativeActionResult, NativeFileAction, RowKind, TextFile, TextSnapshot,
    Utf16Offset, Utf8Offset, ViewerAdopt,
};
#[cfg(test)]
use windows::core::BSTR;
use windows::core::{w, Interface, PCWSTR};
#[cfg(test)]
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, HGLOBAL, HINSTANCE, HWND, LPARAM,
    LRESULT, RECT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::ID2D1RenderTarget;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_HIT_TEST_METRICS, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, RedrawWindow, UpdateWindow, PAINTSTRUCT, RDW_ALLCHILDREN,
    RDW_INVALIDATE, RDW_UPDATENOW,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
#[cfg(not(test))]
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetOpenClipboardWindow, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(test)]
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
#[cfg(not(test))]
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThreadId, SetEvent, WaitForMultipleObjects, INFINITE,
};
#[cfg(test)]
use windows::Win32::UI::Controls::RichEdit::{
    tomWord, IRichEditOle, ITextDocument, EM_GETOLEINTERFACE, MSFTEDIT_CLASS,
};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, SetScrollInfo, HTREEITEM, ICC_BAR_CLASSES, ICC_TREEVIEW_CLASSES,
    INITCOMMONCONTROLSEX, NMHDR, NMTREEVIEWW, TOOLBARCLASSNAMEW, TVIF_PARAM, TVIF_TEXT,
    TVINSERTSTRUCTW, TVINSERTSTRUCTW_0, TVITEMW, TVM_DELETEITEM, TVM_INSERTITEMW, TVN_SELCHANGEDW,
    WC_TREEVIEWW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_DOWN,
    VK_END, VK_HOME, VK_NEXT, VK_PRIOR, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

use crate::diff_layout::{self, ChangeBand, Overview, SyntaxKind, VisualRow};
use crate::window_placement::{
    capture_window_placement, default_reset_placement, nearest_work_area, primary_work_area,
    resolve_saved_placement, WindowPlacement, WindowPlacementPersistence, WindowPlacementSaver,
    DEFAULT_FRAME_HEIGHT, DEFAULT_FRAME_WIDTH,
};

mod shell {
    use std::collections::BTreeMap;

    use soda_ui_contract::TextFile;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::Controls::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    pub(super) const SEARCH: usize = 60;
    pub(super) const CHANGES: usize = 62;
    pub(super) const ALL: usize = 63;
    pub(super) const UNIFIED: usize = 64;
    pub(super) const SPLIT: usize = 65;
    pub(super) const REFRESH: usize = 66;
    pub(super) const LIVE: usize = 67;
    pub(super) const FIND: usize = 68;
    pub(super) const PREVIOUS_SOURCE: usize = 71;
    pub(super) const NEXT_SOURCE: usize = 72;
    pub(super) const THEME: usize = 73;
    pub(super) const MORE_NAVIGATION: usize = 74;
    pub(super) const FLEX_SPACE: usize = 78;
    pub(super) const CHANGE_POSITION: usize = 79;
    const SOURCE_LABEL: usize = 81;
    const SOURCE_CAPTION: usize = 82;
    pub(super) const HELP: usize = 84;
    pub(super) const IGNORE_WHITESPACE: usize = 85;
    pub(super) const SHOW_WHITESPACE: usize = 86;
    pub(super) const SEARCH_FIELD: usize = 87;
    pub(super) const CLEAR_SEARCH: usize = 88;
    pub(super) const REVIEWED: usize = 89;
    pub(super) const RESET_POSITION: usize = 90;
    pub(super) const PANE_BUTTON_TOOLTIP: usize = 91;
    pub(super) const FIND_IN_FILE: usize = 92;
    pub(super) const FIND_NEXT: usize = 93;
    pub(super) const FIND_PREVIOUS: usize = 94;
    pub(super) const FIND_CLOSE: usize = 95;
    pub(super) const FIND_CASE: usize = 96;
    pub(super) const FIND_FIELD: usize = 97;
    pub(super) const FIND_INPUT: usize = 98;
    pub(super) const FIND_STATUS: usize = 99;
    pub(super) const SPLITTER_WIDTH: f32 = 5.0;

    // The approved HTML sketch is the visual contract for both native themes.
    pub(super) const FOREGROUND: COLORREF = rgb(225, 228, 232);
    pub(super) const MUTED: COLORREF = rgb(154, 163, 174);
    pub(super) const BACKGROUND: COLORREF = rgb(22, 25, 29);
    pub(super) const SURFACE: COLORREF = rgb(27, 30, 34);
    pub(super) const BORDER: COLORREF = rgb(52, 58, 66);
    pub(super) const SELECTED: COLORREF = rgb(38, 61, 88);
    pub(super) const ACCENT: COLORREF = rgb(137, 186, 255);

    #[derive(Clone, Copy, Default, Eq, PartialEq)]
    pub(super) enum Theme {
        #[default]
        Dark,
        Light,
    }

    pub(super) unsafe fn status_message_height(
        control: HWND,
        width: i32,
        message: &str,
    ) -> windows::core::Result<i32> {
        // SAFETY: This STA owns the STATIC and its font. Text and DC remain local.
        unsafe {
            let dc = GetDC(Some(control));
            if dc.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            let font = HFONT(SendMessageW(control, WM_GETFONT, None, None).0 as *mut _);
            let previous = SelectObject(dc, font.into());
            let mut metrics = TEXTMETRICW::default();
            let measured = GetTextMetricsW(dc, &mut metrics).ok();
            let mut text: Vec<_> = message.encode_utf16().collect();
            let mut rect = RECT {
                right: width.max(1),
                ..Default::default()
            };
            if !text.is_empty() {
                DrawTextW(
                    dc,
                    &mut text,
                    &mut rect,
                    DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
                );
            }
            SelectObject(dc, previous);
            ReleaseDC(Some(control), dc);
            measured?;
            Ok(rect.bottom.max(metrics.tmHeight))
        }
    }
    fn native_text_extent(hdc: HDC, text: &[u16]) -> Option<windows::Win32::Foundation::SIZE> {
        let mut size = windows::Win32::Foundation::SIZE::default();
        // SAFETY: The caller owns the HDC for this synchronous custom-draw callback,
        // and the UTF-16 slice plus output SIZE remain valid for the call.
        if unsafe { GetTextExtentPoint32W(hdc, text, &mut size) }.as_bool() {
            Some(size)
        } else {
            eprintln!("native text measurement failed");
            None
        }
    }

    pub(super) struct FooterPresentation {
        pub left: [String; 3],
        pub totals: Option<(usize, usize)>,
        pub right: [String; 2],
    }

    impl FooterPresentation {
        pub fn accessible_text(&self) -> String {
            let counts = self
                .totals
                .filter(|_| !self.left[2].is_empty())
                .map(|(added, removed)| format!(" +{added} -{removed}"))
                .unwrap_or_default();
            format!(
                "{} | {} | {}{} | {}",
                self.left[0],
                self.left[1],
                self.left[2],
                counts,
                self.right.join(" | ")
            )
        }
    }

    pub(super) unsafe fn draw_status(
        item: &DRAWITEMSTRUCT,
        message: &str,
        font: HFONT,
        counts_font: HFONT,
        theme: Theme,
        footer: Option<&FooterPresentation>,
    ) {
        let palette = theme.palette();
        // The native control keeps the complete accessible text. Its one-row
        // paint names the details action instead of pretending all notices fit.
        unsafe {
            fill(item.hDC, &item.rcItem, palette.surface);
            let previous = SelectObject(item.hDC, font.into());
            SetBkMode(item.hDC, TRANSPARENT);
            if let Some(footer) = footer {
                SetTextColor(item.hDC, palette.muted);
                fill(
                    item.hDC,
                    &RECT {
                        bottom: item.rcItem.top + 1,
                        ..item.rcItem
                    },
                    palette.border,
                );
                let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(item.hwndItem) as f32 / 96.0;
                let gap = (10.0 * scale).round() as i32;
                let measure = |text: &str| match native_text_extent(
                    item.hDC,
                    &text.encode_utf16().collect::<Vec<_>>(),
                ) {
                    Some(size) => size.cx,
                    None => 0,
                };
                let right_width: i32 = footer.right.iter().map(|text| measure(text)).sum::<i32>()
                    + (footer.right.len() as i32 - 1) * (gap * 2 + 1);
                let right_left = (item.rcItem.right - right_width).max(item.rcItem.left);
                let summary = message.lines().next().unwrap_or("");
                let showing_file = matches!(summary, "Ready" | "Read-only");
                let left: [&str; 3] = if showing_file {
                    [&footer.left[0], &footer.left[1], &footer.left[2]]
                } else {
                    [&footer.left[0], summary, ""]
                };
                let count_prefix_gap = (8.0 * scale).round() as i32;
                let count_inner_gap = (6.0 * scale).round() as i32;
                let totals = showing_file
                    .then_some(footer.totals)
                    .flatten()
                    .filter(|_| !footer.left[2].is_empty())
                    .map(|(added, removed)| {
                        let added_text = format!("+{added}");
                        let removed_text = format!("-{removed}");
                        SelectObject(item.hDC, counts_font.into());
                        let added_width = measure(&added_text);
                        let removed_width = measure(&removed_text);
                        SelectObject(item.hDC, font.into());
                        (added_text, added_width, removed_text, removed_width)
                    });
                let totals_width = totals.as_ref().map_or(0, |(_, added_w, _, removed_w)| {
                    count_prefix_gap + added_w + count_inner_gap + removed_w
                });
                let draw_fields = |fields: &[&str], start: i32, end: i32, path: bool| -> i32 {
                    let mut x = start;
                    let mut last_right = start;
                    for (index, text) in fields
                        .iter()
                        .enumerate()
                        .filter(|(_, text)| !text.is_empty())
                    {
                        if x >= end {
                            break;
                        }
                        let width = measure(text);
                        let field_right = (x + width).min(end);
                        let mut rect = RECT {
                            left: x,
                            right: field_right,
                            ..item.rcItem
                        };
                        let mut wide: Vec<_> = text.encode_utf16().collect();
                        DrawTextW(
                            item.hDC,
                            &mut wide,
                            &mut rect,
                            DT_SINGLELINE
                                | DT_VCENTER
                                | DT_NOPREFIX
                                | if path && index == fields.len() - 1 {
                                    DT_PATH_ELLIPSIS
                                } else {
                                    DT_END_ELLIPSIS
                                },
                        );
                        last_right = field_right;
                        x += width + gap;
                        if index + 1 < fields.len() && x < end {
                            let center = (item.rcItem.top + item.rcItem.bottom) / 2;
                            fill(
                                item.hDC,
                                &RECT {
                                    left: x,
                                    right: x + 1,
                                    top: center - (6.0 * scale).round() as i32,
                                    bottom: center + (6.0 * scale).round() as i32,
                                },
                                palette.border,
                            );
                            x += gap + 1;
                        }
                    }
                    last_right
                };
                let left_limit = (right_left - gap).max(item.rcItem.left);
                let file_right = draw_fields(
                    &left,
                    item.rcItem.left,
                    (left_limit - totals_width).max(item.rcItem.left),
                    true,
                );
                if let Some((added_text, added_width, removed_text, removed_width)) = totals {
                    let added_left = file_right + count_prefix_gap;
                    if added_left < left_limit {
                        SelectObject(item.hDC, counts_font.into());
                        let mut added_wide: Vec<u16> = added_text.encode_utf16().collect();
                        let mut added_rect = RECT {
                            left: added_left,
                            right: (added_left + added_width).min(left_limit),
                            ..item.rcItem
                        };
                        SetTextColor(
                            item.hDC,
                            super::change_color(theme, soda_ui_contract::RowKind::Insert),
                        );
                        DrawTextW(
                            item.hDC,
                            &mut added_wide,
                            &mut added_rect,
                            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                        );
                        let removed_left = added_left + added_width + count_inner_gap;
                        if removed_left < left_limit {
                            let mut removed_wide: Vec<u16> = removed_text.encode_utf16().collect();
                            let mut removed_rect = RECT {
                                left: removed_left,
                                right: (removed_left + removed_width).min(left_limit),
                                ..item.rcItem
                            };
                            SetTextColor(
                                item.hDC,
                                super::change_color(theme, soda_ui_contract::RowKind::Delete),
                            );
                            DrawTextW(
                                item.hDC,
                                &mut removed_wide,
                                &mut removed_rect,
                                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                            );
                        }
                        SelectObject(item.hDC, font.into());
                        SetTextColor(item.hDC, palette.muted);
                    }
                }
                draw_fields(
                    &footer.right.each_ref().map(String::as_str),
                    right_left,
                    item.rcItem.right,
                    false,
                );
                SelectObject(item.hDC, previous);
                return;
            }
            SetTextColor(item.hDC, palette.foreground);
            let summary = message.lines().next().unwrap_or("");
            let mut text: Vec<_> = summary.encode_utf16().collect();
            let mut rect = item.rcItem;
            DrawTextW(
                item.hDC,
                &mut text,
                &mut rect,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(item.hDC, previous);
        }
    }

    #[derive(Clone, Copy)]
    pub(super) struct Palette {
        pub background: COLORREF,
        pub surface: COLORREF,
        pub foreground: COLORREF,
        pub muted: COLORREF,
        pub border: COLORREF,
        pub selected: COLORREF,
        pub accent: COLORREF,
        pub raised: COLORREF,
        pub gutter: COLORREF,
        pub folder: COLORREF,
        pub faint: COLORREF,
        pub reviewed_bg: COLORREF,
        pub reviewed_selected: COLORREF,
        pub reviewed_accent: COLORREF,
        pub reviewed_border: COLORREF,
    }

    impl Theme {
        pub fn palette(self) -> Palette {
            match self {
                Self::Dark => Palette {
                    background: BACKGROUND,
                    surface: SURFACE,
                    foreground: FOREGROUND,
                    muted: MUTED,
                    border: BORDER,
                    selected: SELECTED,
                    accent: ACCENT,
                    raised: rgb(35, 39, 44),
                    gutter: rgb(29, 32, 37),
                    folder: rgb(215, 178, 106),
                    faint: rgb(111, 122, 136),
                    reviewed_bg: rgb(24, 58, 36),
                    reviewed_selected: rgb(34, 84, 52),
                    reviewed_accent: rgb(63, 185, 80),
                    reviewed_border: rgb(46, 118, 63),
                },
                Self::Light => Palette {
                    background: rgb(255, 255, 255),
                    surface: rgb(246, 247, 248),
                    foreground: rgb(37, 42, 49),
                    muted: rgb(88, 99, 112),
                    border: rgb(205, 210, 216),
                    selected: rgb(220, 234, 251),
                    accent: rgb(36, 92, 153),
                    raised: rgb(238, 240, 242),
                    gutter: rgb(242, 243, 245),
                    folder: rgb(154, 107, 22),
                    faint: rgb(123, 132, 144),
                    reviewed_bg: rgb(224, 245, 230),
                    reviewed_selected: rgb(194, 232, 206),
                    reviewed_accent: rgb(26, 127, 55),
                    reviewed_border: rgb(118, 194, 138),
                },
            }
        }

        pub fn action(self) -> &'static str {
            if self == Self::Dark {
                "Switch to light theme"
            } else {
                "Switch to dark theme"
            }
        }
    }

    pub(super) const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
        COLORREF(r as u32 | ((g as u32) << 8) | ((b as u32) << 16))
    }

    pub(super) const TOOLBAR: &[(usize, &str)] = &[
        (REFRESH, "Refresh"),
        (0, ""),
        (CHANGES, "Changes"),
        (ALL, "All lines"),
        (0, ""),
        (UNIFIED, "Unified"),
        (SPLIT, "Split"),
        (0, ""),
        (IGNORE_WHITESPACE, "Ignore whitespace"),
        (SHOW_WHITESPACE, "Show whitespace"),
        (REVIEWED, "Reviewed"),
        (super::COPY_ALL_NOTES_COMMAND, "Copy all"),
        (0, ""),
        (super::PREVIOUS_CHANGE_COMMAND, "Previous change"),
        (CHANGE_POSITION, "0 of 0"),
        (super::NEXT_CHANGE_COMMAND, "Next change"),
        (super::PREVIOUS_FILE_COMMAND, "Previous file"),
        (super::NEXT_FILE_COMMAND, "Next file"),
        (PREVIOUS_SOURCE, "Previous history source"),
        (NEXT_SOURCE, "Next history source"),
        (MORE_NAVIGATION, "More navigation"),
        (LIVE, "Live"),
        (FLEX_SPACE, ""),
        (THEME, "Switch to light theme"),
    ];

    pub(super) const MENUS: &[(&str, &[(usize, &str)])] = &[
        ("&File", &[(REFRESH, "&Refresh\tF5")]),
        (
            "&Edit",
            &[
                (super::COPY_COMMAND, "&Copy\tCtrl+C"),
                (super::SELECT_ALL_COMMAND, "Select &All\tCtrl+A"),
                (FIND_IN_FILE, "Find in &file...\tCtrl+F"),
                (FIND_NEXT, "Find &next\tF3"),
                (FIND_PREVIOUS, "Find pre&vious\tShift+F3"),
                (FIND, "&Find file\tCtrl+P"),
            ],
        ),
        (
            "&View",
            &[
                (CHANGES, "&Changes"),
                (ALL, "&All lines"),
                (UNIFIED, "&Unified"),
                (SPLIT, "&Split"),
                (IGNORE_WHITESPACE, "&Ignore whitespace"),
                (SHOW_WHITESPACE, "Show &whitespace"),
                (super::SPLIT_COMMAND, "Split / Unified\tCtrl+\\"),
                (THEME, "Switch &theme\tCtrl+Shift+L"),
                (RESET_POSITION, "&Reset position\tCtrl+Shift+R"),
            ],
        ),
        (
            "&Navigate",
            &[
                (super::PREVIOUS_FILE_COMMAND, "&Previous file\tAlt+Up"),
                (super::NEXT_FILE_COMMAND, "&Next file\tAlt+Down"),
                (super::PREVIOUS_CHANGE_COMMAND, "Previous &change\tShift+F7"),
                (super::NEXT_CHANGE_COMMAND, "N&ext change\tF7"),
                (PREVIOUS_SOURCE, "Previous history source\tAlt+Left"),
                (NEXT_SOURCE, "Next history source\tAlt+Right"),
            ],
        ),
        (
            "&Actions",
            &[
                (super::ASSIGN_FILE_COMMAND, "&Assign file"),
                (super::ASSIGN_LINE_COMMAND, "Assign &line"),
                (super::REVERT_FILE_COMMAND, "&Revert file"),
                (super::REVERT_CL_COMMAND, "Revert &changelist"),
                (super::SUBMIT_CL_COMMAND, "&Submit changelist"),
                (super::RESOLVE_FILE_COMMAND, "Resolve &file"),
                (super::RESOLVE_CHUNK_COMMAND, "Resolve c&hunk"),
                (super::CONTINUE_MERGE_COMMAND, "C&ontinue merge"),
                (super::ABORT_MERGE_COMMAND, "A&bort merge"),
            ],
        ),
        (
            "&Review",
            &[
                (super::ADD_COMMENT_COMMAND, "Add &comment\tC"),
                (super::COPY_ALL_NOTES_COMMAND, "Copy &all comments"),
                (REVIEWED, "Mark file &reviewed"),
                (super::BLAME_OLD_COMMAND, "Blame &old"),
                (super::BLAME_NEW_COMMAND, "Blame &new"),
            ],
        ),
        ("&Help", &[(HELP, "&Keyboard shortcuts")]),
    ];

    pub(super) struct FileInventory {
        pub files: Vec<TextFile>,
        pub identities: Vec<(String, String)>,
        pub repository: Option<std::path::PathBuf>,
    }

    impl From<Vec<TextFile>> for FileInventory {
        fn from(files: Vec<TextFile>) -> Self {
            Self {
                files,
                identities: Vec::new(),
                repository: None,
            }
        }
    }

    #[derive(Default)]
    pub(super) struct Chrome {
        pub search: HWND,
        pub search_field: HWND,
        pub clear_search: HWND,
        pub source: HWND,
        pub source_caption: HWND,
        pub find_field: HWND,
        pub find_input: HWND,
        pub find_status: HWND,
        pub find_case: HWND,
        pub find_prev: HWND,
        pub find_next: HWND,
        pub find_close: HWND,
        pub find_input_prev_proc: std::cell::Cell<isize>,
        pub(super) mono_font: std::cell::RefCell<Option<super::ControlFont>>,
        tree_images: std::cell::RefCell<Option<TreeImages>>,
        pub(super) style_fonts: std::cell::RefCell<Vec<super::ControlFont>>,
        menu_labels: Vec<std::rc::Rc<MenuLabel>>,
        menu_background: std::cell::RefCell<Option<MenuBackground>>,
    }

    struct MenuBackground(HBRUSH);

    impl Drop for MenuBackground {
        fn drop(&mut self) {
            // SAFETY: Menus have been repointed to the replacement or destroyed.
            if !unsafe { DeleteObject(self.0.into()) }.as_bool() {
                eprintln!("native menu background cleanup failed");
            }
        }
    }

    struct TreeImages(HIMAGELIST);

    impl Drop for TreeImages {
        fn drop(&mut self) {
            // SAFETY: Chrome owns this image list. It is detached before replacement or shutdown.
            unsafe {
                if !ImageList_Destroy(Some(self.0)).as_bool() {
                    eprintln!("native tree image-list cleanup failed");
                }
            }
        }
    }

    struct MenuLabel {
        text: Vec<u16>,
        bar: bool,
        leading_inset_dips: u32,
    }

    impl Chrome {
        pub unsafe fn create(
            frame: HWND,
            instance: HINSTANCE,
            _live: bool,
        ) -> windows::core::Result<Self> {
            // SAFETY: This STA owns the frame. CreateWindowExW copies each live class/title buffer.
            let child = |class, title, id, style| unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class,
                    title,
                    WS_CHILD | WS_VISIBLE | style,
                    0,
                    0,
                    0,
                    0,
                    Some(frame),
                    Some(HMENU(id as *mut std::ffi::c_void)),
                    Some(instance),
                    None,
                )
            };
            let search_field = child(
                w!("STATIC"),
                w!(""),
                SEARCH_FIELD,
                // SS_OWNERDRAW | SS_NOTIFY are omitted from these bindings.
                WINDOW_STYLE(0x010d) | WS_CLIPSIBLINGS,
            )?;
            let search = child(
                w!("EDIT"),
                w!(""),
                SEARCH,
                WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            )?;
            let clear_search = child(
                w!("BUTTON"),
                w!("Clear search"),
                CLEAR_SEARCH,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            )?;
            // SAFETY: The owned EDIT copies the static cue text during this call.
            unsafe {
                let _ = ShowWindow(clear_search, SW_HIDE);
                SendMessageW(
                    search,
                    EM_SETCUEBANNER,
                    Some(WPARAM(1)),
                    Some(LPARAM(w!("Find file... (Ctrl+P)").0 as isize)),
                );
            }
            let source = child(
                w!("STATIC"),
                w!("Read-only snapshot"),
                SOURCE_LABEL,
                WINDOW_STYLE::default(),
            )?;
            let source_caption = child(
                w!("STATIC"),
                w!("Change"),
                SOURCE_CAPTION,
                WINDOW_STYLE(0x0200),
            )?;
            let hidden_child = |class, title, id, style| unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class,
                    title,
                    WS_CHILD | style,
                    0,
                    0,
                    0,
                    0,
                    Some(frame),
                    Some(HMENU(id as *mut std::ffi::c_void)),
                    Some(instance),
                    None,
                )
            };
            let find_field = hidden_child(
                w!("STATIC"),
                w!(""),
                FIND_FIELD,
                // SS_OWNERDRAW | SS_NOTIFY are omitted from these bindings.
                WINDOW_STYLE(0x010d) | WS_CLIPSIBLINGS,
            )?;
            let find_input = hidden_child(
                w!("EDIT"),
                w!(""),
                FIND_INPUT,
                WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            )?;
            let find_status = hidden_child(
                w!("STATIC"),
                w!(""),
                FIND_STATUS,
                // SS_RIGHT | SS_CENTERIMAGE.
                WINDOW_STYLE(0x0202),
            )?;
            let find_case = hidden_child(
                w!("BUTTON"),
                w!("Match case"),
                FIND_CASE,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            )?;
            let find_prev = hidden_child(
                w!("BUTTON"),
                w!("Previous match"),
                FIND_PREVIOUS,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            )?;
            let find_next = hidden_child(
                w!("BUTTON"),
                w!("Next match"),
                FIND_NEXT,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            )?;
            let find_close = hidden_child(
                w!("BUTTON"),
                w!("Close find"),
                FIND_CLOSE,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            )?;
            // SAFETY: The owned EDIT copies the static cue text during this call.
            unsafe {
                SendMessageW(
                    find_input,
                    EM_SETCUEBANNER,
                    Some(WPARAM(1)),
                    Some(LPARAM(w!("Find in file... (Ctrl+F)").0 as isize)),
                );
            }
            Ok(Self {
                search,
                search_field,
                clear_search,
                source,
                source_caption,
                find_field,
                find_input,
                find_status,
                find_case,
                find_prev,
                find_next,
                find_close,
                find_input_prev_proc: std::cell::Cell::new(0),
                mono_font: std::cell::RefCell::new(None),
                tree_images: std::cell::RefCell::new(None),
                style_fonts: std::cell::RefCell::new(Vec::new()),
                menu_labels: Vec::new(),
                menu_background: std::cell::RefCell::new(None),
            })
        }

        pub unsafe fn menu_surface(
            &self,
            menu: HMENU,
            color: COLORREF,
        ) -> windows::core::Result<()> {
            // SAFETY: Chrome retains the brush while these frame-owned menus use it.
            unsafe {
                let brush = MenuBackground(CreateSolidBrush(color));
                if brush.0.is_invalid() {
                    return Err(windows::core::Error::from_thread());
                }
                SetMenuInfo(
                    menu,
                    &MENUINFO {
                        cbSize: std::mem::size_of::<MENUINFO>() as u32,
                        fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS,
                        hbrBack: brush.0,
                        ..Default::default()
                    },
                )?;
                self.menu_background.replace(Some(brush));
                Ok(())
            }
        }

        pub fn controls(&self) -> [HWND; 12] {
            [
                self.search,
                self.search_field,
                self.clear_search,
                self.source,
                self.source_caption,
                self.find_field,
                self.find_input,
                self.find_status,
                self.find_case,
                self.find_prev,
                self.find_next,
                self.find_close,
            ]
        }

        pub unsafe fn tree_icons(
            &self,
            tree: HWND,
            theme: Theme,
            dpi: u32,
        ) -> windows::core::Result<()> {
            // SAFETY: This STA owns the tree and replaces its image list before releasing the old one.
            unsafe {
                let size = ((16 * dpi + 48) / 96) as i32;
                let images = TreeImages(ImageList_Create(size, size, ILC_COLOR32, 3, 0));
                if images.0 .0 == 0 {
                    return Err(windows::core::Error::from_thread());
                }
                for (command, color) in [
                    (FILE_ICON, theme.palette().muted),
                    (FOLDER_ICON, theme.palette().folder),
                    (BRANCH_ICON, theme.palette().muted),
                ] {
                    let image = icon_image(icon_asset(command, color, theme)?, size)?;
                    let icon = CreateIconFromResourceEx(
                        image,
                        true,
                        0x00030000,
                        size,
                        size,
                        LR_DEFAULTCOLOR,
                    )?;
                    let index = ImageList_ReplaceIcon(images.0, -1, icon);
                    DestroyIcon(icon)?;
                    if index < 0 {
                        return Err(windows::core::Error::from_thread());
                    }
                }
                SendMessageW(
                    tree,
                    TVM_SETIMAGELIST,
                    Some(WPARAM(TVSIL_NORMAL as usize)),
                    Some(LPARAM(images.0 .0)),
                );
                SendMessageW(
                    tree,
                    TVM_SETITEMHEIGHT,
                    Some(WPARAM(((24 * dpi + 48) / 96) as usize)),
                    None,
                );
                self.tree_images.replace(Some(images));
            }
            Ok(())
        }

        pub unsafe fn detach_tree_icons(&self, tree: HWND) {
            // SAFETY: Detach the borrowed list before Chrome releases its owned allocation.
            unsafe {
                if IsWindow(Some(tree)).as_bool() {
                    SendMessageW(
                        tree,
                        TVM_SETIMAGELIST,
                        Some(WPARAM(TVSIL_NORMAL as usize)),
                        Some(LPARAM(0)),
                    );
                }
            }
            self.tree_images.borrow_mut().take();
        }
    }

    unsafe fn style_menu_item(
        menu: HMENU,
        position: u32,
        label: &str,
        bar: bool,
        chrome: &mut Chrome,
    ) -> windows::core::Result<()> {
        let data = std::rc::Rc::new(MenuLabel {
            text: label.encode_utf16().chain([0]).collect(),
            bar,
            // The approved menu band starts with a 12-DIP inset.
            leading_inset_dips: if bar && position == 0 { 12 } else { 0 },
        });
        let info = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_DATA | MIIM_STRING,
            fType: MFT_OWNERDRAW,
            dwItemData: &*data as *const MenuLabel as usize,
            dwTypeData: windows::core::PWSTR(data.text.as_ptr() as *mut u16),
            ..Default::default()
        };
        chrome.menu_labels.push(data);
        // SAFETY: Chrome retains the inner allocation until its frame and menus are destroyed.
        unsafe { SetMenuItemInfoW(menu, position, true, &info) }
    }

    pub(super) unsafe fn menus(
        menu: HMENU,
        chrome: &mut Chrome,
        cleanup: std::rc::Rc<std::cell::RefCell<Option<String>>>,
    ) -> windows::core::Result<()> {
        for (name, entries) in MENUS {
            // SAFETY: The new popup is immediately owned by Menu until transfer to the frame.
            let popup = unsafe { CreatePopupMenu()? };
            let mut owned = super::Menu(Some(popup), cleanup.clone());
            for (index, (command, label)) in entries.iter().enumerate() {
                let wide: Vec<u16> = label.encode_utf16().chain([0]).collect();
                // SAFETY: AppendMenuW copies the live label into this owned popup.
                unsafe {
                    AppendMenuW(popup, MF_STRING, *command, PCWSTR(wide.as_ptr()))?;
                }
                // SAFETY: This position was just inserted and Chrome retains its drawing data.
                unsafe {
                    style_menu_item(popup, index as u32, label, false, chrome)?;
                }
            }
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            // SAFETY: The frame menu adopts this popup while its guard still owns failures.
            unsafe {
                AppendMenuW(menu, MF_POPUP, popup.0 as usize, PCWSTR(wide.as_ptr()))?;
            }
            // SAFETY: The appended item and Chrome text stay live through synchronous styling.
            unsafe {
                style_menu_item(
                    menu,
                    (GetMenuItemCount(Some(menu)) - 1) as u32,
                    name,
                    true,
                    chrome,
                )?;
                let info = MENUINFO {
                    cbSize: std::mem::size_of::<MENUINFO>() as u32,
                    fMask: MIM_BACKGROUND,
                    hbrBack: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                    ..Default::default()
                };
                SetMenuInfo(popup, &info)?;
                SetMenuInfo(menu, &info)?;
            }
            owned.0.take();
        }
        Ok(())
    }

    #[derive(Clone, Eq, PartialEq)]
    pub(super) struct TreeRow {
        pub label: String,
        pub parent: Option<usize>,
        pub file: Option<usize>,
        pub reviewed: bool,
    }

    pub(super) fn tree_rows(
        files: &[TextFile],
        identities: &[(String, String)],
        reviewed: &[bool],
        query: &str,
    ) -> Vec<TreeRow> {
        let query = query.to_lowercase();
        let mut rows = Vec::new();
        let mut groups = BTreeMap::<String, usize>::new();
        let mut directories = BTreeMap::<(String, String), usize>::new();
        for (index, file) in files.iter().enumerate() {
            let cl = identities.get(index).map_or("", |(_, cl)| cl.as_str());
            if !format!("{} {cl}", file.path)
                .to_lowercase()
                .contains(&query)
            {
                continue;
            }
            let mut parent = if cl.is_empty() || cl == "default" {
                None
            } else {
                Some(*groups.entry(cl.to_owned()).or_insert_with(|| {
                    rows.push(TreeRow {
                        label: cl.to_owned(),
                        parent: None,
                        file: None,
                        reviewed: false,
                    });
                    rows.len() - 1
                }))
            };
            let normalized = file.path.replace('\\', "/");
            let components: Vec<&str> = normalized.split('/').collect();
            let mut prefix = String::new();
            for directory in &components[..components.len().saturating_sub(1)] {
                prefix.push_str(directory);
                prefix.push('/');
                let key = (cl.to_owned(), prefix.clone());
                parent = Some(*directories.entry(key).or_insert_with(|| {
                    rows.push(TreeRow {
                        label: (*directory).to_owned(),
                        parent,
                        file: None,
                        reviewed: false,
                    });
                    rows.len() - 1
                }));
            }
            let leaf = components.last().unwrap_or(&file.path.as_str()).to_string();
            rows.push(TreeRow {
                label: leaf,
                parent,
                file: Some(index),
                reviewed: reviewed.get(index).copied().unwrap_or(false),
            });
        }
        rows
    }

    pub(super) unsafe fn fill(dc: HDC, rect: &RECT, color: COLORREF) {
        // SAFETY: Drawing callbacks supply a live HDC/RECT. Stock brush ownership stays with GDI.
        unsafe {
            SetDCBrushColor(dc, color);
            FillRect(dc, rect, HBRUSH(GetStockObject(DC_BRUSH).0));
        }
    }

    unsafe fn draw_checkmark(dc: HDC, rect: &RECT, color: COLORREF, scale: f32) {
        // SAFETY: Caller supplies a live HDC for the current paint callback.
        unsafe {
            let stroke = (1.75 * scale).round().max(1.0) as i32;
            let pen = CreatePen(PS_SOLID, stroke, color);
            if pen.is_invalid() {
                return;
            }
            let previous = SelectObject(dc, pen.into());
            let cx = (rect.left + rect.right) / 2;
            let cy = (rect.top + rect.bottom) / 2;
            let x0 = cx - (3.2 * scale).round() as i32;
            let y0 = cy + (0.2 * scale).round() as i32;
            let x1 = cx - (0.8 * scale).round() as i32;
            let y1 = cy + (2.6 * scale).round() as i32;
            let x2 = cx + (3.6 * scale).round() as i32;
            let y2 = cy - (2.6 * scale).round() as i32;
            let _ = MoveToEx(dc, x0, y0, None);
            let _ = LineTo(dc, x1, y1);
            let _ = LineTo(dc, x2, y2);
            SelectObject(dc, previous);
            let _ = DeleteObject(pen.into());
        }
    }

    unsafe fn draw_copy_icon(
        dc: HDC,
        rect: &RECT,
        color: COLORREF,
        background: COLORREF,
        scale: f32,
    ) {
        // SAFETY: Caller supplies a live HDC for the current paint callback.
        unsafe {
            let stroke = (1.25 * scale).round().max(1.0) as i32;
            let pen = CreatePen(PS_SOLID, stroke, color);
            if pen.is_invalid() {
                return;
            }
            let old_pen = SelectObject(dc, pen.into());
            let old_brush = SelectObject(dc, GetStockObject(DC_BRUSH));
            SetDCBrushColor(dc, background);
            let cx = (rect.left + rect.right) / 2;
            let cy = (rect.top + rect.bottom) / 2;
            let w = (8.0 * scale).round().max(6.0) as i32;
            let h = (10.0 * scale).round().max(7.0) as i32;
            let shift = (2.5 * scale).round().max(2.0) as i32;
            let radius = (2.0 * scale).round().max(1.0) as i32;
            let back_left = cx - w / 2 + shift / 2;
            let back_top = cy - h / 2 - shift / 2;
            let _ = RoundRect(
                dc,
                back_left,
                back_top,
                back_left + w,
                back_top + h,
                radius,
                radius,
            );
            let front_left = back_left - shift;
            let front_top = back_top + shift;
            let _ = RoundRect(
                dc,
                front_left,
                front_top,
                front_left + w,
                front_top + h,
                radius,
                radius,
            );
            SelectObject(dc, old_brush);
            SelectObject(dc, old_pen);
            let _ = DeleteObject(pen.into());
        }
    }

    pub(super) unsafe fn draw_tree_file(
        draw: &NMTVCUSTOMDRAW,
        file: &TextFile,
        reviewed: bool,
        open_comments: usize,
        status_font: HFONT,
        theme: Theme,
    ) -> windows::core::Result<()> {
        // SAFETY: The tree lends its HDC and item handle during custom draw.
        // TVM_GETITEMRECT overlays a pointer-sized handle on its input RECT.
        unsafe {
            let tree = draw.nmcd.hdr.hwndFrom;
            let palette = theme.palette();
            let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(tree) as f32 / 96.0;
            let mut client = RECT::default();
            GetClientRect(tree, &mut client)?;
            let mut row = RECT::default();
            std::ptr::write_unaligned(
                (&mut row as *mut RECT).cast::<usize>(),
                draw.nmcd.dwItemSpec,
            );
            if SendMessageW(
                tree,
                TVM_GETITEMRECT,
                Some(WPARAM(0)),
                Some(LPARAM(&mut row as *mut _ as isize)),
            )
            .0 == 0
            {
                return Ok(());
            }
            let mut label = RECT::default();
            std::ptr::write_unaligned(
                (&mut label as *mut RECT).cast::<usize>(),
                draw.nmcd.dwItemSpec,
            );
            if SendMessageW(
                tree,
                TVM_GETITEMRECT,
                Some(WPARAM(1)),
                Some(LPARAM(&mut label as *mut _ as isize)),
            )
            .0 == 0
            {
                // Native layout and teardown can notify for an item that is no
                // longer visible. There is no label rectangle to repaint.
                return Ok(());
            }
            let selected = draw.nmcd.uItemState.contains(CDIS_SELECTED);
            let background = match (reviewed, selected) {
                (true, true) => palette.reviewed_selected,
                (true, false) => palette.reviewed_bg,
                (false, true) => palette.selected,
                (false, false) => palette.surface,
            };
            let indicator_width = (18.0 * scale).round() as i32;
            let indicator_left = label.left.max(0);
            fill(
                draw.nmcd.hdc,
                &RECT {
                    left: client.left,
                    right: client.right,
                    ..row
                },
                background,
            );
            if reviewed && selected {
                fill(
                    draw.nmcd.hdc,
                    &RECT {
                        left: client.left,
                        right: client.left + (3.0 * scale).round() as i32,
                        ..row
                    },
                    palette.reviewed_accent,
                );
            }
            let images = HIMAGELIST(
                SendMessageW(
                    tree,
                    TVM_GETIMAGELIST,
                    Some(WPARAM(TVSIL_NORMAL as usize)),
                    None,
                )
                .0,
            );
            let mut item = TVITEMW {
                mask: TVIF_IMAGE,
                hItem: HTREEITEM(draw.nmcd.dwItemSpec as isize),
                ..Default::default()
            };
            let item_result = SendMessageW(
                tree,
                TVM_GETITEMW,
                None,
                Some(LPARAM(&mut item as *mut _ as isize)),
            )
            .0;
            if item_result != 0 && images.0 != 0 {
                let mut icon_width = 0;
                let mut icon_height = 0;
                if ImageList_GetIconSize(images, Some(&mut icon_width), Some(&mut icon_height))
                    .as_bool()
                {
                    let icon_left =
                        (label.left - icon_width - (4.0 * scale).round() as i32).max(row.left);
                    let icon_top = row.top + ((row.bottom - row.top - icon_height) / 2).max(0);
                    let _ = ImageList_Draw(
                        images,
                        item.iImage,
                        draw.nmcd.hdc,
                        icon_left,
                        icon_top,
                        ILD_NORMAL,
                    );
                }
            }
            let previous = SelectObject(
                draw.nmcd.hdc,
                HFONT(SendMessageW(tree, WM_GETFONT, None, None).0 as *mut _).into(),
            );
            SetBkMode(draw.nmcd.hdc, TRANSPARENT);
            SetTextColor(draw.nmcd.hdc, palette.foreground);
            let name_left = indicator_left + indicator_width + (4.0 * scale).round() as i32;
            let mut right_edge = client.right - (8.0 * scale).round() as i32;
            if reviewed {
                let check_rect = RECT {
                    left: right_edge - (14.0 * scale).round() as i32,
                    right: right_edge,
                    top: row.top,
                    bottom: row.bottom,
                };
                draw_checkmark(draw.nmcd.hdc, &check_rect, palette.reviewed_accent, scale);
                right_edge = check_rect.left - (4.0 * scale).round() as i32;
            }
            if open_comments > 0 {
                let count_str = open_comments.to_string();
                let mut count_wide: Vec<u16> = count_str.encode_utf16().collect();
                let prev_font_badge = SelectObject(draw.nmcd.hdc, status_font.into());
                let mut badge_ext = windows::Win32::Foundation::SIZE::default();
                let _ = GetTextExtentPoint32W(draw.nmcd.hdc, &count_wide, &mut badge_ext);
                let pill_w = (badge_ext.cx + (10.0 * scale).round() as i32)
                    .max((18.0 * scale).round() as i32);
                let pill_h = (16.0 * scale).round() as i32;
                let pill_top = row.top + ((row.bottom - row.top - pill_h) / 2).max(0);
                let pill_rect = RECT {
                    left: (right_edge - pill_w).max(name_left),
                    top: pill_top,
                    right: right_edge,
                    bottom: pill_top + pill_h,
                };
                let pb = SelectObject(draw.nmcd.hdc, GetStockObject(DC_BRUSH));
                let pp = SelectObject(draw.nmcd.hdc, GetStockObject(DC_PEN));
                let pill_fill = if theme == Theme::Dark {
                    rgb(240, 163, 94)
                } else {
                    rgb(217, 119, 6)
                };
                SetDCBrushColor(draw.nmcd.hdc, pill_fill);
                SetDCPenColor(draw.nmcd.hdc, pill_fill);
                let rad = (8.0 * scale).round() as i32;
                let _ = RoundRect(
                    draw.nmcd.hdc,
                    pill_rect.left,
                    pill_rect.top,
                    pill_rect.right,
                    pill_rect.bottom,
                    rad,
                    rad,
                );
                SelectObject(draw.nmcd.hdc, pb);
                SelectObject(draw.nmcd.hdc, pp);
                SetTextColor(
                    draw.nmcd.hdc,
                    if theme == Theme::Dark {
                        rgb(22, 14, 4)
                    } else {
                        rgb(255, 255, 255)
                    },
                );
                let mut pill_text_rect = pill_rect;
                DrawTextW(
                    draw.nmcd.hdc,
                    &mut count_wide,
                    &mut pill_text_rect,
                    DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
                );
                SelectObject(draw.nmcd.hdc, prev_font_badge);
                SetTextColor(draw.nmcd.hdc, palette.foreground);
                right_edge = pill_rect.left - (6.0 * scale).round() as i32;
            }
            label.left = name_left;
            label.right = right_edge;
            if label.right > label.left {
                let mut name: Vec<_> = file
                    .path
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&file.path)
                    .encode_utf16()
                    .collect();
                DrawTextW(
                    draw.nmcd.hdc,
                    &mut name,
                    &mut label,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
            }
            let (status, _) = super::file_status_badge(file);
            SelectObject(draw.nmcd.hdc, status_font.into());
            SetTextColor(
                draw.nmcd.hdc,
                super::file_status_color(theme, file.change_status()),
            );
            let status_rect = RECT {
                left: indicator_left,
                right: indicator_left + indicator_width,
                ..label
            };
            let mut status_metrics = TEXTMETRICW::default();
            let _ = GetTextMetricsW(draw.nmcd.hdc, &mut status_metrics);
            let status_y = status_rect.top
                + ((status_rect.bottom - status_rect.top - status_metrics.tmHeight) / 2).max(0);
            let status_text = [status as u16];
            let mut status_extent = windows::Win32::Foundation::SIZE::default();
            let _ = GetTextExtentPoint32W(draw.nmcd.hdc, &status_text, &mut status_extent);
            let status_x = status_rect.right - status_extent.cx - (2.0 * scale).round() as i32;
            let _ = TextOutW(draw.nmcd.hdc, status_x, status_y, &status_text);
            SelectObject(draw.nmcd.hdc, previous);
            Ok(())
        }
    }

    pub(super) unsafe fn control_color(dc: HDC, surface: bool, palette: Palette) -> isize {
        // SAFETY: WM_CTLCOLOR supplies this live HDC. The returned brush is a GDI stock object.
        unsafe {
            SetTextColor(dc, palette.foreground);
            SetBkColor(dc, palette.surface);
            SetDCBrushColor(
                dc,
                if surface {
                    palette.surface
                } else {
                    palette.background
                },
            );
            GetStockObject(DC_BRUSH).0 as isize
        }
    }

    unsafe fn menu_label<'a>(data: usize) -> &'a MenuLabel {
        // SAFETY: The frame retains Chrome's stable label allocation through menu destruction.
        unsafe { &*(data as *const MenuLabel) }
    }

    pub(super) unsafe fn menu_character(menu: HMENU, key: u16) -> windows::core::Result<LRESULT> {
        // SAFETY: This frame owns the menu. Nonzero item data refers to retained MenuLabel allocations.
        unsafe {
            let count = GetMenuItemCount(Some(menu));
            if count < 0 {
                return Err(windows::core::Error::from_thread());
            }
            let mut matches = Vec::new();
            for position in 0..count as u32 {
                let mut item = MENUITEMINFOW {
                    cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_DATA | MIIM_STATE,
                    ..Default::default()
                };
                GetMenuItemInfoW(menu, position, true, &mut item)?;
                if item.dwItemData == 0 || item.fState.contains(MFS_DISABLED) {
                    continue;
                }
                let mut text = menu_label(item.dwItemData).text.iter().copied();
                while let Some(character) = text.next() {
                    if character == b'&' as u16 {
                        if let Some(character) = text.next() {
                            if character == b'&' as u16 {
                                continue;
                            }
                            if char::from_u32(character as u32)
                                .zip(char::from_u32(key as u32))
                                .is_some_and(|(mnemonic, key)| mnemonic.eq_ignore_ascii_case(&key))
                            {
                                matches.push((position, item.fState.contains(MFS_HILITE)));
                            }
                        }
                        break;
                    }
                }
            }
            if matches.len() == 1 {
                return Ok(LRESULT(((MNC_EXECUTE << 16) | matches[0].0) as isize));
            }
            if let Some(first) = matches.first() {
                let next = matches
                    .iter()
                    .position(|(_, highlighted)| *highlighted)
                    .map_or(0, |index| (index + 1) % matches.len());
                let position = matches.get(next).unwrap_or(first).0;
                return Ok(LRESULT(((MNC_SELECT << 16) | position) as isize));
            }
            Ok(LRESULT((MNC_IGNORE << 16) as isize))
        }
    }

    unsafe fn with_menu_font<T>(
        hwnd: HWND,
        dc: HDC,
        draw: impl FnOnce(&NONCLIENTMETRICSW) -> T,
    ) -> windows::core::Result<T> {
        unsafe {
            let mut metrics = NONCLIENTMETRICSW {
                cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
                ..Default::default()
            };
            windows::Win32::UI::HiDpi::SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&mut metrics as *mut NONCLIENTMETRICSW).cast()),
                0,
                windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd),
            )?;
            let font = CreateFontIndirectW(&metrics.lfMenuFont);
            if font.0.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            let previous = SelectObject(dc, font.into());
            let value = draw(&metrics);
            SelectObject(dc, previous);
            DeleteObject(font.into()).ok()?;
            Ok(value)
        }
    }

    pub(super) unsafe fn measure_menu(
        hwnd: HWND,
        item: &mut MEASUREITEMSTRUCT,
    ) -> windows::core::Result<()> {
        // SAFETY: The frame owns this callback and its Chrome itemData. The acquired DC is released here.
        unsafe {
            let dc = GetDC(Some(hwnd));
            if dc.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            let result = with_menu_font(hwnd, dc, |metrics| {
                let data = menu_label(item.itemData);
                let text = &data.text[..data.text.len() - 1];
                let tab = text.iter().position(|ch| *ch == b'\t' as u16);
                let mut label = text[..tab.unwrap_or(text.len())].to_vec();
                let mut bounds = RECT::default();
                DrawTextW(dc, &mut label, &mut bounds, DT_CALCRECT | DT_SINGLELINE);
                let check = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(
                    SM_CXMENUCHECK,
                    windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd),
                );
                let mut width = bounds.right - bounds.left
                    + ((data.leading_inset_dips * windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd)
                        + 48)
                        / 96) as i32;
                if !data.bar {
                    let mut keys = text[tab.map_or(text.len(), |index| index + 1)..].to_vec();
                    let mut shortcut = RECT::default();
                    if !keys.is_empty() {
                        DrawTextW(
                            dc,
                            &mut keys,
                            &mut shortcut,
                            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                    width += shortcut.right + check * 3;
                }
                item.itemWidth = width as u32;
                item.itemHeight = if data.bar {
                    // The approved application menu band is 27 DIPs high.
                    ((27 * windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) + 48) / 96)
                        .max(metrics.iMenuHeight.max(bounds.bottom) as u32)
                } else {
                    metrics.iMenuHeight.max(bounds.bottom) as u32
                };
            });
            ReleaseDC(Some(hwnd), dc);
            result
        }
    }

    pub(super) unsafe fn draw_menu(
        hwnd: HWND,
        item: &DRAWITEMSTRUCT,
        palette: Palette,
    ) -> windows::core::Result<()> {
        // SAFETY: The owned menu supplies this drawing HDC and live Chrome text allocation.
        unsafe {
            fill(
                item.hDC,
                &item.rcItem,
                if item.itemState.0 & ODS_SELECTED.0 != 0 {
                    palette.selected
                } else {
                    palette.surface
                },
            );
            SetBkMode(item.hDC, TRANSPARENT);
            SetTextColor(
                item.hDC,
                if item.itemState.0 & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0 {
                    palette.muted
                } else {
                    palette.foreground
                },
            );
            with_menu_font(hwnd, item.hDC, |_| {
                let data = menu_label(item.itemData);
                if data.bar {
                    SetTextColor(item.hDC, palette.muted);
                }
                let text = &data.text[..data.text.len() - 1];
                let mut rect = item.rcItem;
                rect.left += ((data.leading_inset_dips
                    * windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd)
                    + 48)
                    / 96) as i32;
                let check = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(
                    SM_CXMENUCHECK,
                    windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd),
                );
                if !data.bar {
                    rect.left += check * 2;
                    rect.right -= check;
                }
                let split = text.iter().position(|ch| *ch == b'\t' as u16);
                let mut label = text[..split.unwrap_or(text.len())].to_vec();
                DrawTextW(
                    item.hDC,
                    &mut label,
                    &mut rect,
                    DT_SINGLELINE
                        | DT_LEFT
                        | DT_VCENTER
                        | if item.itemState.0 & ODS_NOACCEL.0 != 0 {
                            DT_HIDEPREFIX
                        } else {
                            DRAW_TEXT_FORMAT::default()
                        },
                );
                if let Some(tab) = split {
                    let mut keys = text[tab + 1..].to_vec();
                    SetTextColor(item.hDC, palette.muted);
                    DrawTextW(
                        item.hDC,
                        &mut keys,
                        &mut rect,
                        DT_SINGLELINE | DT_RIGHT | DT_VCENTER,
                    );
                }
                if !data.bar && item.itemState.0 & ODS_CHECKED.0 != 0 {
                    let mut check_rect = item.rcItem;
                    check_rect.right = check_rect.left + check * 2;
                    draw_icon(
                        item.hDC,
                        &check_rect,
                        MENU_CHECK,
                        palette.foreground,
                        Theme::Dark,
                        windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd),
                    );
                }
            })
        }
    }

    pub(super) unsafe fn draw_menu_border(
        hwnd: HWND,
        palette: Palette,
    ) -> windows::core::Result<()> {
        // SAFETY: The frame owns the nonclient DC. Coordinates are mapped before drawing.
        unsafe {
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client)?;
            let mut origin = windows::Win32::Foundation::POINT::default();
            ClientToScreen(hwnd, &mut origin).ok()?;
            let mut window = RECT::default();
            GetWindowRect(hwnd, &mut window)?;
            let dc = GetWindowDC(Some(hwnd));
            if dc.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            // DefWindowProc paints this one physical-pixel menu rule outside the client area.
            let top = origin.y - window.top - 1;
            let left = origin.x - window.left;
            let right = left + client.right;
            fill(
                dc,
                &RECT {
                    left,
                    top,
                    right,
                    bottom: top + 1,
                },
                palette.border,
            );
            ReleaseDC(Some(hwnd), dc);
            Ok(())
        }
    }

    // Populates a toolbar control with the canonical TOOLBAR button list.
    // Every button receives an owned string-pool index from TB_ADDSTRINGW so
    // later TB_SETBUTTONINFOW(TBIF_TEXT) updates never index an empty comctl32
    // string pool and corrupt the process heap.
    pub(super) unsafe fn populate_toolbar(
        toolbar: HWND,
        live_offline: bool,
    ) -> windows::core::Result<()> {
        // SAFETY: This STA owns the toolbar. Synchronous messages copy the
        // stack-owned strings and button structs before returning.
        unsafe {
            SendMessageW(
                toolbar,
                TB_BUTTONSTRUCTSIZE,
                Some(WPARAM(std::mem::size_of::<TBBUTTON>())),
                None,
            );
            for &(command, text) in TOOLBAR {
                let text = if command == LIVE && live_offline {
                    "Offline"
                } else {
                    text
                };
                let text: Vec<u16> = text.encode_utf16().chain([0, 0]).collect();
                let string = SendMessageW(
                    toolbar,
                    TB_ADDSTRINGW,
                    Some(WPARAM(0)),
                    Some(LPARAM(text.as_ptr() as isize)),
                )
                .0;
                if string < 0 {
                    return Err(super::invalid_text(
                        "native toolbar string allocation failed",
                    ));
                }
                let button = TBBUTTON {
                    iBitmap: I_IMAGENONE,
                    idCommand: command as i32,
                    fsState: TBSTATE_ENABLED as u8,
                    fsStyle: if command == 0 || command == FLEX_SPACE {
                        BTNS_SEP as u8
                    } else {
                        (BTNS_SHOWTEXT | BTNS_AUTOSIZE) as u8
                    },
                    iString: string,
                    ..Default::default()
                };
                if SendMessageW(
                    toolbar,
                    TB_ADDBUTTONSW,
                    Some(WPARAM(1)),
                    Some(LPARAM((&button as *const TBBUTTON) as isize)),
                )
                .0 == 0
                {
                    return Err(super::invalid_text(
                        "native toolbar button allocation failed",
                    ));
                }
            }
            Ok(())
        }
    }

    pub(super) unsafe fn layout_toolbar(
        toolbar: HWND,
        position: &str,
        open_note_count: usize,
        height: i32,
    ) -> windows::core::Result<i32> {
        // SAFETY: This STA owns the toolbar. Synchronous messages borrow only stack-owned structures.
        unsafe {
            let spacer = TOOLBAR
                .iter()
                .position(|(command, _)| *command == FLEX_SPACE)
                .ok_or_else(|| {
                    super::invalid_text("native toolbar lacks its theme/flexible-space boundary")
                })?;
            let mut client = RECT::default();
            GetClientRect(toolbar, &mut client)?;
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(toolbar);
            SendMessageW(
                toolbar,
                TB_SETINDENT,
                Some(WPARAM((10.0 * dpi as f32 / 96.0).round() as usize)),
                None,
            );
            // A toolbar can add native padding when it processes TB_SETBUTTONSIZE.
            // Use the requested row height, not that adjusted height as feedback.
            let icon_width =
                u16::try_from(height.min(client.bottom - client.top).max(0)).map_err(|_| {
                    super::invalid_text("native icon size exceeds its Win32 coordinate range")
                })?;
            if SendMessageW(
                toolbar,
                TB_SETBUTTONSIZE,
                None,
                Some(LPARAM(((icon_width as isize) << 16) | icon_width as isize)),
            )
            .0 == 0
            {
                return Err(super::invalid_text(
                    "native toolbar control height update failed",
                ));
            }
            for &(command, _) in TOOLBAR.iter().filter(|(command, _)| is_icon(*command)) {
                let info = TBBUTTONINFOW {
                    cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
                    dwMask: TBIF_SIZE | TBIF_STYLE,
                    cx: icon_width,
                    fsStyle: BTNS_SHOWTEXT as u8,
                    ..Default::default()
                };
                if SendMessageW(
                    toolbar,
                    TB_SETBUTTONINFOW,
                    Some(WPARAM(command)),
                    Some(LPARAM(&info as *const _ as isize)),
                )
                .0 == 0
                {
                    return Err(super::invalid_text("native icon layout failed"));
                }
            }
            let dc = GetDC(Some(toolbar));
            if dc.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            let font = HFONT(SendMessageW(toolbar, WM_GETFONT, None, None).0 as *mut _);
            let old = SelectObject(dc, font.into());
            let mut position_size = windows::Win32::Foundation::SIZE::default();
            let mut copy_all_size = windows::Win32::Foundation::SIZE::default();
            let copy_all_count_text = crate::inline_comments::copy_all_badge_text(open_note_count);
            let measured = (|| {
                if let Some(count_text) = copy_all_count_text.as_deref() {
                    GetTextExtentPoint32W(
                        dc,
                        &count_text.encode_utf16().collect::<Vec<_>>(),
                        &mut copy_all_size,
                    )
                    .ok()?;
                }
                GetTextExtentPoint32W(
                    dc,
                    &position.encode_utf16().collect::<Vec<_>>(),
                    &mut position_size,
                )
                .ok()
            })();
            SelectObject(dc, old);
            ReleaseDC(Some(toolbar), dc);
            measured?;
            let scale = dpi as f32 / 96.0;
            let reviewed_button = TBBUTTONINFOW {
                cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
                dwMask: TBIF_SIZE | TBIF_STYLE,
                cx: icon_width,
                fsStyle: BTNS_SHOWTEXT as u8,
                ..Default::default()
            };
            if SendMessageW(
                toolbar,
                TB_SETBUTTONINFOW,
                Some(WPARAM(REVIEWED)),
                Some(LPARAM(&reviewed_button as *const _ as isize)),
            )
            .0 == 0
            {
                return Err(super::invalid_text("native reviewed icon layout failed"));
            }
            let copy_all_width = if open_note_count > 0 {
                i32::from(icon_width) + copy_all_size.cx + (8.0 * scale).round() as i32
            } else {
                i32::from(icon_width)
            };
            let copy_all_button = TBBUTTONINFOW {
                cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
                dwMask: TBIF_SIZE | TBIF_STYLE,
                cx: u16::try_from(copy_all_width).map_err(|_| {
                    super::invalid_text("native copy-all icon exceeds its coordinate range")
                })?,
                fsStyle: BTNS_SHOWTEXT as u8,
                ..Default::default()
            };
            if SendMessageW(
                toolbar,
                TB_SETBUTTONINFOW,
                Some(WPARAM(super::COPY_ALL_NOTES_COMMAND)),
                Some(LPARAM(&copy_all_button as *const _ as isize)),
            )
            .0 == 0
            {
                return Err(super::invalid_text(
                    "native copy-all label measurement failed",
                ));
            }
            // Measure the whole counter so large change counts keep their space.
            let counter = TBBUTTONINFOW {
                cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
                dwMask: TBIF_SIZE | TBIF_STYLE,
                cx: u16::try_from(position_size.cx + i32::from(icon_width) / 2).map_err(|_| {
                    super::invalid_text("native change position exceeds its coordinate range")
                })?,
                fsStyle: BTNS_SHOWTEXT as u8,
                ..Default::default()
            };
            if SendMessageW(
                toolbar,
                TB_SETBUTTONINFOW,
                Some(WPARAM(CHANGE_POSITION)),
                Some(LPARAM(&counter as *const _ as isize)),
            )
            .0 == 0
            {
                return Err(super::invalid_text(
                    "native change position measurement failed",
                ));
            }
            let set_hidden = |command, hidden| {
                if SendMessageW(
                    toolbar,
                    TB_HIDEBUTTON,
                    Some(WPARAM(command)),
                    Some(LPARAM(isize::from(hidden))),
                )
                .0 == 0
                {
                    Err(super::invalid_text(
                        "native navigation visibility update failed",
                    ))
                } else {
                    Ok(())
                }
            };
            let measure = |index| {
                let mut rect = RECT::default();
                if SendMessageW(
                    toolbar,
                    TB_GETITEMRECT,
                    Some(WPARAM(index)),
                    Some(LPARAM(&mut rect as *mut _ as isize)),
                )
                .0 == 0
                {
                    Err(super::invalid_text("native toolbar measurement failed"))
                } else {
                    Ok(rect)
                }
            };
            let mut space = TBBUTTONINFOW {
                cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
                dwMask: TBIF_BYINDEX | TBIF_SIZE,
                ..Default::default()
            };
            if SendMessageW(
                toolbar,
                TB_SETBUTTONINFOW,
                Some(WPARAM(spacer)),
                Some(LPARAM(&space as *const _ as isize)),
            )
            .0 == 0
            {
                return Err(super::invalid_text(
                    "native toolbar flexible space reset failed",
                ));
            }
            for command in [
                REVIEWED,
                super::COPY_ALL_NOTES_COMMAND,
                super::PREVIOUS_CHANGE_COMMAND,
                CHANGE_POSITION,
                super::NEXT_CHANGE_COMMAND,
                super::PREVIOUS_FILE_COMMAND,
                super::NEXT_FILE_COMMAND,
                PREVIOUS_SOURCE,
                NEXT_SOURCE,
                MORE_NAVIGATION,
                REFRESH,
                LIVE,
            ] {
                set_hidden(
                    command,
                    matches!(
                        command,
                        super::PREVIOUS_FILE_COMMAND
                            | super::NEXT_FILE_COMMAND
                            | PREVIOUS_SOURCE
                            | NEXT_SOURCE
                            | MORE_NAVIGATION
                            | LIVE
                    ),
                )?;
            }
            // Ancillary actions stay in the menus. At narrow widths the change
            // pair and secondary review buttons also collapse based on real
            // native measurements so the right-most Theme control stays inside
            // the client area.
            if measure(TOOLBAR.len() - 1)?.right > client.right {
                set_hidden(MORE_NAVIGATION, false)?;
                for command in [
                    super::PREVIOUS_CHANGE_COMMAND,
                    CHANGE_POSITION,
                    super::NEXT_CHANGE_COMMAND,
                ] {
                    set_hidden(command, true)?;
                }
            }
            if measure(TOOLBAR.len() - 1)?.right > client.right {
                set_hidden(super::COPY_ALL_NOTES_COMMAND, true)?;
            }
            if measure(TOOLBAR.len() - 1)?.right > client.right {
                set_hidden(REVIEWED, true)?;
            }
            let minimum_width = measure(TOOLBAR.len() - 1)?.right;
            let size = (client.right - minimum_width).max(0);
            space.cx = u16::try_from(size).map_err(|_| {
                super::invalid_text("native toolbar width exceeds its Win32 coordinate range")
            })?;
            if SendMessageW(
                toolbar,
                TB_SETBUTTONINFOW,
                Some(WPARAM(spacer)),
                Some(LPARAM(&space as *const _ as isize)),
            )
            .0 == 0
            {
                return Err(super::invalid_text("native toolbar layout failed"));
            }
            Ok(minimum_width)
        }
    }

    fn blend_color(from: COLORREF, to: COLORREF, factor: f32) -> COLORREF {
        let t = factor.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| -> u8 {
            ((a as f32) + (b as f32 - a as f32) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        let from_r = (from.0 & 0xff) as u8;
        let from_g = ((from.0 >> 8) & 0xff) as u8;
        let from_b = ((from.0 >> 16) & 0xff) as u8;
        let to_r = (to.0 & 0xff) as u8;
        let to_g = ((to.0 >> 8) & 0xff) as u8;
        let to_b = ((to.0 >> 16) & 0xff) as u8;
        rgb(mix(from_r, to_r), mix(from_g, to_g), mix(from_b, to_b))
    }

    pub(super) fn refresh_pulse_colors(theme: Theme, phase: u8) -> (COLORREF, COLORREF, COLORREF) {
        let palette = theme.palette();
        let step = match phase % 8 {
            0 => 0.25,
            1 | 7 => 0.44,
            2 | 6 => 0.62,
            3 | 5 => 0.81,
            _ => 1.0,
        };
        let fill_peak = blend_color(
            palette.selected,
            palette.accent,
            if theme == Theme::Dark { 0.22 } else { 0.18 },
        );
        let background = blend_color(palette.surface, fill_peak, step);
        let border = blend_color(palette.border, palette.accent, step);
        let icon = if step >= 0.62 {
            palette.foreground
        } else {
            palette.muted
        };
        (background, border, icon)
    }

    pub(super) struct ToolbarDrawState<'a> {
        pub all: bool,
        pub split: bool,
        pub ignore_whitespace: bool,
        pub show_whitespace: bool,
        pub reviewed: bool,
        pub open_note_count: usize,
        pub position: &'a str,
        pub live: bool,
        pub refresh_loading: bool,
        pub refresh_spinner_phase: u8,
        pub theme: Theme,
    }

    pub(super) unsafe fn toolbar_draw(draw: &NMCUSTOMDRAW, state: ToolbarDrawState<'_>) -> isize {
        let ToolbarDrawState {
            all,
            split,
            ignore_whitespace,
            show_whitespace,
            reviewed,
            open_note_count,
            position,
            live,
            refresh_loading,
            refresh_spinner_phase,
            theme,
        } = state;
        // SAFETY: NM_CUSTOMDRAW supplies this owned toolbar's HDC and item rectangle for this callback.
        unsafe {
            let palette = theme.palette();
            if draw.dwDrawStage == CDDS_PREPAINT {
                fill(draw.hdc, &draw.rc, palette.surface);
                return (CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT) as isize;
            }
            if draw.dwDrawStage == CDDS_POSTPAINT {
                // Native separators bypass item custom draw and otherwise add
                // white 3-D edges over the approved flat toolbar.
                for (index, (command, _)) in TOOLBAR.iter().enumerate() {
                    if !matches!(*command, 0 | FLEX_SPACE) {
                        continue;
                    }
                    let mut rect = RECT::default();
                    if SendMessageW(
                        draw.hdr.hwndFrom,
                        TB_GETITEMRECT,
                        Some(WPARAM(index)),
                        Some(LPARAM(&mut rect as *mut _ as isize)),
                    )
                    .0 != 0
                    {
                        fill(draw.hdc, &rect, palette.surface);
                    }
                }
                let mut client = RECT::default();
                if GetClientRect(draw.hdr.hwndFrom, &mut client).is_ok() {
                    fill(
                        draw.hdc,
                        &RECT {
                            top: client.bottom - 1,
                            ..client
                        },
                        palette.border,
                    );
                }
                return CDRF_DODEFAULT as isize;
            }
            if draw.dwDrawStage != CDDS_ITEMPREPAINT {
                return CDRF_DODEFAULT as isize;
            }
            let command = draw.dwItemSpec;
            let Some((_, text)) = TOOLBAR
                .iter()
                .find(|(id, _)| *id == command && command != 0)
            else {
                return CDRF_DODEFAULT as isize;
            };
            let active = match command {
                CHANGES => !all,
                ALL => all,
                UNIFIED => !split,
                SPLIT => split,
                IGNORE_WHITESPACE => ignore_whitespace,
                SHOW_WHITESPACE => show_whitespace,
                REVIEWED => reviewed,
                LIVE => live,
                _ => false,
            };
            let disabled = draw.uItemState.contains(CDIS_DISABLED) && command != LIVE;
            let segment = matches!(command, CHANGES | ALL | UNIFIED | SPLIT);
            let toggle = matches!(command, IGNORE_WHITESPACE | SHOW_WHITESPACE | REVIEWED);
            let copy_all_active = command == super::COPY_ALL_NOTES_COMMAND && open_note_count > 0;
            let refresh_pulse = (refresh_loading && command == REFRESH)
                .then(|| refresh_pulse_colors(theme, refresh_spinner_phase));
            let background = if let Some((pulse_bg, _, _)) = refresh_pulse {
                pulse_bg
            } else if command == REVIEWED && active {
                if draw.uItemState.contains(CDIS_HOT) {
                    palette.reviewed_selected
                } else {
                    palette.reviewed_bg
                }
            } else if copy_all_active {
                if theme == Theme::Dark {
                    if draw.uItemState.contains(CDIS_HOT) {
                        rgb(64, 46, 26)
                    } else {
                        rgb(46, 33, 20)
                    }
                } else if draw.uItemState.contains(CDIS_HOT) {
                    rgb(254, 235, 200)
                } else {
                    rgb(255, 247, 237)
                }
            } else if active && (segment || toggle) {
                palette.selected
            } else if draw.uItemState.contains(CDIS_HOT) {
                palette.raised
            } else {
                palette.surface
            };
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(draw.hdr.hwndFrom);
            let scale = dpi as f32 / 96.0;
            let mut rect = draw.rc;
            let height = ((if segment { 27.0 } else { 26.0 }) * scale).round() as i32;
            rect.top += ((rect.bottom - rect.top - height) / 2).max(0);
            rect.bottom = (rect.top + height).min(draw.rc.bottom);
            let brush = SelectObject(draw.hdc, GetStockObject(DC_BRUSH));
            let pen = SelectObject(draw.hdc, GetStockObject(DC_PEN));
            SetDCBrushColor(draw.hdc, background);
            SetDCPenColor(
                draw.hdc,
                if let Some((_, pulse_border, _)) = refresh_pulse {
                    pulse_border
                } else if command == CHANGE_POSITION {
                    background
                } else if command == REVIEWED && active {
                    palette.reviewed_border
                } else if copy_all_active {
                    if theme == Theme::Dark {
                        rgb(168, 114, 58)
                    } else {
                        rgb(217, 119, 6)
                    }
                } else {
                    palette.border
                },
            );
            let mut group = rect;
            let pair = match command {
                CHANGES | ALL => Some((CHANGES, ALL)),
                UNIFIED | SPLIT => Some((UNIFIED, SPLIT)),
                _ => None,
            };
            if let Some((first, last)) = pair {
                let mut first_rect = RECT::default();
                let mut last_rect = RECT::default();
                if SendMessageW(
                    draw.hdr.hwndFrom,
                    TB_GETRECT,
                    Some(WPARAM(first)),
                    Some(LPARAM(&mut first_rect as *mut _ as isize)),
                )
                .0 != 0
                    && SendMessageW(
                        draw.hdr.hwndFrom,
                        TB_GETRECT,
                        Some(WPARAM(last)),
                        Some(LPARAM(&mut last_rect as *mut _ as isize)),
                    )
                    .0 != 0
                {
                    group.left = first_rect.left;
                    group.right = last_rect.right;
                }
            }
            let saved = SaveDC(draw.hdc);
            IntersectClipRect(
                draw.hdc,
                draw.rc.left,
                draw.rc.top,
                draw.rc.right,
                draw.rc.bottom,
            );
            let radius = (4.0 * scale).round() as i32;
            let _ = RoundRect(
                draw.hdc,
                group.left,
                group.top,
                group.right,
                group.bottom,
                radius,
                radius,
            );
            if pair.is_some_and(|(first, _)| command == first) {
                fill(
                    draw.hdc,
                    &RECT {
                        left: rect.right - 1,
                        right: rect.right,
                        ..rect
                    },
                    palette.border,
                );
            }
            let restored = RestoreDC(draw.hdc, saved).as_bool();
            SelectObject(draw.hdc, brush);
            SelectObject(draw.hdc, pen);
            if !restored {
                eprintln!("native toolbar RestoreDC failed");
            }
            SetBkMode(draw.hdc, TRANSPARENT);
            let foreground = if let Some((_, _, pulse_icon)) = refresh_pulse {
                pulse_icon
            } else if disabled {
                palette.muted
            } else if command == LIVE && live {
                rgb(46, 160, 67)
            } else if command == REVIEWED && active {
                palette.foreground
            } else if copy_all_active {
                if theme == Theme::Dark {
                    rgb(240, 163, 94)
                } else {
                    rgb(180, 83, 9)
                }
            } else if active && toggle {
                palette.accent
            } else {
                palette.foreground
            };
            SetTextColor(draw.hdc, foreground);
            if active && segment {
                fill(
                    draw.hdc,
                    &RECT {
                        left: rect.left + 1,
                        right: rect.right - 1,
                        top: rect.bottom - 2,
                        bottom: rect.bottom,
                    },
                    palette.accent,
                );
            }
            if is_icon(command) {
                let font =
                    HFONT(SendMessageW(draw.hdr.hwndFrom, WM_GETFONT, None, None).0 as *mut _);
                let previous = SelectObject(draw.hdc, font.into());
                draw_icon(
                    draw.hdc,
                    &rect,
                    command,
                    foreground,
                    theme,
                    windows::Win32::UI::HiDpi::GetDpiForWindow(draw.hdr.hwndFrom),
                );
                SelectObject(draw.hdc, previous);
                return CDRF_SKIPDEFAULT as isize;
            }
            if command == REVIEWED {
                let box_size = (13.0 * scale).round() as i32;
                let box_left = rect.left + (rect.right - rect.left - box_size) / 2;
                let box_top = rect.top + (rect.bottom - rect.top - box_size) / 2;
                let box_rect = RECT {
                    left: box_left,
                    top: box_top,
                    right: box_left + box_size,
                    bottom: box_top + box_size,
                };
                let box_radius = (3.0 * scale).round() as i32;
                let box_brush = SelectObject(draw.hdc, GetStockObject(DC_BRUSH));
                let box_pen = SelectObject(draw.hdc, GetStockObject(DC_PEN));
                if reviewed {
                    SetDCBrushColor(draw.hdc, palette.reviewed_accent);
                    SetDCPenColor(draw.hdc, palette.reviewed_accent);
                } else {
                    SetDCBrushColor(draw.hdc, background);
                    SetDCPenColor(
                        draw.hdc,
                        if disabled {
                            palette.faint
                        } else {
                            palette.muted
                        },
                    );
                }
                let _ = RoundRect(
                    draw.hdc,
                    box_rect.left,
                    box_rect.top,
                    box_rect.right,
                    box_rect.bottom,
                    box_radius,
                    box_radius,
                );
                SelectObject(draw.hdc, box_brush);
                SelectObject(draw.hdc, box_pen);
                if reviewed {
                    draw_checkmark(draw.hdc, &box_rect, rgb(255, 255, 255), scale);
                }
                return CDRF_SKIPDEFAULT as isize;
            }
            if command == super::COPY_ALL_NOTES_COMMAND {
                let icon_color = if disabled {
                    palette.muted
                } else if copy_all_active {
                    if theme == Theme::Dark {
                        rgb(245, 190, 120)
                    } else {
                        rgb(180, 83, 9)
                    }
                } else {
                    palette.foreground
                };
                if open_note_count == 0 {
                    draw_copy_icon(draw.hdc, &rect, icon_color, background, scale);
                } else {
                    let glyph_w = (rect.bottom - rect.top).max(16);
                    let glyph = RECT {
                        left: rect.left + (2.0 * scale).round() as i32,
                        top: rect.top,
                        right: rect.left + glyph_w,
                        bottom: rect.bottom,
                    };
                    draw_copy_icon(draw.hdc, &glyph, icon_color, background, scale);
                    SetTextColor(draw.hdc, icon_color);
                    let font =
                        HFONT(SendMessageW(draw.hdr.hwndFrom, WM_GETFONT, None, None).0 as *mut _);
                    let previous = SelectObject(draw.hdc, font.into());
                    let mut count_rect = RECT {
                        left: glyph.right - (2.0 * scale).round() as i32,
                        top: rect.top,
                        right: rect.right - (4.0 * scale).round() as i32,
                        bottom: rect.bottom,
                    };
                    let mut wide: Vec<u16> = open_note_count.to_string().encode_utf16().collect();
                    DrawTextW(
                        draw.hdc,
                        &mut wide,
                        &mut count_rect,
                        DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
                    );
                    SelectObject(draw.hdc, previous);
                }
                return CDRF_SKIPDEFAULT as isize;
            }
            let text = if command == CHANGE_POSITION {
                position
            } else if command == LIVE && !live {
                "Offline"
            } else {
                text
            };
            // Custom draw runs before the toolbar selects its font for default painting.
            let font = HFONT(SendMessageW(draw.hdr.hwndFrom, WM_GETFONT, None, None).0 as *mut _);
            let previous = SelectObject(draw.hdc, font.into());
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(
                draw.hdc,
                &mut wide,
                &mut rect,
                DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
            );
            SelectObject(draw.hdc, previous);
            CDRF_SKIPDEFAULT as isize
        }
    }

    pub(super) fn is_icon(command: usize) -> bool {
        matches!(
            command,
            CHANGES
                | ALL
                | UNIFIED
                | SPLIT
                | REFRESH
                | IGNORE_WHITESPACE
                | SHOW_WHITESPACE
                | THEME
                | MORE_NAVIGATION
                | PREVIOUS_SOURCE
                | NEXT_SOURCE
                | super::PREVIOUS_FILE_COMMAND
                | super::NEXT_FILE_COMMAND
                | super::PREVIOUS_CHANGE_COMMAND
                | super::NEXT_CHANGE_COMMAND
        )
    }

    const MENU_CHECK: usize = usize::MAX;
    const FILE_ICON: usize = usize::MAX - 1;
    const FOLDER_ICON: usize = usize::MAX - 2;
    const BRANCH_ICON: usize = usize::MAX - 3;
    pub(super) const SEARCH_ICON: usize = usize::MAX - 4;

    pub(super) unsafe fn application_icon() -> windows::core::Result<HICON> {
        let image = icon_image(include_bytes!("../assets/app-dark.ico"), 32)?;
        // SAFETY: The bundled ICO owns these bytes. The caller owns the returned icon.
        unsafe { CreateIconFromResourceEx(image, true, 0x00030000, 32, 32, LR_DEFAULTCOLOR) }
    }

    fn icon_asset(
        command: usize,
        color: COLORREF,
        theme: Theme,
    ) -> windows::core::Result<&'static [u8]> {
        let tone = if color == theme.palette().folder {
            if theme == Theme::Dark {
                0
            } else {
                1
            }
        } else if color == FOREGROUND {
            0
        } else if color == Theme::Light.palette().foreground {
            1
        } else if color == MUTED {
            2
        } else if color == Theme::Light.palette().muted {
            3
        } else {
            return Err(super::invalid_text(
                "native icon palette has no bundled image",
            ));
        };
        macro_rules! asset {
            ($name:literal) => {
                [
                    include_bytes!(concat!("../assets/", $name, "-dark.ico")).as_slice(),
                    include_bytes!(concat!("../assets/", $name, "-light.ico")).as_slice(),
                    include_bytes!(concat!("../assets/", $name, "-muted-dark.ico")).as_slice(),
                    include_bytes!(concat!("../assets/", $name, "-muted-light.ico")).as_slice(),
                ][tone]
            };
        }
        Ok(match command {
            CHANGES => asset!("changes"),
            ALL => asset!("all-lines"),
            UNIFIED => asset!("unified"),
            SPLIT => asset!("split"),
            super::PREVIOUS_CHANGE_COMMAND => asset!("arrow-up"),
            super::NEXT_CHANGE_COMMAND => asset!("arrow-down"),
            super::PREVIOUS_FILE_COMMAND => asset!("arrow-left"),
            super::NEXT_FILE_COMMAND => asset!("arrow-right"),
            PREVIOUS_SOURCE => asset!("chevron-left"),
            NEXT_SOURCE => asset!("chevron-right"),
            MORE_NAVIGATION => asset!("more"),
            REFRESH => asset!("refresh"),
            FILE_ICON => asset!("file"),
            FOLDER_ICON => asset!("folder"),
            BRANCH_ICON => asset!("branch"),
            SEARCH_ICON => asset!("search"),
            MENU_CHECK => asset!("check"),
            THEME if theme == Theme::Dark => asset!("sun"),
            THEME => asset!("moon"),
            _ => return Err(super::invalid_text("native command has no bundled icon")),
        })
    }

    fn icon_image(asset: &[u8], size: i32) -> windows::core::Result<&[u8]> {
        let invalid = || super::invalid_text("native bundled ICO directory is invalid");
        if asset.get(..4) != Some(&[0, 0, 1, 0]) {
            return Err(invalid());
        }
        let count = u16::from_le_bytes(
            asset
                .get(4..6)
                .ok_or_else(invalid)?
                .try_into()
                .map_err(|_| invalid())?,
        ) as usize;
        let mut best = None;
        for index in 0..count {
            let entry = asset
                .get(6 + index * 16..6 + (index + 1) * 16)
                .ok_or_else(invalid)?;
            let width = if entry[0] == 0 {
                256
            } else {
                i32::from(entry[0])
            };
            let distance = (width - size).abs();
            let length =
                u32::from_le_bytes(entry[8..12].try_into().map_err(|_| invalid())?) as usize;
            let offset =
                u32::from_le_bytes(entry[12..16].try_into().map_err(|_| invalid())?) as usize;
            let image = asset
                .get(offset..offset.checked_add(length).ok_or_else(invalid)?)
                .ok_or_else(invalid)?;
            if best
                .as_ref()
                .is_none_or(|(previous, _)| distance < *previous)
            {
                best = Some((distance, image));
            }
        }
        best.map(|(_, image)| image).ok_or_else(invalid)
    }

    pub(super) unsafe fn draw_icon(
        dc: HDC,
        rect: &RECT,
        command: usize,
        color: COLORREF,
        theme: Theme,
        dpi: u32,
    ) {
        // SAFETY: Win32 copies the bundled image. The callback owns the HDC and releases its HICON.
        let result = unsafe {
            (|| -> windows::core::Result<()> {
                if matches!(command, IGNORE_WHITESPACE | SHOW_WHITESPACE) {
                    let label = if command == IGNORE_WHITESPACE {
                        "\u{2248}"
                    } else {
                        "a\u{00b7}b"
                    };
                    SetTextColor(dc, color);
                    let mut bounds = *rect;
                    let mut text: Vec<_> = label.encode_utf16().collect();
                    DrawTextW(
                        dc,
                        &mut text,
                        &mut bounds,
                        DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
                    );
                    return Ok(());
                }
                // Exact reference image dimensions, scaled to the drawing DC's DPI.
                let size = ((15 * dpi + 48) / 96) as i32;
                let image = icon_image(icon_asset(command, color, theme)?, size)?;
                let icon =
                    CreateIconFromResourceEx(image, true, 0x00030000, size, size, LR_DEFAULTCOLOR)?;
                let drawn = DrawIconEx(
                    dc,
                    (rect.left + rect.right - size) / 2,
                    (rect.top + rect.bottom - size) / 2,
                    icon,
                    size,
                    size,
                    0,
                    None,
                    DI_NORMAL,
                );
                DestroyIcon(icon)?;
                drawn
            })()
        };
        if let Err(error) = result {
            eprintln!("native bundled icon drawing failed: {error}");
            unsafe {
                PostQuitMessage(1);
            }
        }
    }

    pub(super) fn shortcut_command(
        message: u32,
        wparam: usize,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) -> Option<usize> {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        if !matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN) {
            return None;
        }
        let command = match wparam {
            0x4c if ctrl && shift && !alt => THEME,
            0x52 if ctrl && shift && !alt => RESET_POSITION,
            0x46 if ctrl && !alt && !shift => FIND_IN_FILE,
            0x50 if ctrl => FIND,
            0xdc if ctrl => super::SPLIT_COMMAND,
            key if key == VK_F3.0 as usize && !ctrl && !alt => {
                if shift {
                    FIND_PREVIOUS
                } else {
                    FIND_NEXT
                }
            }
            key if key == VK_F5.0 as usize => REFRESH,
            key if key == VK_F7.0 as usize => {
                if shift {
                    super::PREVIOUS_CHANGE_COMMAND
                } else {
                    super::NEXT_CHANGE_COMMAND
                }
            }
            key if key == VK_UP.0 as usize && alt => super::PREVIOUS_FILE_COMMAND,
            key if key == VK_DOWN.0 as usize && alt => super::NEXT_FILE_COMMAND,
            key if key == VK_LEFT.0 as usize && alt => PREVIOUS_SOURCE,
            key if key == VK_RIGHT.0 as usize && alt => NEXT_SOURCE,
            _ => return None,
        };
        Some(command)
    }

    pub(super) unsafe fn shortcut(message: &MSG, frame: HWND) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        // SAFETY: The publishing STA dispatches its live MSG to its owned frame without retaining pointers.
        unsafe {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let Some(command) =
                shortcut_command(message.message, message.wParam.0, ctrl, alt, shift)
            else {
                return false;
            };
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(command)), Some(LPARAM(0)));
            true
        }
    }
}

#[cfg(test)]
#[path = "../tests/support/test_resource.rs"]
mod renderer_test_resource;

const SPLIT_COMMAND: usize = 1;
const PREVIOUS_FILE_COMMAND: usize = 2;
const NEXT_FILE_COMMAND: usize = 3;
const COPY_COMMAND: usize = 4;
const SELECT_ALL_COMMAND: usize = 5;
const PREVIOUS_CHANGE_COMMAND: usize = 7;
const NEXT_CHANGE_COMMAND: usize = 8;
const ASSIGN_FILE_COMMAND: usize = 9;
const REVERT_FILE_COMMAND: usize = 13;
const ACTION_STATUS_CONTROL: usize = 14;
// winuser.h: SS_OWNERDRAW | SS_NOPREFIX | SS_NOTIFY. SS_NOTIFY lets the
// status tooltip receive mouse events. These styles are not in the bindings.
const STATUS_STYLE: WINDOW_STYLE = WINDOW_STYLE(0x000d | 0x0080 | 0x0100);
const ASSIGN_LINE_COMMAND: usize = 15;
pub(crate) const ACTION_LINE_CONTROL: usize = 16;
const REVERT_CL_COMMAND: usize = 17;
const SUBMIT_CL_COMMAND: usize = 18;
const RESOLVE_FILE_COMMAND: usize = 19;
const RESOLVE_CHUNK_COMMAND: usize = 20;
const MERGE_REFERENCE_CONTROL: usize = 21;
const MERGE_CHUNK_CONTROL: usize = 22;
const MERGE_PREVIEW_CONTROL: usize = 23;
const HISTORY_SOURCE_CONTROL: usize = 24;
const STAGE_OURS_COMMAND: usize = 25;
const STAGE_THEIRS_COMMAND: usize = 26;
const STAGE_BASE_COMMAND: usize = 27;
const STAGE_BOTH_OURS_FIRST_COMMAND: usize = 28;
const STAGE_BOTH_THEIRS_FIRST_COMMAND: usize = 29;
const UNDO_STAGED_COMMAND: usize = 30;
const DISCARD_STAGED_COMMAND: usize = 31;
const EDIT_RESULT_COMMAND: usize = 32;
const CONTINUE_MERGE_COMMAND: usize = 33;
const ABORT_MERGE_COMMAND: usize = 34;
pub(crate) const APPLY_ACTION_COMMAND: usize = 10;
pub(crate) const CANCEL_ACTION_COMMAND: usize = 11;
pub(crate) const ACTION_INPUT_CONTROL: usize = 12;
const BLAME_OLD_COMMAND: usize = 41;
const BLAME_NEW_COMMAND: usize = 42;
const POST_NOTE_COMMAND: usize = 43;
const REPLY_NOTE_COMMAND: usize = 44;
pub(crate) const CLOSE_REVIEW_COMMAND: usize = 45;
const REVIEW_THREAD_CONTROL: usize = 46;
const REVIEW_INPUT_CONTROL: usize = 47;
pub(crate) const REVIEW_TEXT_CONTROL: usize = 48;
const COPY_ALL_NOTES_COMMAND: usize = 49;
const MERGE_PANE_OURS_CONTROL: usize = 50;
const MERGE_PANE_BASE_CONTROL: usize = 51;
const MERGE_PANE_THEIRS_CONTROL: usize = 52;
const RESOLVE_THREAD_COMMAND: usize = 53;
const ABANDON_THREAD_COMMAND: usize = 54;
const RELEASE_THREAD_COMMAND: usize = 55;
const REVIEW_SIDE_CONTROL: usize = 56;
const REVIEW_RANGE_CONTROL: usize = 57;
const ADD_COMMENT_COMMAND: usize = 58;
const REVERT_CHUNK_COMMAND: usize = 59;
const TREE_COPY_PATH_COMMAND: usize = 60;
const INLINE_EDIT_CONTROL: usize = 61;
const INLINE_EDIT_SUBMIT_MSG: u32 = WM_USER + 22;
const INLINE_EDIT_CANCEL_MSG: u32 = WM_USER + 23;

static WORKER_EXITED: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
static MODAL_ENTERED: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);
#[cfg(not(test))]
static CLIPBOARD_ACCESS: Mutex<()> = Mutex::new(());
#[cfg(test)]
static TEST_CLIPBOARD_TEXT: Mutex<String> = Mutex::new(String::new());

pub fn capture_owned_modal_entered() -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    *MODAL_ENTERED.lock().expect("owned modal entered hook") = Some(tx);
    rx
}

fn signal_owned_modal_entered() {
    if let Ok(guard) = MODAL_ENTERED.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(());
        }
    }
}

fn worker_has_exited() -> bool {
    WORKER_EXITED
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|flag| flag.load(Ordering::SeqCst)))
        .unwrap_or(false)
}

struct WorkerExitGuard {
    stop: HANDLE,
    duplicated: HANDLE,
    join: Option<JoinHandle<()>>,
}

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        // SAFETY: stop remains a valid event until CloseHandle below.
        unsafe {
            let _ = SetEvent(self.stop);
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        unsafe {
            let _ = CloseHandle(self.stop);
            let _ = CloseHandle(self.duplicated);
        }
        if let Ok(mut guard) = WORKER_EXITED.lock() {
            *guard = None;
        }
    }
}

fn duplicate_thread_handle(source: HANDLE) -> Result<HANDLE, String> {
    let mut duplicated = HANDLE::default();
    // SAFETY: Current process handles are live; the duplicate is owned by the caller.
    unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            source,
            GetCurrentProcess(),
            &mut duplicated,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(duplicated)
}

fn start_worker_exit_guard(
    worker: HANDLE,
    ui_thread: u32,
    frame: HWND,
) -> Result<WorkerExitGuard, String> {
    let duplicated = duplicate_thread_handle(worker)?;
    // SAFETY: Unnamed manual-reset event is owned by this guard.
    let stop = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
        .map_err(|error| error.to_string())?;
    let flag = Arc::new(AtomicBool::new(false));
    *WORKER_EXITED.lock().map_err(|error| error.to_string())? = Some(flag.clone());
    let duplicated_bits = duplicated.0 as isize;
    let stop_bits = stop.0 as isize;
    let frame_bits = frame.0 as isize;
    let join = std::thread::Builder::new()
        .name("soda-native-worker-exit-guard".to_owned())
        .spawn(move || {
            let duplicated = HANDLE(duplicated_bits as *mut c_void);
            let stop = HANDLE(stop_bits as *mut c_void);
            let frame = HWND(frame_bits as *mut c_void);
            let handles = [duplicated, stop];
            // SAFETY: Numeric HANDLE copies are the same kernel objects. They stay open until Drop joins.
            let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            if wait == WAIT_OBJECT_0 {
                flag.store(true, Ordering::SeqCst);
                unsafe {
                    dismiss_owned_modals_and_close(ui_thread, frame);
                }
            }
        })
        .map_err(|error| {
            unsafe {
                let _ = CloseHandle(stop);
                let _ = CloseHandle(duplicated);
            }
            error.to_string()
        })?;
    Ok(WorkerExitGuard {
        stop,
        duplicated,
        join: Some(join),
    })
}

unsafe fn dismiss_owned_modals_and_close(ui_thread: u32, frame: HWND) {
    // SAFETY: Observer posts only. STA still owns HWND lifetime and destruction.
    let _ = EndMenu();
    let _ = PostMessageW(Some(frame), WM_CANCELMODE, WPARAM(0), LPARAM(0));
    let _ = EnumThreadWindows(
        ui_thread,
        Some(close_owned_thread_window),
        LPARAM(frame.0 as isize),
    );
    let _ = PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0));
}

unsafe extern "system" fn close_owned_thread_window(
    hwnd: HWND,
    _lparam: LPARAM,
) -> windows::core::BOOL {
    let mut class = [0u16; 64];
    let count = GetClassNameW(hwnd, &mut class);
    if count > 0 {
        let class = String::from_utf16_lossy(&class[..count as usize]);
        if class == "#32770" {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    let _ = PostMessageW(Some(hwnd), WM_CANCELMODE, WPARAM(0), LPARAM(0));
    windows::core::BOOL(1)
}

pub fn request_owned_context_menu() -> Result<(), String> {
    unsafe {
        let frame = FindWindowW(w!("SodaNativeReview"), w!("sd vdiff"))
            .map_err(|error| error.to_string())?;
        let pane = FindWindowExW(Some(frame), None, w!("SodaNativeDiffPane"), PCWSTR::null())
            .map_err(|error| error.to_string())?;
        PostMessageW(Some(pane), WM_CONTEXTMENU, WPARAM(0), LPARAM(-1))
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CommandAvailability {
    previous_file: bool,
    next_file: bool,
    copy: bool,
    select_all: bool,
    split: bool,
}

fn command_availability(
    file_count: usize,
    selected: usize,
    has_source: bool,
    has_selection: bool,
) -> CommandAvailability {
    CommandAvailability {
        previous_file: selected > 0,
        next_file: file_count > 0 && selected + 1 < file_count,
        copy: has_source && has_selection,
        select_all: has_source,
        split: true,
    }
}
const RANGE_SCROLL_MESSAGE: u32 = WM_APP;
const LIVE_ADOPT_MESSAGE: u32 = WM_APP + 2;
const REFRESH_SPINNER_TIMER_ID: usize = 0x5d_f1;
const REFRESH_SPINNER_TIMER_MS: u32 = 80;

pub enum LiveCommand {
    Select {
        index: usize,
        generation: u64,
    },
    AcknowledgeNavigation {
        command_id: String,
        applied: bool,
        error: Option<String>,
    },
    Shutdown,
}

#[derive(Clone)]
struct PendingNavigationApply {
    generation: u64,
    command_id: String,
    line: Option<u64>,
    row: Option<usize>,
    source_identity: Option<SourceIdentity>,
    file_identity: Option<(String, String)>,
    binding_revision: Option<u64>,
    inventory_revision: Option<u64>,
}

pub struct LiveRuntime {
    pub generation: u64,
    pub commands: std::sync::mpsc::Sender<LiveCommand>,
    pub pending: std::sync::Arc<std::sync::Mutex<VecDeque<ViewerAdopt>>>,
    pub active_file_identity: Option<(String, String)>,
    pub file_identities: Vec<(String, String)>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum SourceIdentity {
    WorkingSet,
    History { oid: String },
    Unspecified,
}

#[derive(Debug)]
pub enum SourceLiveCommand {
    RefreshHistory,
    Refresh,
    AgentRequest {
        request: soda_ui_contract::NativeAgentRequest,
        reply: mpsc::Sender<Result<String, String>>,
    },
    ReviewContext {
        owner: NativeActionOwner,
        action: soda_ui_contract::NativeContextAction,
        reply: mpsc::Sender<NativeContextReply>,
    },
    FileAction {
        owner: NativeActionOwner,
        context: Option<Box<NativeActionContext>>,
        action: NativeFileAction,
        reply: mpsc::Sender<NativeActionReply>,
    },
    Select {
        index: usize,
        generation: u64,
        source_identity: SourceIdentity,
        file_identity: Option<(String, String)>,
        binding_revision: u64,
        inventory_revision: u64,
    },
    AcknowledgeNavigation {
        command_id: String,
        applied: bool,
        error: Option<String>,
        source_identity: SourceIdentity,
        file_identity: Option<(String, String)>,
        binding_revision: u64,
        inventory_revision: u64,
    },
    RequestHistory {
        oid: String,
        source_identity: SourceIdentity,
        binding_revision: u64,
        inventory_revision: u64,
        generation: u64,
    },
    RestoreWorkingSet {
        source_identity: SourceIdentity,
        binding_revision: u64,
        inventory_revision: u64,
        generation: u64,
    },
    Shutdown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeActionOwner {
    pub source_identity: SourceIdentity,
    pub generation: u64,
    pub binding_revision: u64,
    pub inventory_revision: u64,
    pub file: String,
    pub changelist: String,
    pub old_content: String,
    pub new_content: String,
}

#[derive(Debug)]
pub struct NativeActionReply {
    pub owner: NativeActionOwner,
    pub result: NativeActionResult,
    pub inspection: bool,
}

#[derive(Debug)]
pub struct NativeContextReply {
    pub owner: NativeActionOwner,
    pub result: Result<soda_ui_contract::NativeContextView, String>,
    pub mutation: bool,
    pub applied: bool,
    pub composer: bool,
}

impl NativeActionOwner {
    fn same_target(&self, other: &Self) -> bool {
        self.source_identity == other.source_identity
            && self.binding_revision == other.binding_revision
            && self.file == other.file
            && self.changelist == other.changelist
            && self.old_content == other.old_content
            && self.new_content == other.new_content
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum NativeActionPrompt {
    Assign,
    AssignLine,
    Revert,
    RevertChangelist,
    SubmitChangelist,
    ResolveFile,
    ResolveChunk,
}

impl NativeActionPrompt {
    fn is_merge(self) -> bool {
        matches!(self, Self::ResolveFile | Self::ResolveChunk)
    }
}

impl From<LiveCommand> for SourceLiveCommand {
    fn from(command: LiveCommand) -> Self {
        match command {
            LiveCommand::Select { index, generation } => Self::Select {
                index,
                generation,
                source_identity: SourceIdentity::Unspecified,
                file_identity: None,
                binding_revision: 0,
                inventory_revision: 0,
            },
            LiveCommand::AcknowledgeNavigation {
                command_id,
                applied,
                error,
            } => Self::AcknowledgeNavigation {
                command_id,
                applied,
                error,
                source_identity: SourceIdentity::Unspecified,
                file_identity: None,
                binding_revision: 0,
                inventory_revision: 0,
            },
            LiveCommand::Shutdown => Self::Shutdown,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceViewerAdopt {
    pub actions_enabled: bool,
    pub navigation_row: Option<usize>,
    pub merge_files: Vec<soda_ui_contract::NativeMergeAvailability>,
    pub merge_transaction: Option<soda_ui_contract::NativeMergeTransaction>,
    pub inline_notes: soda_ui_contract::NativeInlineNotesSnapshot,
    pub adopt: ViewerAdopt,
    pub sources: Vec<soda_ui_contract::NativeSourceEntry>,
    pub source_identity: SourceIdentity,
    pub bound_oid: Option<String>,
    pub pending_oid: Option<String>,
    pub binding_revision: u64,
    pub inventory_revision: u64,
}

pub struct SourceRuntime {
    pub generation: u64,
    pub commands: std::sync::mpsc::Sender<SourceLiveCommand>,
    pub pending: std::sync::Arc<std::sync::Mutex<VecDeque<SourceViewerAdopt>>>,
    pub active_file_identity: Option<(String, String)>,
    pub file_identities: Vec<(String, String)>,
    pub sources: Vec<soda_ui_contract::NativeSourceEntry>,
    pub source_identity: SourceIdentity,
    pub bound_oid: Option<String>,
    pub binding_revision: u64,
    pub inventory_revision: u64,
}

enum LiveBridge {
    Legacy(LiveRuntime),
    Sources(SourceRuntime),
}

impl LiveBridge {
    fn generation(&self) -> u64 {
        match self {
            Self::Legacy(runtime) => runtime.generation,
            Self::Sources(runtime) => runtime.generation,
        }
    }

    fn active_file_identity(&self) -> Option<(String, String)> {
        match self {
            Self::Legacy(runtime) => runtime.active_file_identity.clone(),
            Self::Sources(runtime) => runtime.active_file_identity.clone(),
        }
    }

    fn file_identities(&self) -> Vec<(String, String)> {
        match self {
            Self::Legacy(runtime) => runtime.file_identities.clone(),
            Self::Sources(runtime) => runtime.file_identities.clone(),
        }
    }

    fn send_live(&self, command: LiveCommand) -> Result<(), String> {
        match self {
            Self::Legacy(runtime) => runtime
                .commands
                .send(command)
                .map_err(|error| error.to_string()),
            Self::Sources(runtime) => runtime
                .commands
                .send(SourceLiveCommand::from(command))
                .map_err(|error| error.to_string()),
        }
    }

    fn send_source(&self, command: SourceLiveCommand) -> Result<(), String> {
        match self {
            Self::Sources(runtime) => runtime
                .commands
                .send(command)
                .map_err(|error| error.to_string()),
            Self::Legacy(_) => {
                Err("soda: live native vdiff has no history source selector.".to_owned())
            }
        }
    }

    fn drain_adopts(&self) -> Result<Vec<(ViewerAdopt, Option<SourceViewerAdopt>)>, String> {
        match self {
            Self::Legacy(runtime) => Ok(runtime
                .pending
                .lock()
                .map_err(|error| error.to_string())?
                .drain(..)
                .map(|adopt| (adopt, None))
                .collect()),
            Self::Sources(runtime) => Ok(runtime
                .pending
                .lock()
                .map_err(|error| error.to_string())?
                .drain(..)
                .map(|adopt| (adopt.adopt.clone(), Some(adopt)))
                .collect()),
        }
    }
}

pub fn current_ui_thread() -> u32 {
    unsafe { GetCurrentThreadId() }
}

pub fn ensure_ui_message_queue() {
    let mut message = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
    }
}

pub fn wake_ui_thread(thread_id: u32) -> Result<(), String> {
    unsafe {
        PostThreadMessageW(thread_id, LIVE_ADOPT_MESSAGE, WPARAM(0), LPARAM(0))
            .map_err(|error| error.to_string())
    }
}

#[derive(Clone, Copy)]
struct Selection {
    start: usize,
    end: usize,
    side: bool,
    whole_source: bool,
}

// COM layouts are owned and used only by State's STA. The synchronized viewport
// contains scalar body bounds, never a layout interface.
#[derive(Clone)]
struct LayoutRun {
    layout: IDWriteTextLayout,
    text: Rc<TextSnapshot>,
    start: usize,
    body: usize,
    side: bool,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    terminator: String,
    selectable: bool,
    changed_words: Vec<Range<usize>>,
}

impl LayoutRun {
    fn body_bounds(&self) -> BodyBounds {
        BodyBounds {
            start: self.start + self.body,
            end: self.start + self.text.text().len(),
        }
    }

    fn rectangles(
        &self,
        start: usize,
        end: usize,
    ) -> windows::core::Result<Vec<DWRITE_HIT_TEST_METRICS>> {
        let bounds = self.body_bounds();
        let start = start.max(bounds.start);
        let end = end.min(bounds.end);
        if start >= end {
            return Ok(Vec::new());
        }
        let body = TextSnapshot::new(self.text.text()[self.body..].to_owned());
        let first = body
            .to_utf16(Utf8Offset(start - self.start - self.body))
            .map_err(|e| invalid_text(e.to_string()))?
            .0;
        let last = body
            .to_utf16(Utf8Offset(end - self.start - self.body))
            .map_err(|e| invalid_text(e.to_string()))?
            .0;
        let first = u32::try_from(first).map_err(|e| invalid_text(e.to_string()))?;
        let length =
            u32::try_from(last - first as usize).map_err(|e| invalid_text(e.to_string()))?;
        // First call obtains the exact native buffer requirement; insufficient
        // buffer is expected only for that sizing call, not hidden on the fill call.
        // SAFETY: The retained layout and length-checked offsets belong to this STA.
        unsafe {
            let mut count = 0;
            let measured = self
                .layout
                .HitTestTextRange(first, length, self.x, self.y, None, &mut count);
            if let Err(error) = measured {
                if error.code() != windows::core::HRESULT(0x8007007au32 as i32) {
                    return Err(error);
                }
            }
            let mut metrics = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
            self.layout.HitTestTextRange(
                first,
                length,
                self.x,
                self.y,
                Some(&mut metrics),
                &mut count,
            )?;
            metrics.truncate(count as usize);
            Ok(metrics)
        }
    }
}

#[derive(Clone, Copy)]
struct BodyBounds {
    start: usize,
    end: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct DocumentOwner {
    source: SourceIdentity,
    binding: u64,
    inventory: u64,
}

impl DocumentOwner {
    fn same_binding(&self, other: &Self) -> bool {
        self.source == other.source && self.binding == other.binding
    }
}

#[cfg(any(test, feature = "test-probe"))]
#[repr(C)]
struct NativeCopyData {
    dw_data: usize,
    cb_data: u32,
    lp_data: *mut c_void,
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Created after successful STA initialization and dropped on that thread after COM objects.
        unsafe { CoUninitialize() };
    }
}

struct Frame(HWND, Rc<RefCell<Option<String>>>);
impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: This owner destroys only its own frame, if WM_CLOSE has not already destroyed it.
        unsafe {
            if IsWindow(Some(self.0)).as_bool() {
                if let Err(error) = DestroyWindow(self.0) {
                    *self.1.borrow_mut() = Some(format!("native frame cleanup failed: {error}"));
                }
            }
        }
    }
}

struct ControlTooltips {
    window: Frame,
    text: RefCell<Vec<u16>>,
}

struct ControlFont(
    windows::Win32::Graphics::Gdi::HFONT,
    Rc<RefCell<Option<String>>>,
);
impl Drop for ControlFont {
    fn drop(&mut self) {
        // SAFETY: The controls have stopped using this exclusively owned font.
        let result = unsafe { windows::Win32::Graphics::Gdi::DeleteObject(self.0.into()).ok() };
        if let Err(error) = result {
            *self.1.borrow_mut() = Some(format!("native control font cleanup failed: {error}"));
        }
    }
}

struct Classes(HINSTANCE, Vec<PCWSTR>, Rc<RefCell<Option<String>>>);

struct ApplicationIcon(HICON, Rc<RefCell<Option<String>>>);
impl Drop for ApplicationIcon {
    fn drop(&mut self) {
        // SAFETY: The registered classes and their windows have been destroyed.
        if let Err(error) = unsafe { DestroyIcon(self.0) } {
            *self.1.borrow_mut() = Some(format!("native application icon cleanup failed: {error}"));
        }
    }
}
impl Drop for Classes {
    fn drop(&mut self) {
        // SAFETY: Class names are static. This guard drops after all windows of these classes.
        unsafe {
            for name in self.1.iter().rev() {
                if let Err(error) = UnregisterClassW(*name, Some(self.0)) {
                    *self.2.borrow_mut() = Some(format!("native class cleanup failed: {error}"));
                }
            }
        }
    }
}

struct Menu(Option<HMENU>, Rc<RefCell<Option<String>>>);
impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: A detached menu is owned here until SetMenu transfers ownership to the frame.
        unsafe {
            if let Some(menu) = self.0.take() {
                if let Err(error) = DestroyMenu(menu) {
                    *self.1.borrow_mut() = Some(format!("native menu cleanup failed: {error}"));
                }
            }
        }
    }
}

type RendererDiagnostic = dyn Fn(&str) -> Result<(), String>;

struct LiveObserve<'a> {
    stage: &'a str,
    hwnd: HWND,
    command_id: Option<&'a str>,
    generation: u64,
    presentation: u64,
    document_chars: usize,
    split: bool,
    scroll_y: i32,
    range: Option<(usize, usize)>,
    dest_start: Option<usize>,
    detail: Option<&'a str>,
}

fn emit_live_observe(
    diagnostic: &Rc<RendererDiagnostic>,
    observe: LiveObserve<'_>,
) -> windows::core::Result<()> {
    let range = observe.range.map_or_else(
        || "none".to_owned(),
        |(start, end)| format!("{start}-{end}"),
    );
    let dest = observe
        .dest_start
        .map_or_else(|| "none".to_owned(), |start| start.to_string());
    let cmd = observe.command_id.unwrap_or("");
    let view = if observe.split { "split" } else { "unified" };
    let detail = observe.detail.unwrap_or("");
    diagnostic.as_ref()(&format!(
        "native live-observe: stage={} pid={} hwnd={} cmd={cmd} generation={} presentation={} documentChars={} view={view} scroll_y={} range={range} destStart={dest}{detail}",
        observe.stage,
        std::process::id(),
        observe.hwnd.0 as usize,
        observe.generation,
        observe.presentation,
        observe.document_chars,
        observe.scroll_y,
    ))
    .map_err(|message| {
        windows::core::Error::new(
            windows::Win32::Foundation::E_FAIL,
            format!("native live-observe diagnostic failed: {message}"),
        )
    })
}

fn live_identity_label(identity: Option<&(String, String)>) -> String {
    match identity {
        Some((path, cl)) => format!("({path},{cl})"),
        None => "none".to_owned(),
    }
}

fn live_identity_at(identities: &[(String, String)], index: usize) -> String {
    match identities.get(index) {
        Some((path, cl)) => format!("({path},{cl})"),
        None => "missing".to_owned(),
    }
}

fn live_identity_list(identities: &[(String, String)]) -> String {
    if identities.is_empty() {
        return "empty".to_owned();
    }
    identities
        .iter()
        .map(|(path, cl)| format!("({path},{cl})"))
        .collect::<Vec<_>>()
        .join(";")
}

fn live_notice_kind(notice: Option<&str>) -> &'static str {
    match notice {
        Some(text) if text.starts_with("Loading —") => "loading",
        Some(text) if text.starts_with("Source error") => "error",
        Some(_) => "notice",
        None => "none",
    }
}

fn shell_status_message(text: &str) -> &str {
    // Older captured notices can still carry a patch after their reason.
    // Keep that storage payload out of both status and its details dialog.
    text.find("Captured patch only — ")
        .and_then(|start| text[start..].find("\n\n").map(|end| &text[..start + end]))
        .unwrap_or(text)
}

#[derive(PartialEq)]
struct StatusFootprintKey {
    width: i32,
    dpi: (u32, u32),
    font: isize,
}

struct StatusFootprint {
    key: StatusFootprintKey,
    height: i32,
}

struct State {
    frame: HWND,
    repository: Option<std::path::PathBuf>,
    files: RefCell<Vec<TextFile>>,
    selected: Cell<usize>,
    selected_change: Cell<Option<usize>>,
    split: Cell<bool>,
    tree: HWND,
    tree_items: RefCell<Vec<HTREEITEM>>,
    tree_rows: RefCell<Vec<shell::TreeRow>>,
    file_navigation: RefCell<Vec<FileNavigation>>,
    toolbar: HWND,
    control_tooltips: RefCell<Option<ControlTooltips>>,
    pane_tooltip_text: RefCell<Option<String>>,
    chrome: shell::Chrome,
    all_lines: Cell<bool>,
    ignore_whitespace: Cell<bool>,
    show_whitespace: Cell<bool>,
    find: RefCell<crate::find_in_file::FindState>,
    suppress_find_input_change: Cell<bool>,
    reviewed: RefCell<crate::reviewed::ReviewedTracker>,
    original_rows: RefCell<Vec<Vec<soda_ui_contract::DisplayRow>>>,
    pending_focus: RefCell<Option<(String, String)>>,
    status_footprint: RefCell<Option<StatusFootprint>>,
    theme: Cell<shell::Theme>,
    control_font: RefCell<Option<ControlFont>>,
    pane: HWND,
    write: IDWriteFactory,
    format: IDWriteTextFormat,
    draw: ID2D1Factory,
    target: RefCell<Option<ID2D1HwndRenderTarget>>,
    #[cfg(test)]
    test_render_target: RefCell<Option<ID2D1RenderTarget>>,
    reported_live_presentation: Cell<Option<(u64, u64)>>,
    recreating: Cell<bool>,
    diagnostic: Rc<RendererDiagnostic>,
    #[cfg(test)]
    resize_fault: Cell<Option<windows::core::HRESULT>>,
    #[cfg(test)]
    end_draw_fault: Cell<Option<windows::core::HRESULT>>,
    error: RefCell<Option<String>>,
    presentation: Cell<u64>,
    layouts: RefCell<Rc<Vec<LayoutRun>>>,
    measured_paint: RefCell<Option<Rc<MeasuredPaint>>>,
    render_work: Cell<RenderWork>,
    folds: RefCell<FoldState>,
    fold_bounds: RefCell<Vec<FoldBounds>>,
    focused_fold: Cell<Option<usize>>,
    overview: RefCell<Overview>,
    anchor: Cell<Option<(usize, bool)>>,
    active_side: Cell<bool>,
    sidebar_dips: Cell<Option<f32>>,
    autofit_sidebar_dips: Cell<Option<f32>>,
    last_change_position: RefCell<String>,
    dragging_sidebar: Cell<Option<i32>>,
    visible: Arc<Mutex<VisibleSnapshot>>,
    scroll_y: Cell<i32>,
    content_height: Cell<i32>,
    page_height: Cell<i32>,
    line_height: Cell<i32>,
    wheel_delta: Cell<i32>,
    dpi_x: Cell<u32>,
    dpi_y: Cell<u32>,
    live: Option<LiveBridge>,
    source_combo: HWND,
    source_bindings: RefCell<Vec<SourceIdentity>>,
    source_entries: RefCell<Vec<soda_ui_contract::NativeSourceEntry>>,
    source_labels: RefCell<Vec<String>>,
    source_selected_index: Cell<usize>,
    source_picker_popup: RefCell<Option<crate::picker::SourcePickerPopup>>,
    action_popup: RefCell<Option<crate::dialogs::ActionDialogPopup>>,
    blame_popup: RefCell<Option<crate::dialogs::BlameDialogPopup>>,
    context_menu_row: Cell<Option<(usize, soda_ui_contract::NativeNoteSide, u64)>>,
    live_source_identity: RefCell<SourceIdentity>,
    live_binding_revision: Cell<u64>,
    live_inventory_revision: Cell<u64>,
    live_generation: Cell<u64>,
    live_active: RefCell<Option<(String, String)>>,
    live_identities: RefCell<Vec<(String, String)>>,
    live_loading: Cell<bool>,
    refresh_loading: Cell<bool>,
    refresh_spinner_phase: Cell<u8>,
    live_confirmed: RefCell<Option<(String, String)>>,
    applying_adopt: Cell<bool>,
    pending_navigation: RefCell<Option<PendingNavigationApply>>,
    pending_first_change: Cell<bool>,
    pending_change_edge: RefCell<Option<PendingChangeEdge>>,
    frame_title: String,
    action_reply: mpsc::Sender<NativeActionReply>,
    action_results: RefCell<Receiver<NativeActionReply>>,
    action_context: RefCell<Option<(NativeActionOwner, NativeActionContext)>>,
    action_open_owner: RefCell<Option<NativeActionOwner>>,
    action_in_flight: Cell<bool>,
    action_prompt: Cell<NativeActionPrompt>,
    action_draft: RefCell<Option<(NativeActionOwner, NativeActionContext)>>,
    action_input: HWND,
    action_line: HWND,
    action_label: HWND,
    action_status_message: RefCell<Option<String>>,
    live_source_error: RefCell<Option<String>>,
    action_apply: HWND,
    action_cancel: HWND,
    live_merge_files: RefCell<Option<Vec<soda_ui_contract::NativeMergeAvailability>>>,
    live_merge_transaction: RefCell<Option<soda_ui_contract::NativeMergeTransaction>>,
    live_actions_enabled: Cell<bool>,
    merge_reference: HWND,
    merge_chunk: HWND,
    merge_stage_buttons: [HWND; 8],
    merge_panes: [HWND; 3],
    merge_preview: HWND,
    suppress_merge_preview_change: Cell<bool>,
    conflict_draft: RefCell<Option<crate::conflict_draft::ConflictDraft>>,
    review: ReviewPanel,
    last_normal_rect: Cell<Option<RECT>>,
    placement_saver: Option<WindowPlacementSaver>,
}

#[derive(Default)]
struct FoldState {
    owner: Option<FoldOwner>,
    expanded: Vec<std::ops::Range<usize>>,
}

struct FoldOwner {
    source: SourceIdentity,
    identity: Option<(String, String)>,
    selected: usize,
    file: TextFile,
}

struct FileNavigation {
    file: usize,
    first: Option<usize>,
    last: Option<usize>,
}

struct PendingChangeEdge {
    owner: DocumentOwner,
    identity: (String, String),
    forward: bool,
}

type ChangeTargets = (Option<(usize, usize)>, Option<(usize, usize)>);

#[derive(Clone)]
struct FoldBounds {
    file: usize,
    range: std::ops::Range<usize>,
    top: f32,
    bottom: f32,
}

#[derive(Clone, PartialEq)]
struct PaintKey {
    presentation: u64,
    owner: DocumentOwner,
    generation: u64,
    selected: usize,
    split: bool,
    all_lines: bool,
    show_whitespace: bool,
    width: u32,
    height: u32,
    dpi: (u32, u32),
    theme: shell::Theme,
    inline_revision: u64,
}

#[derive(Clone, Debug, PartialEq)]
enum InlineComposerMode {
    NewRange(soda_ui_contract::NativeNoteRange),
    Reply {
        thread_id: String,
        side: soda_ui_contract::NativeNoteSide,
        anchor_line: Option<u64>,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct InlineComposerState {
    mode: InlineComposerMode,
    header: String,
}

#[derive(Clone, Debug)]
enum InlineHitAction {
    Reply {
        thread_id: String,
        side: soda_ui_contract::NativeNoteSide,
        anchor_line: Option<u64>,
    },
    Resolve(String),
    Abandon(String),
    SubmitComposer,
    CancelComposer,
}

#[derive(Clone, Debug)]
struct InlineHitTarget {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    action: InlineHitAction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct HoveredGutterLine {
    row_index: usize,
    side: soda_ui_contract::NativeNoteSide,
    line: u64,
    btn_left: f32,
    btn_top: f32,
    btn_right: f32,
    btn_bottom: f32,
}

#[derive(Clone)]
struct InlineCardButton {
    label: IDWriteTextLayout,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    primary: bool,
    danger: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct RenderWork {
    status_layouts: usize,
    layouts: usize,
    tokenizations: usize,
    token_bytes: usize,
    source_projections: usize,
    documents: usize,
    painted_rows: usize,
    navigation_scans: usize,
    line_queries: usize,
}

#[derive(Clone)]
enum RowPaintKind {
    Fold(usize),
    Source {
        kind: RowKind,
        column_x: f32,
        column_width: f32,
        gutters: Vec<(IDWriteTextLayout, f32, windows::Win32::Foundation::COLORREF)>,
        whitespace: Vec<(IDWriteTextLayout, Vector2)>,
        row_index: usize,
        side: soda_ui_contract::NativeNoteSide,
        line_number: u64,
    },
    InlineThread {
        card_left: f32,
        card_right: f32,
        header: IDWriteTextLayout,
        body: IDWriteTextLayout,
        body_top: f32,
        buttons: Vec<InlineCardButton>,
    },
    InlineComposer {
        card_left: f32,
        card_right: f32,
        header: IDWriteTextLayout,
        edit_rect: (f32, f32, f32, f32),
        buttons: Vec<InlineCardButton>,
    },
}

#[derive(Clone)]
struct RowPaint {
    run: usize,
    top: f32,
    bottom: f32,
    kind: RowPaintKind,
}

#[derive(Clone)]
struct MeasuredPaint {
    key: PaintKey,
    rows: Vec<RowPaint>,
    line_text_height: f32,
    overview: windows::Win32::Graphics::Direct2D::ID2D1Bitmap,
    navigation: ChangeNavigation,
    // The same canonical layouts as State.layouts, not a second native layout cache.
    layouts: Rc<Vec<LayoutRun>>,
    file: Rc<TextFile>,
}

const GUTTER_PLUS_SIZE: f32 = 14.0;
const GUTTER_PLUS_LEFT: f32 = 3.0;
// Reserve 3 DIP left inset + 14 DIP button + 5 DIP breathing room before digits.
const GUTTER_PLUS_LEFT_RESERVE: f32 = 22.0;
// Minimum autofit sidebar width keeps the Find field and source picker usable.
const SIDEBAR_AUTOFIT_MIN_DIPS: f32 = 180.0;
const SIDEBAR_AUTOFIT_MAX_RATIO: f32 = 0.45;

#[derive(Clone, Default)]
struct ChangeNavigation {
    rows: Vec<usize>,
    positions: Vec<(usize, i32)>,
    first_missing: Option<usize>,
}

impl ChangeNavigation {
    fn destinations(&self, selected: Option<usize>, scroll: i32) -> (Option<usize>, Option<usize>) {
        if let Some(index) = selected.and_then(|row| self.rows.binary_search(&row).ok()) {
            return (
                index.checked_sub(1).map(|index| self.rows[index]),
                self.rows.get(index + 1).copied(),
            );
        }
        let next = self.positions.partition_point(|(_, top)| *top < scroll);
        let previous = next.checked_sub(1).map(|index| self.positions[index].0);
        let next = self.positions.get(next).map(|(row, _)| *row);
        let next = match (next, self.first_missing) {
            (Some(visible), Some(missing)) => Some(visible.min(missing)),
            (visible, missing) => visible.or(missing),
        };
        (previous, next)
    }
}

struct FileHeaderPresentation<'a> {
    files: &'a [TextFile],
    identities: &'a [(String, String)],
    selected: &'a Cell<usize>,
}

impl FileHeaderPresentation<'_> {
    fn current(&self) -> Option<usize> {
        let identity = self.identity()?;
        self.files
            .iter()
            .enumerate()
            .find(|(index, file)| {
                self.identities
                    .get(*index)
                    .map_or(file.path == identity.0, |candidate| candidate == &identity)
            })
            .map(|(index, _)| index)
    }

    fn identity(&self) -> Option<(String, String)> {
        self.files.get(self.selected.get()).map(|file| {
            (
                file.path.clone(),
                self.identities
                    .get(self.selected.get())
                    .map_or(String::new(), |identity| identity.1.clone()),
            )
        })
    }

    #[cfg(test)]
    fn title(&self) -> String {
        self.identity().map_or_else(
            || "No file selected".to_owned(),
            |identity| {
                self.files
                    .iter()
                    .enumerate()
                    .find(|(index, file)| {
                        self.identities
                            .get(*index)
                            .map_or(file.path == identity.0, |candidate| candidate == &identity)
                    })
                    .map_or_else(
                        || identity.0.clone(),
                        |(_, file)| diff_layout::file_title(file),
                    )
            },
        )
    }

    #[cfg(test)]
    fn text(&self) -> String {
        format!("{}\nRead-only diff", self.title())
    }
}

struct ReviewPanel {
    blame_open: Cell<bool>,
    owner: RefCell<Option<NativeActionOwner>>,
    in_flight: Cell<bool>,
    reply: mpsc::Sender<NativeContextReply>,
    results: RefCell<Receiver<NativeContextReply>>,
    blame_text: HWND,
    blame_close: HWND,
    inline_threads: RefCell<Vec<soda_ui_contract::NativeInlineThread>>,
    open_note_count: Cell<usize>,
    file_open_counts: RefCell<std::collections::HashMap<String, usize>>,
    inline_revision: Cell<u64>,
    composer: RefCell<Option<InlineComposerState>>,
    inline_edit: HWND,
    inline_edit_prev_proc: Cell<isize>,
    inline_edit_rect_doc: Cell<Option<(f32, f32, f32, f32)>>,
    inline_hits: RefCell<Vec<InlineHitTarget>>,
    hovered_gutter: Cell<Option<HoveredGutterLine>>,
}

impl ReviewPanel {
    fn blame_controls(&self) -> [HWND; 2] {
        [self.blame_text, self.blame_close]
    }
}

#[cfg(test)]
fn parse_review_range_input(
    raw: &str,
    old_side: bool,
) -> Result<Option<soda_ui_contract::NativeNoteRange>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let side = if old_side {
        soda_ui_contract::NativeNoteSide::Old
    } else {
        soda_ui_contract::NativeNoteSide::New
    };
    let (start_str, end_str) = match trimmed.split_once('-') {
        Some((start, end)) => (start.trim(), end.trim()),
        None => (trimmed, trimmed),
    };
    let start_line: u64 = start_str.parse().map_err(|_| {
        "Enter a positive line number or start-end range (e.g. 12 or 12-18).".to_owned()
    })?;
    let end_line: u64 = end_str.parse().map_err(|_| {
        "Enter a positive line number or start-end range (e.g. 12 or 12-18).".to_owned()
    })?;
    if start_line == 0 || end_line < start_line {
        return Err("Line range must use 1-based start <= end.".to_owned());
    }
    Ok(Some(soda_ui_contract::NativeNoteRange {
        side,
        start_line,
        end_line,
    }))
}

#[derive(Default)]
struct VisibleSnapshot {
    text: String,
    range: Option<(usize, usize)>,
    rows: Vec<RowBounds>,
    pixels_per_dip: f32,
    page_height: i32,
    live: bool,
    scroll_y: i32,
    content_height: i32,
    line_height: i32,
    presentation: u64,
    selection: Option<Selection>,
    bodies: Vec<BodyBounds>,
    #[cfg(test)]
    lines: Vec<usize>,
    split: bool,
    generation: u64,
}

impl State {
    fn record_render_work(&self, update: impl FnOnce(&mut RenderWork)) {
        let mut work = self.render_work.get();
        update(&mut work);
        self.render_work.set(work);
    }

    fn create_text_layout(
        &self,
        text: &[u16],
        format: &IDWriteTextFormat,
        width: f32,
        height: f32,
    ) -> windows::core::Result<IDWriteTextLayout> {
        self.record_render_work(|work| work.layouts += 1);
        // SAFETY: DirectWrite copies the text and retains the STA-owned format.
        unsafe { self.write.CreateTextLayout(text, format, width, height) }
    }

    fn overview_bitmap(
        &self,
        target: &ID2D1RenderTarget,
        height: f32,
    ) -> windows::core::Result<windows::Win32::Graphics::Direct2D::ID2D1Bitmap> {
        let overview = self.overview.borrow();
        let palette = self.theme.get().palette();
        let native_color = |value: windows::Win32::Foundation::COLORREF| {
            color(
                (value.0 & 0xff) as f32 / 255.0,
                ((value.0 >> 8) & 0xff) as f32 / 255.0,
                ((value.0 >> 16) & 0xff) as f32 / 255.0,
            )
        };
        // SAFETY: The bitmap, brush and render target remain on this owning STA.
        unsafe {
            let bitmap = target.CreateCompatibleRenderTarget(
                Some(&windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                    width: diff_layout::OVERVIEW_WIDTH,
                    height,
                }),
                None,
                None,
                windows::Win32::Graphics::Direct2D::D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
            )?;
            let brush = bitmap.CreateSolidColorBrush(&native_color(palette.border), None)?;
            bitmap.BeginDraw();
            bitmap.Clear(Some(&native_color(palette.background)));
            bitmap.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    right: 1.0,
                    top: overview.top,
                    bottom: overview.bottom,
                },
                &brush,
            );
            for band in &overview.bands {
                let marker = overview.marker(band);
                brush.SetColor(&native_color(change_color(self.theme.get(), band.kind)));
                let (left, right) = if self.split.get() && band.kind == RowKind::Delete {
                    (2.0, 4.0)
                } else if self.split.get() {
                    (4.0, 7.0)
                } else {
                    (2.0, 7.0)
                };
                bitmap.FillRectangle(
                    &D2D_RECT_F {
                        left,
                        right,
                        top: marker.start,
                        bottom: marker.end,
                    },
                    &brush,
                );
            }
            bitmap.EndDraw(None, None)?;
            bitmap.GetBitmap()
        }
    }

    fn draw_measured_viewport(
        &self,
        target: &ID2D1RenderTarget,
        width: f32,
        height: f32,
    ) -> windows::core::Result<bool> {
        let paint = self
            .measured_paint
            .borrow()
            .clone()
            .ok_or_else(|| invalid_text("native measured paint is absent"))?;
        let layouts = self.layouts.borrow().clone();
        let offset = self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
        let first = paint.rows.partition_point(|row| row.bottom <= offset);
        let end = paint.rows.partition_point(|row| row.top < offset + height);
        let palette = self.theme.get().palette();
        let native_color = |value: windows::Win32::Foundation::COLORREF| {
            color(
                (value.0 & 0xff) as f32 / 255.0,
                ((value.0 >> 8) & 0xff) as f32 / 255.0,
                ((value.0 >> 16) & 0xff) as f32 / 255.0,
            )
        };
        let selection = self
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .selection;
        let find_state = self.find.borrow();
        let show_find = find_state.open && !find_state.matches.is_empty();
        let (find_match_fill, find_active_fill, find_active_stroke) =
            if self.theme.get() == shell::Theme::Dark {
                (
                    D2D1_COLOR_F {
                        r: 0.78,
                        g: 0.56,
                        b: 0.14,
                        a: 0.34,
                    },
                    D2D1_COLOR_F {
                        r: 0.96,
                        g: 0.68,
                        b: 0.16,
                        a: 0.58,
                    },
                    D2D1_COLOR_F {
                        r: 1.0,
                        g: 0.82,
                        b: 0.34,
                        a: 0.95,
                    },
                )
            } else {
                (
                    D2D1_COLOR_F {
                        r: 0.96,
                        g: 0.80,
                        b: 0.20,
                        a: 0.42,
                    },
                    D2D1_COLOR_F {
                        r: 0.98,
                        g: 0.58,
                        b: 0.10,
                        a: 0.55,
                    },
                    D2D1_COLOR_F {
                        r: 0.80,
                        g: 0.40,
                        b: 0.04,
                        a: 0.95,
                    },
                )
            };
        let mut range: Option<(usize, usize)> = None;
        // SAFETY: The cache and its effects belong to this live STA render target.
        // No accessibility snapshot lock spans a native layout or drawing call.
        unsafe {
            let brush = target.CreateSolidColorBrush(&native_color(palette.foreground), None)?;
            brush.SetColor(&native_color(palette.surface));
            target.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    right: diff_layout::OVERVIEW_GUTTER,
                    top: 0.0,
                    bottom: height,
                },
                &brush,
            );
            brush.SetColor(&native_color(palette.border));
            target.FillRectangle(
                &D2D_RECT_F {
                    left: diff_layout::OVERVIEW_GUTTER - 1.0,
                    right: diff_layout::OVERVIEW_GUTTER,
                    top: 0.0,
                    bottom: height,
                },
                &brush,
            );
            for row in &paint.rows[first..end] {
                match &row.kind {
                    RowPaintKind::InlineThread {
                        card_left,
                        card_right,
                        header,
                        body,
                        body_top,
                        buttons,
                    } => {
                        let card_rect = D2D_RECT_F {
                            left: *card_left,
                            right: *card_right,
                            top: row.top + 4.0 - offset,
                            bottom: row.bottom - 4.0 - offset,
                        };
                        let rounded = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                            rect: card_rect,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        };
                        let card_bg = if self.theme.get() == shell::Theme::Dark {
                            shell::rgb(21, 28, 42)
                        } else {
                            shell::rgb(255, 251, 245)
                        };
                        let accent_amber = if self.theme.get() == shell::Theme::Dark {
                            shell::rgb(240, 163, 94)
                        } else {
                            shell::rgb(217, 119, 6)
                        };
                        brush.SetColor(&native_color(card_bg));
                        target.FillRoundedRectangle(&rounded, &brush);
                        brush.SetColor(&native_color(palette.border));
                        target.DrawRoundedRectangle(&rounded, &brush, 1.0, None);
                        brush.SetColor(&native_color(accent_amber));
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: card_rect.left,
                                right: card_rect.left + 3.0,
                                top: card_rect.top + 3.0,
                                bottom: card_rect.bottom - 3.0,
                            },
                            &brush,
                        );
                        brush.SetColor(&native_color(accent_amber));
                        target.DrawTextLayout(
                            Vector2 {
                                X: card_rect.left + 12.0,
                                Y: card_rect.top + 7.0,
                            },
                            header,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                        brush.SetColor(&native_color(palette.foreground));
                        target.DrawTextLayout(
                            Vector2 {
                                X: card_rect.left + 12.0,
                                Y: *body_top - offset,
                            },
                            body,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                        for btn in buttons {
                            let btn_rect = D2D_RECT_F {
                                left: btn.left,
                                right: btn.right,
                                top: btn.top - offset,
                                bottom: btn.bottom - offset,
                            };
                            let btn_round = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                                rect: btn_rect,
                                radiusX: 4.0,
                                radiusY: 4.0,
                            };
                            let fill = if btn.primary {
                                palette.accent
                            } else {
                                palette.raised
                            };
                            brush.SetColor(&native_color(fill));
                            target.FillRoundedRectangle(&btn_round, &brush);
                            brush.SetColor(&native_color(if btn.danger {
                                shell::rgb(214, 92, 92)
                            } else {
                                palette.border
                            }));
                            target.DrawRoundedRectangle(&btn_round, &brush, 1.0, None);
                            let fg = if btn.primary {
                                shell::rgb(255, 255, 255)
                            } else if btn.danger {
                                if self.theme.get() == shell::Theme::Dark {
                                    shell::rgb(245, 130, 130)
                                } else {
                                    shell::rgb(185, 28, 28)
                                }
                            } else {
                                palette.foreground
                            };
                            brush.SetColor(&native_color(fg));
                            target.DrawTextLayout(
                                Vector2 {
                                    X: btn_rect.left,
                                    Y: btn_rect.top + 3.0,
                                },
                                &btn.label,
                                &brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                        continue;
                    }
                    RowPaintKind::InlineComposer {
                        card_left,
                        card_right,
                        header,
                        edit_rect,
                        buttons,
                    } => {
                        let card_rect = D2D_RECT_F {
                            left: *card_left,
                            right: *card_right,
                            top: row.top + 4.0 - offset,
                            bottom: row.bottom - 4.0 - offset,
                        };
                        let rounded = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                            rect: card_rect,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        };
                        let card_bg = if self.theme.get() == shell::Theme::Dark {
                            shell::rgb(21, 28, 42)
                        } else {
                            shell::rgb(246, 249, 255)
                        };
                        brush.SetColor(&native_color(card_bg));
                        target.FillRoundedRectangle(&rounded, &brush);
                        brush.SetColor(&native_color(palette.accent));
                        target.DrawRoundedRectangle(&rounded, &brush, 1.25, None);
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: card_rect.left,
                                right: card_rect.left + 3.0,
                                top: card_rect.top + 3.0,
                                bottom: card_rect.bottom - 3.0,
                            },
                            &brush,
                        );
                        brush.SetColor(&native_color(palette.accent));
                        target.DrawTextLayout(
                            Vector2 {
                                X: card_rect.left + 12.0,
                                Y: card_rect.top + 7.0,
                            },
                            header,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                        let ed_frame = D2D_RECT_F {
                            left: edit_rect.0 - 1.0,
                            right: edit_rect.2 + 1.0,
                            top: edit_rect.1 - 1.0 - offset,
                            bottom: edit_rect.3 + 1.0 - offset,
                        };
                        brush.SetColor(&native_color(palette.border));
                        target.DrawRectangle(&ed_frame, &brush, 1.0, None);
                        for btn in buttons {
                            let btn_rect = D2D_RECT_F {
                                left: btn.left,
                                right: btn.right,
                                top: btn.top - offset,
                                bottom: btn.bottom - offset,
                            };
                            let btn_round = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                                rect: btn_rect,
                                radiusX: 4.0,
                                radiusY: 4.0,
                            };
                            let fill = if btn.primary {
                                palette.accent
                            } else {
                                palette.raised
                            };
                            brush.SetColor(&native_color(fill));
                            target.FillRoundedRectangle(&btn_round, &brush);
                            brush.SetColor(&native_color(if btn.primary {
                                palette.accent
                            } else {
                                palette.border
                            }));
                            target.DrawRoundedRectangle(&btn_round, &brush, 1.0, None);
                            brush.SetColor(&native_color(if btn.primary {
                                shell::rgb(255, 255, 255)
                            } else {
                                palette.foreground
                            }));
                            target.DrawTextLayout(
                                Vector2 {
                                    X: btn_rect.left,
                                    Y: btn_rect.top + 3.0,
                                },
                                &btn.label,
                                &brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                        continue;
                    }
                    _ => {}
                }
                let run = &layouts[row.run];
                let mut foreground = palette.foreground;
                match &row.kind {
                    RowPaintKind::Fold(index) => {
                        brush.SetColor(&native_color(palette.surface));
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: diff_layout::OVERVIEW_GUTTER,
                                right: width,
                                top: row.top - offset,
                                bottom: row.bottom - offset,
                            },
                            &brush,
                        );
                        foreground = if self.focused_fold.get() == Some(*index) {
                            palette.accent
                        } else if self.focused_fold.get().is_some() {
                            palette.muted
                        } else {
                            palette.faint
                        };
                        brush.SetColor(&native_color(palette.border));
                        for (top, bottom) in
                            [(row.top, row.top + 1.0), (row.bottom - 1.0, row.bottom)]
                        {
                            target.FillRectangle(
                                &D2D_RECT_F {
                                    left: diff_layout::OVERVIEW_GUTTER,
                                    right: width,
                                    top: top - offset,
                                    bottom: bottom - offset,
                                },
                                &brush,
                            );
                        }
                    }
                    RowPaintKind::Source {
                        kind,
                        row_index,
                        column_x,
                        column_width,
                        gutters,
                        whitespace,
                        ..
                    } => {
                        brush.SetColor(&native_color(row_color(self.theme.get(), *kind)));
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: *column_x,
                                right: column_x + column_width,
                                top: row.top - offset,
                                bottom: row.bottom - offset,
                            },
                            &brush,
                        );
                        brush.SetColor(&native_color(palette.gutter));
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: *column_x,
                                right: run.x
                                    - diff_layout::TEXT_PADDING
                                    - if *kind == RowKind::Context {
                                        0.0
                                    } else {
                                        diff_layout::SIGN_WIDTH
                                    },
                                top: row.top - offset,
                                bottom: row.bottom - offset,
                            },
                            &brush,
                        );
                        if *kind != RowKind::Context {
                            brush.SetColor(&native_color(change_color(self.theme.get(), *kind)));
                            target.FillRectangle(
                                &D2D_RECT_F {
                                    left: run.x
                                        - diff_layout::TEXT_PADDING
                                        - diff_layout::SIGN_WIDTH,
                                    right: run.x
                                        - diff_layout::TEXT_PADDING
                                        - diff_layout::SIGN_WIDTH
                                        + diff_layout::EDGE_WIDTH,
                                    top: row.top - offset,
                                    bottom: row.bottom - offset,
                                },
                                &brush,
                            );
                        }
                        for (gutter, left, color) in gutters {
                            brush.SetColor(&native_color(*color));
                            target.DrawTextLayout(
                                Vector2 {
                                    X: *left,
                                    Y: row.top - offset,
                                },
                                gutter,
                                &brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                        brush.SetColor(&native_color(word_color(self.theme.get(), *kind)));
                        for range in &run.changed_words {
                            for hit in run.rectangles(range.start, range.end)? {
                                target.FillRectangle(
                                    &D2D_RECT_F {
                                        left: hit.left.max(run.x),
                                        right: (hit.left + hit.width).min(run.x + run.width),
                                        top: (hit.top - offset).max(0.0),
                                        bottom: (hit.top + hit.height - offset).min(height),
                                    },
                                    &brush,
                                );
                            }
                        }
                        let selected = { selection.filter(|selection| selection.side == run.side) };
                        if let Some(selected) = selected {
                            brush.SetColor(&native_color(palette.selected));
                            for hit in run.rectangles(selected.start, selected.end)? {
                                let rectangle = D2D_RECT_F {
                                    left: hit.left.max(run.x),
                                    right: (hit.left + hit.width).min(run.x + run.width),
                                    top: (hit.top - offset).max(0.0),
                                    bottom: (hit.top + hit.height - offset).min(height),
                                };
                                if rectangle.left < rectangle.right
                                    && rectangle.top < rectangle.bottom
                                {
                                    target.FillRectangle(&rectangle, &brush);
                                }
                            }
                        }
                        if show_find {
                            for &match_index in find_state.row_match_indices(*row_index) {
                                let matched = &find_state.matches[match_index];
                                if !matched.applies_to(*row_index, run.side) {
                                    continue;
                                }
                                let active = find_state.active == Some(match_index);
                                let doc_start = run.start + run.body + matched.body_start;
                                let doc_end = run.start + run.body + matched.body_end;
                                for hit in run.rectangles(doc_start, doc_end)? {
                                    let rectangle = D2D_RECT_F {
                                        left: hit.left.max(run.x),
                                        right: (hit.left + hit.width).min(run.x + run.width),
                                        top: (hit.top - offset).max(0.0),
                                        bottom: (hit.top + hit.height - offset).min(height),
                                    };
                                    if rectangle.left < rectangle.right
                                        && rectangle.top < rectangle.bottom
                                    {
                                        brush.SetColor(if active {
                                            &find_active_fill
                                        } else {
                                            &find_match_fill
                                        });
                                        target.FillRectangle(&rectangle, &brush);
                                        if active {
                                            brush.SetColor(&find_active_stroke);
                                            target.DrawRectangle(&rectangle, &brush, 1.5, None);
                                        }
                                    }
                                }
                            }
                        }
                        brush.SetColor(&native_color(palette.faint));
                        for (layout, origin) in whitespace {
                            target.DrawTextLayout(
                                Vector2 {
                                    X: origin.X,
                                    Y: origin.Y - offset,
                                },
                                layout,
                                &brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                    }
                    RowPaintKind::InlineThread { .. } | RowPaintKind::InlineComposer { .. } => {
                        unreachable!()
                    }
                }
                brush.SetColor(&native_color(foreground));
                target.DrawTextLayout(
                    Vector2 {
                        X: run.x,
                        Y: run.y - offset,
                    },
                    &run.layout,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                range = Some((
                    range.map_or(run.start, |range| range.0),
                    run.start + run.text.text().len(),
                ));
            }
            if let Some(hover) = self.review.hovered_gutter.get() {
                if self.action_owner().is_some() {
                    let btn_rect = D2D_RECT_F {
                        left: hover.btn_left,
                        right: hover.btn_right,
                        top: hover.btn_top - offset,
                        bottom: hover.btn_bottom - offset,
                    };
                    if btn_rect.bottom > 0.0 && btn_rect.top < height {
                        let rounded = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                            rect: btn_rect,
                            radiusX: 3.0,
                            radiusY: 3.0,
                        };
                        brush.SetColor(&native_color(palette.accent));
                        target.FillRoundedRectangle(&rounded, &brush);
                        brush.SetColor(&native_color(shell::rgb(255, 255, 255)));
                        let cx = (btn_rect.left + btn_rect.right) * 0.5;
                        let cy = (btn_rect.top + btn_rect.bottom) * 0.5;
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: cx - 3.0,
                                right: cx + 3.0,
                                top: cy - 0.75,
                                bottom: cy + 0.75,
                            },
                            &brush,
                        );
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: cx - 0.75,
                                right: cx + 0.75,
                                top: cy - 3.0,
                                bottom: cy + 3.0,
                            },
                            &brush,
                        );
                    }
                }
            }
            if self.split.get() {
                let middle =
                    diff_layout::OVERVIEW_GUTTER + (width - diff_layout::OVERVIEW_GUTTER) / 2.0;
                brush.SetColor(&native_color(palette.border));
                target.FillRectangle(
                    &D2D_RECT_F {
                        left: middle,
                        right: middle + 1.0,
                        top: 0.0,
                        bottom: height,
                    },
                    &brush,
                );
            }
            let overview = self.overview.borrow();
            target.DrawBitmap(
                &paint.overview,
                Some(&D2D_RECT_F {
                    left: overview.left,
                    right: overview.left + diff_layout::OVERVIEW_WIDTH,
                    top: 0.0,
                    bottom: height,
                }),
                1.0,
                windows::Win32::Graphics::Direct2D::D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
            if overview.document_height > 0.0 {
                let track = overview.bottom - overview.top;
                if show_find {
                    brush.SetColor(&find_active_stroke);
                    let mut last_y: Option<i32> = None;
                    for row in &paint.rows {
                        let RowPaintKind::Source { row_index, .. } = row.kind else {
                            continue;
                        };
                        if find_state.row_match_indices(row_index).is_empty() {
                            continue;
                        }
                        let y = overview.top + track * row.top / overview.document_height;
                        let bucket = y.round() as i32;
                        if last_y == Some(bucket) {
                            continue;
                        }
                        last_y = Some(bucket);
                        target.FillRectangle(
                            &D2D_RECT_F {
                                left: overview.left + 1.0,
                                right: overview.left + diff_layout::OVERVIEW_WIDTH - 1.0,
                                top: y.max(overview.top),
                                bottom: (y + 3.0).min(overview.bottom),
                            },
                            &brush,
                        );
                    }
                }
                let top = overview.top + track * offset / overview.document_height;
                let bottom = (top + track * height / overview.document_height).min(overview.bottom);
                brush.SetColor(&native_color(palette.accent));
                target.DrawRectangle(
                    &D2D_RECT_F {
                        left: 4.0,
                        right: diff_layout::OVERVIEW_GUTTER - 4.0,
                        top,
                        bottom,
                    },
                    &brush,
                    1.0,
                    None,
                );
            }
        }
        let current = paint.key.presentation == self.presentation.get()
            && paint.key.owner == self.document_owner()
            && paint.key.generation == self.live_generation.get()
            && paint.key.split == self.split.get()
            && paint.key.all_lines == self.all_lines.get()
            && paint.key.dpi == (self.dpi_x.get(), self.dpi_y.get())
            && paint.key.theme == self.theme.get()
            && Rc::ptr_eq(&layouts, &self.layouts.borrow());
        if current {
            self.visible
                .lock()
                .map_err(|e| invalid_text(e.to_string()))?
                .range = range;
        }
        self.record_render_work(|work| work.painted_rows += end - first);
        Ok(current)
    }
}

#[derive(Clone, Copy)]
struct RowBounds {
    file: usize,
    side: bool,
    row_index: usize,
    start: usize,
    end: usize,
    top: f32,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Err(error) = self.retire_visible() {
            *self.error.borrow_mut() = Some(error.to_string());
        }
        // SAFETY: The boxed owner clears its own window pointers before fields drop, including on unwinding.
        unsafe {
            let prev_find_proc = self.chrome.find_input_prev_proc.replace(0);
            if prev_find_proc != 0 && IsWindow(Some(self.chrome.find_input)).as_bool() {
                SetWindowLongPtrW(self.chrome.find_input, GWLP_WNDPROC, prev_find_proc);
                SetWindowLongPtrW(self.chrome.find_input, GWLP_USERDATA, 0);
            }
            for hwnd in [self.frame, self.pane] {
                if IsWindow(Some(hwnd)).as_bool() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
            }
        }
        self.measured_paint.get_mut().take();
        *self.layouts.get_mut() = Rc::default();
        self.target.get_mut().take();
        // SAFETY: Reset owned still-live children before their old HFONT is deleted.
        unsafe {
            self.chrome.detach_tree_icons(self.tree);
            for hwnd in [
                self.tree,
                self.toolbar,
                self.chrome.find_input,
                self.chrome.find_status,
                self.chrome.find_case,
                self.chrome.find_prev,
                self.chrome.find_next,
                self.chrome.find_close,
            ] {
                if !hwnd.is_invalid() && IsWindow(Some(hwnd)).as_bool() {
                    SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(0)), Some(LPARAM(0)));
                }
            }
        }
        self.control_font.get_mut().take();
    }
}

fn color(r: f32, g: f32, b: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}

fn file_status_badge(file: &TextFile) -> (char, RowKind) {
    match file.change_status() {
        soda_ui_contract::FileStatus::Added => ('A', RowKind::Insert),
        soda_ui_contract::FileStatus::Deleted => ('D', RowKind::Delete),
        soda_ui_contract::FileStatus::Modified => ('M', RowKind::Insert),
    }
}

fn file_status_color(
    theme: shell::Theme,
    status: soda_ui_contract::FileStatus,
) -> windows::Win32::Foundation::COLORREF {
    match (theme, status) {
        (shell::Theme::Dark, soda_ui_contract::FileStatus::Added) => shell::rgb(115, 212, 134),
        (shell::Theme::Light, soda_ui_contract::FileStatus::Added) => shell::rgb(26, 127, 55),
        (_, soda_ui_contract::FileStatus::Deleted) => change_color(theme, RowKind::Delete),
        (_, soda_ui_contract::FileStatus::Modified) => change_color(theme, RowKind::Insert),
    }
}

fn change_color(theme: shell::Theme, kind: RowKind) -> windows::Win32::Foundation::COLORREF {
    match (theme, kind) {
        (shell::Theme::Dark, RowKind::Delete) => shell::rgb(240, 160, 165),
        (shell::Theme::Dark, RowKind::Insert) => shell::rgb(230, 204, 120),
        (shell::Theme::Light, RowKind::Delete) => shell::rgb(154, 48, 62),
        (shell::Theme::Light, RowKind::Insert) => shell::rgb(98, 81, 11),
        (_, RowKind::Context) => theme.palette().border,
    }
}

fn row_color(theme: shell::Theme, kind: RowKind) -> windows::Win32::Foundation::COLORREF {
    // Keep full-row and word colors paired with the approved dark/light sketch.
    match (theme, kind) {
        (_, RowKind::Context) => theme.palette().background,
        (shell::Theme::Dark, RowKind::Delete) => shell::rgb(58, 35, 40),
        (shell::Theme::Dark, RowKind::Insert) => shell::rgb(52, 49, 28),
        (shell::Theme::Light, RowKind::Delete) => shell::rgb(255, 224, 227),
        (shell::Theme::Light, RowKind::Insert) => shell::rgb(255, 247, 178),
    }
}

fn word_color(theme: shell::Theme, kind: RowKind) -> windows::Win32::Foundation::COLORREF {
    match (theme, kind) {
        (shell::Theme::Dark, RowKind::Delete) => shell::rgb(98, 48, 57),
        (shell::Theme::Dark, RowKind::Insert) => shell::rgb(87, 80, 37),
        (shell::Theme::Light, RowKind::Delete) => shell::rgb(248, 180, 188),
        (shell::Theme::Light, RowKind::Insert) => shell::rgb(244, 223, 114),
        _ => row_color(theme, kind),
    }
}

fn syntax_color(theme: shell::Theme, kind: SyntaxKind) -> windows::Win32::Foundation::COLORREF {
    match (theme, kind) {
        (shell::Theme::Dark, SyntaxKind::Comment) => shell::rgb(145, 157, 138),
        (shell::Theme::Light, SyntaxKind::Comment) => shell::rgb(99, 113, 91),
        (shell::Theme::Dark, SyntaxKind::Keyword) => shell::rgb(182, 196, 238),
        (shell::Theme::Dark, SyntaxKind::String) => shell::rgb(184, 213, 163),
        (shell::Theme::Dark, SyntaxKind::Number) => shell::rgb(121, 192, 255),
        (shell::Theme::Light, SyntaxKind::Keyword) => shell::rgb(65, 79, 152),
        (shell::Theme::Light, SyntaxKind::String) => shell::rgb(70, 107, 46),
        (shell::Theme::Light, SyntaxKind::Number) => shell::rgb(5, 80, 174),
    }
}

impl State {
    fn document_identity(&self, index: usize) -> Option<(String, String)> {
        self.live_identities
            .borrow()
            .get(index)
            .cloned()
            .or_else(|| {
                self.files
                    .borrow()
                    .get(index)
                    .map(|file| (file.path.clone(), String::new()))
            })
    }

    fn document_owner(&self) -> DocumentOwner {
        DocumentOwner {
            source: self.live_source_identity.borrow().clone(),
            binding: self.live_binding_revision.get(),
            inventory: self.live_inventory_revision.get(),
        }
    }

    fn focus_file(&self, index: usize) -> windows::core::Result<()> {
        let target = self
            .document_identity(index)
            .ok_or_else(|| invalid_text("native file focus is outside the source inventory"))?;
        let same = self.live_same_presented_file(self.selected.get(), index);
        if !same && !self.confirm_discard_dirty_conflict_draft("Switch file") {
            return Ok(());
        }
        self.selected.set(index);
        let item = self
            .tree_items
            .borrow()
            .get(index)
            .copied()
            .filter(|item| item.0 != 0);
        if let Some(item) = item {
            use windows::Win32::UI::Controls::{TVGN_CARET, TVM_SELECTITEM};
            let applying = self.applying_adopt.replace(true);
            // SAFETY: The tree owns this retained item. The synchronous callback observes applying_adopt.
            unsafe {
                SendMessageW(
                    self.tree,
                    TVM_SELECTITEM,
                    Some(WPARAM(TVGN_CARET as usize)),
                    Some(LPARAM(item.0)),
                );
            }
            self.applying_adopt.set(applying);
        }
        if !same && self.pending_focus.borrow().as_ref() != Some(&target) {
            self.selected_change.set(None);
            self.pending_focus.replace(Some(target));
            self.request_live_select(index)?;
        } else {
            self.publish_shell_status()?;
            self.publish_command_state()?;
        }
        Ok(())
    }

    fn source_navigation_target(
        &self,
        index: usize,
        file: &TextFile,
        original_row: usize,
    ) -> Option<(usize, bool)> {
        if !self.ignore_whitespace.get() {
            return file
                .rows
                .get(original_row)
                .map(|row| (original_row, row.new.is_some()));
        }
        let originals = self.original_rows.borrow();
        let row = originals.get(index)?.get(original_row)?;
        if let Some(span) = row.new {
            file.rows
                .iter()
                .position(|row| row.new == Some(span))
                .map(|row| (row, true))
        } else {
            let span = row.old?;
            file.rows
                .iter()
                .position(|row| row.old == Some(span))
                .map(|row| {
                    // Unified context publishes the new source, including ignored old-row aliases.
                    (row, !self.split.get() && file.rows[row].new.is_some())
                })
        }
    }

    fn visual_rows_for(&self, index: usize, file: &TextFile) -> Vec<VisualRow> {
        let mut folds = { self.folds.borrow_mut() };
        let source = self.live_source_identity.borrow();
        let identity = self.live_identities.borrow().get(index).cloned();
        if !folds.owner.as_ref().is_some_and(|owner| {
            owner.source == *source
                && owner.identity == identity
                && owner.selected == index
                && owner.file == *file
        }) {
            folds.owner = Some(FoldOwner {
                source: source.clone(),
                identity,
                selected: index,
                file: file.clone(),
            });
            folds.expanded.clear();
            if index == self.selected.get() {
                self.focused_fold.set(None);
            }
        }
        if let Some(pending) = self.pending_navigation.borrow().as_ref().filter(|pending| {
            pending
                .file_identity
                .as_ref()
                .is_none_or(|identity| self.live_identities.borrow().get(index) == Some(identity))
        }) {
            let target = if let Some(row) = pending.row {
                self.source_navigation_target(index, file, row)
                    .map(|target| target.0)
            } else {
                pending.line.and_then(|line| {
                    file.rows
                        .iter()
                        .position(|row| row.new.is_some_and(|span| span.number as u64 == line))
                })
            };
            if let Some(index) = target {
                if !folds.expanded.iter().any(|range| range.contains(&index)) {
                    folds.expanded.push(
                        index.saturating_sub(diff_layout::CONTEXT_RADIUS)
                            ..index
                                .saturating_add(diff_layout::CONTEXT_RADIUS + 1)
                                .min(file.rows.len()),
                    );
                }
            }
        }
        diff_layout::rows(
            file,
            self.all_lines.get(),
            &folds.expanded,
            self.split.get(),
        )
    }

    fn expand_fold(&self, index: usize) -> windows::core::Result<()> {
        let range = self
            .fold_bounds
            .borrow()
            .get(index)
            .map(|fold| (fold.file, fold.range.clone()));
        if let Some((_, range)) = range {
            {
                self.folds.borrow_mut().expanded.push(range);
            }
            self.focused_fold.set(None);
            self.replace_presentation()?;
            // SAFETY: Only this STA's owned pane is painted, after all layout borrows end.
            unsafe { UpdateWindow(self.pane).ok()? };
        }
        Ok(())
    }

    fn fold_key(&self, key: u16) -> windows::core::Result<()> {
        let folds = self.fold_bounds.borrow();
        if folds.is_empty() {
            return Ok(());
        }
        let index = self
            .focused_fold
            .get()
            .filter(|index| *index < folds.len())
            .unwrap_or_else(|| {
                let top = self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
                folds.iter().position(|fold| fold.bottom > top).unwrap_or(0)
            });
        if key == windows::Win32::UI::Input::KeyboardAndMouse::VK_TAB.0 {
            let next = if self.focused_fold.get().is_some() {
                (index + 1) % folds.len()
            } else {
                index
            };
            self.focused_fold.set(Some(next));
            let position = (folds[next].top * self.dpi_y.get() as f32 / 96.0).floor() as i32;
            drop(folds);
            self.set_scroll(position)?;
            // SAFETY: The publishing STA invalidates its owned pane.
            unsafe { InvalidateRect(Some(self.pane), None, false).ok()? };
            Ok(())
        } else {
            drop(folds);
            self.expand_fold(index)
        }
    }

    fn apply_theme(&self) -> windows::core::Result<()> {
        use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
        use windows::Win32::Graphics::Gdi::*;
        use windows::Win32::UI::Controls::*;
        let theme = self.theme.get();
        let palette = theme.palette();
        // Theme changes repaint the current presentation. They do not adopt a source,
        // rebuild the tree, or reset viewport and review state.
        // SAFETY: This STA owns the controls, menu and frame. Native calls borrow live local buffers.
        unsafe {
            self.chrome.tree_icons(self.tree, theme, self.dpi_y.get())?;
            SendMessageW(
                self.tree,
                TVM_SETBKCOLOR,
                None,
                Some(LPARAM(palette.surface.0 as isize)),
            );
            SendMessageW(
                self.tree,
                TVM_SETTEXTCOLOR,
                None,
                Some(LPARAM(palette.foreground.0 as isize)),
            );
            SendMessageW(
                self.tree,
                TVM_SETLINECOLOR,
                None,
                Some(LPARAM(palette.border.0 as isize)),
            );
            let controls = self
                .chrome
                .controls()
                .into_iter()
                .chain([
                    self.tree,
                    self.pane,
                    self.toolbar,
                    self.source_combo,
                    self.action_input,
                    self.action_line,
                    self.action_apply,
                    self.action_cancel,
                    self.merge_reference,
                    self.merge_chunk,
                    self.merge_panes[0],
                    self.merge_panes[1],
                    self.merge_panes[2],
                    self.merge_preview,
                    self.review.blame_text,
                    self.review.blame_close,
                    self.review.inline_edit,
                ])
                .chain(self.merge_stage_buttons.iter().copied());
            for control in controls.filter(|control| !control.is_invalid()) {
                SetWindowTheme(
                    control,
                    if theme == shell::Theme::Dark {
                        w!("DarkMode_Explorer")
                    } else {
                        w!("Explorer")
                    },
                    PCWSTR::null(),
                )?;
            }
            if let Some(popup) = self.source_picker_popup.borrow().as_ref() {
                if popup.is_visible() {
                    popup.hide();
                }
            }
            if let Some(popup) = self.action_popup.borrow().as_ref() {
                popup.set_theme(theme == shell::Theme::Dark);
            }
            if let Some(popup) = self.blame_popup.borrow().as_ref() {
                popup.set_theme(theme == shell::Theme::Dark);
            }
            let menu = GetMenu(self.frame);
            if !menu.is_invalid() {
                self.chrome.menu_surface(menu, palette.surface)?;
                DrawMenuBar(self.frame)?;
                if theme == shell::Theme::Dark {
                    let _ = shell::draw_menu_border(self.frame, palette);
                }
            }
            let dark = windows::core::BOOL(i32::from(theme == shell::Theme::Dark));
            DwmSetWindowAttribute(
                self.frame,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const _ as *const c_void,
                std::mem::size_of_val(&dark) as u32,
            )?;
            let mut action: Vec<u16> = theme.action().encode_utf16().chain([0]).collect();
            let info = TBBUTTONINFOW {
                cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
                dwMask: TBIF_TEXT,
                pszText: windows::core::PWSTR(action.as_mut_ptr()),
                ..Default::default()
            };
            if SendMessageW(
                self.toolbar,
                TB_SETBUTTONINFOW,
                Some(WPARAM(shell::THEME)),
                Some(LPARAM(&info as *const _ as isize)),
            )
            .0 == 0
            {
                return Err(invalid_text("native theme action name update failed"));
            }
            self.resize(self.frame)?;
            RedrawWindow(
                Some(self.frame),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
            )
            .ok()?;
        }
        Ok(())
    }

    fn start_refresh_spinner(&self) -> windows::core::Result<()> {
        self.refresh_loading.set(true);
        self.refresh_spinner_phase.set(0);
        unsafe {
            SetTimer(
                Some(self.frame),
                REFRESH_SPINNER_TIMER_ID,
                REFRESH_SPINNER_TIMER_MS,
                None,
            );
            InvalidateRect(Some(self.toolbar), None, false).ok()?;
        }
        Ok(())
    }

    fn advance_refresh_spinner(&self) -> windows::core::Result<()> {
        if !self.refresh_loading.get() {
            return Ok(());
        }
        self.refresh_spinner_phase
            .set((self.refresh_spinner_phase.get() + 1) % 8);
        unsafe {
            InvalidateRect(Some(self.toolbar), None, false).ok()?;
        }
        Ok(())
    }

    fn stop_refresh_spinner(&self) -> windows::core::Result<()> {
        if !self.refresh_loading.replace(false) {
            return Ok(());
        }
        unsafe {
            let _ = KillTimer(Some(self.frame), REFRESH_SPINNER_TIMER_ID);
            InvalidateRect(Some(self.toolbar), None, false).ok()?;
        }
        Ok(())
    }

    fn record_normal_rect(&self) {
        // SAFETY: This STA owns self.frame and inspects its live bounds without retaining pointers.
        unsafe {
            if !IsIconic(self.frame).as_bool() && !IsZoomed(self.frame).as_bool() {
                let mut rect = RECT::default();
                if GetWindowRect(self.frame, &mut rect).is_ok()
                    && rect.right > rect.left
                    && rect.bottom > rect.top
                {
                    self.last_normal_rect.set(Some(rect));
                }
            }
        }
    }

    fn persist_placement(&self, placement: WindowPlacement) {
        if let Some(save) = self.placement_saver.as_ref() {
            if let Err(error) = save(placement) {
                let _ = (self.diagnostic)(&format!(
                    "native vdiff window placement save failed: {error}"
                ));
            }
        }
    }

    fn reset_window_position(&self) -> windows::core::Result<()> {
        // SAFETY: This STA owns self.frame and moves it to the primary work area.
        unsafe {
            let target = primary_work_area().map_or(
                WindowPlacement {
                    x: 0,
                    y: 0,
                    width: DEFAULT_FRAME_WIDTH,
                    height: DEFAULT_FRAME_HEIGHT,
                    maximized: false,
                },
                default_reset_placement,
            );
            if IsIconic(self.frame).as_bool() || IsZoomed(self.frame).as_bool() {
                let _ = ShowWindow(self.frame, SW_RESTORE);
            }
            SetWindowPos(
                self.frame,
                None,
                target.x,
                target.y,
                target.width,
                target.height,
                SWP_NOZORDER | SWP_SHOWWINDOW,
            )?;
            self.last_normal_rect.set(Some(RECT {
                left: target.x,
                top: target.y,
                right: target.x.saturating_add(target.width),
                bottom: target.y.saturating_add(target.height),
            }));
            self.sidebar_dips.set(None);
            self.resize(self.frame)?;
            self.persist_placement(target);
        }
        Ok(())
    }

    fn source_command_enabled(&self, command: usize) -> bool {
        match command {
            shell::REFRESH => {
                matches!(self.live, Some(LiveBridge::Sources(_))) && !self.live_loading.get()
            }
            shell::PREVIOUS_SOURCE | shell::NEXT_SOURCE => {
                if self.live_loading.get() {
                    return false;
                }
                let bindings = self.source_bindings.borrow();
                let current = bindings
                    .iter()
                    .position(|source| *source == *self.live_source_identity.borrow());
                current.is_some_and(|index| {
                    if command == shell::NEXT_SOURCE {
                        index + 1 < bindings.len()
                    } else {
                        index > 0
                    }
                })
            }
            _ => true,
        }
    }

    fn navigate_source(&self, forward: bool) -> windows::core::Result<()> {
        let bindings = self.source_bindings.borrow();
        let current = bindings
            .iter()
            .position(|source| *source == *self.live_source_identity.borrow());
        let destination = current.and_then(|index| {
            if forward {
                index.checked_add(1).filter(|next| *next < bindings.len())
            } else {
                index.checked_sub(1)
            }
        });
        drop(bindings);
        let Some(destination) = destination else {
            return Ok(());
        };
        self.select_source_index(destination)
    }

    fn update_control_font(
        &self,
        cleanup: Rc<RefCell<Option<String>>>,
    ) -> windows::core::Result<()> {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // CreateFontIndirect copies the LOGFONT; WM_SETFONT retains only HFONT.
        // SAFETY: Explicit-size native output belongs to this publishing STA.
        let font = unsafe {
            windows::Win32::UI::HiDpi::SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&mut metrics as *mut NONCLIENTMETRICSW).cast()),
                0,
                self.dpi_y.get(),
            )?;
            windows::Win32::Graphics::Gdi::CreateFontIndirectW(&metrics.lfMessageFont)
        };
        if font.0.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        let replacement = ControlFont(font, cleanup.clone());
        // SAFETY: Both live controls belong to this STA; replacement owns their font.
        unsafe {
            for control in self.chrome.controls().into_iter().chain([
                self.tree,
                self.toolbar,
                self.source_combo,
                self.action_label,
                self.action_input,
                self.action_line,
                self.action_apply,
                self.action_cancel,
                self.merge_reference,
                self.merge_chunk,
                self.merge_stage_buttons[0],
                self.merge_stage_buttons[1],
                self.merge_stage_buttons[2],
                self.merge_stage_buttons[3],
                self.merge_stage_buttons[4],
                self.merge_stage_buttons[5],
                self.merge_stage_buttons[6],
                self.merge_stage_buttons[7],
                self.merge_panes[0],
                self.merge_panes[1],
                self.merge_panes[2],
                self.merge_preview,
                self.review.blame_text,
                self.review.blame_close,
                self.review.inline_edit,
            ]) {
                if control.is_invalid() {
                    continue;
                }
                SendMessageW(
                    control,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            let mut styled = Vec::new();
            for (control, size, weight) in [
                (self.toolbar, 11, 400),
                (self.action_label, 11, 400),
                (self.chrome.source_caption, 11, 400),
                (self.chrome.find_status, 11, 400),
                (self.chrome.find_case, 11, 600),
            ] {
                if control.is_invalid() {
                    continue;
                }
                let mut description = metrics.lfMessageFont;
                description.lfHeight = -(((size * self.dpi_y.get() + 48) / 96) as i32);
                description.lfWeight = weight;
                let font = windows::Win32::Graphics::Gdi::CreateFontIndirectW(&description);
                if font.is_invalid() {
                    return Err(windows::core::Error::from_thread());
                }
                styled.push((control, ControlFont(font, cleanup.clone())));
            }
            for (control, font) in &styled {
                SendMessageW(
                    *control,
                    WM_SETFONT,
                    Some(WPARAM(font.0 .0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            self.chrome
                .style_fonts
                .replace(styled.into_iter().map(|(_, font)| font).collect());
            let mut description = metrics.lfMessageFont;
            description.lfHeight = -(((11 * self.dpi_y.get() + 48) / 96) as i32);
            description.lfFaceName.fill(0);
            for (to, from) in description
                .lfFaceName
                .iter_mut()
                .zip("Consolas".encode_utf16())
            {
                *to = from;
            }
            let font = windows::Win32::Graphics::Gdi::CreateFontIndirectW(&description);
            if font.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            self.chrome
                .mono_font
                .replace(Some(ControlFont(font, cleanup.clone())));
        }
        // No borrow survives native dispatch. Replacement is installed on both
        // controls before the previous owned font can be released.
        self.control_font.borrow_mut().replace(replacement);
        Ok(())
    }

    fn paint(&self) -> windows::core::Result<()> {
        // SAFETY: Pane and COM interfaces belong to this STA. Paint/rectangle buffers live through their calls.
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(self.pane, &mut paint);
            let result = self.draw_rows();
            let _ = EndPaint(self.pane, &paint);
            if result? {
                // EndPaint validates this frame's update region. Invalidate only
                // afterwards, with no COM slot borrow held, for the next WM_PAINT.
                InvalidateRect(Some(self.pane), None, false).ok()?;
            }
            Ok(())
        }
    }

    fn render_failure(
        &self,
        stage: &'static str,
        error: windows::core::Error,
    ) -> windows::core::Result<bool> {
        self.target.borrow_mut().take();
        self.measured_paint.replace(None);
        self.layouts.replace(Rc::default());
        // Microsoft documents this precise HRESULT as requiring a new target.
        // A failed newly-created frame is not a successful recovery: do not
        // self-invalidate forever. A successful EndDraw re-arms this lifecycle.
        if error.code() == windows::Win32::Foundation::D2DERR_RECREATE_TARGET {
            if self.recreating.replace(true) {
                return Err(windows::core::Error::new(
                    error.code(),
                    format!("native Direct2D {stage}: recreated frame failed: {error}"),
                ));
            }
            (self.diagnostic)(&format!(
                "native Direct2D {stage}: D2DERR_RECREATE_TARGET (0x8899000C); target discarded; repaint scheduled"
            )).map_err(|message| windows::core::Error::new(
                windows::Win32::Foundation::E_FAIL,
                format!("native renderer diagnostic failed: {message}"),
            ))?;
            return Ok(true);
        }
        Err(windows::core::Error::new(
            error.code(),
            format!("native Direct2D {stage}: {error}"),
        ))
    }

    fn observe_successful_live_presentation(&self) -> windows::core::Result<()> {
        if self.live.is_none() {
            return Ok(());
        }
        let observation = {
            let visible = self.visible.lock().map_err(|error| {
                invalid_text(format!("native presented snapshot read failed: {error}"))
            })?;
            let key = (visible.generation, visible.presentation);
            (key.0 != 0 && key.1 != 0 && self.reported_live_presentation.get() != Some(key))
                .then_some((
                    key,
                    visible.text.len(),
                    visible.split,
                    visible.scroll_y,
                    visible.range,
                ))
        };
        let Some(((generation, presentation), document_chars, split, scroll_y, range)) =
            observation
        else {
            return Ok(());
        };
        let active = self.live_active.borrow().clone();
        let source = self.live_source_identity.borrow().clone();
        let detail = format!(
            " active={} source={source:?} bodyConfirmed={}",
            live_identity_label(active.as_ref()),
            self.live_confirmed_source_body(),
        );
        emit_live_observe(
            &self.diagnostic,
            LiveObserve {
                stage: "presented",
                hwnd: self.pane,
                command_id: None,
                generation,
                presentation,
                document_chars,
                split,
                scroll_y,
                range,
                dest_start: None,
                detail: Some(&detail),
            },
        )?;
        self.reported_live_presentation
            .set(Some((generation, presentation)));
        Ok(())
    }

    fn draw_rows(&self) -> windows::core::Result<bool> {
        // SAFETY: UI-thread-only rendering uses owned UTF16 buffers, COM objects and a live pane HWND.
        unsafe {
            let mut rect = RECT::default();
            GetClientRect(self.pane, &mut rect)?;
            let width = rect.right.max(1) as u32;
            let height = rect.bottom.max(1) as u32;
            // GetClientRect is physical pixels. DrawTextLayout uses DIPs.
            // At 120 DPI, pixel width/2 drawn as a DIP landed at x=578, not 461.
            let dip_from_px = 96.0 / self.dpi_y.get() as f32;
            let width_dip = width as f32 * 96.0 / self.dpi_x.get() as f32;
            let height_dip = height as f32 * dip_from_px;
            #[cfg(test)]
            let test_target = self.test_render_target.borrow().clone();
            #[cfg(test)]
            let using_test_target = test_target.is_some();
            #[cfg(not(test))]
            let using_test_target = false;
            let mut slot = self.target.borrow_mut();
            if !using_test_target && slot.is_none() {
                self.measured_paint.replace(None);
                *slot = Some(self.draw.CreateHwndRenderTarget(
                    &native_hwnd_render_target_properties(),
                    &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                        hwnd: self.pane,
                        pixelSize: D2D_SIZE_U { width, height },
                        presentOptions:
                            windows::Win32::Graphics::Direct2D::D2D1_PRESENT_OPTIONS_RETAIN_CONTENTS,
                    },
                )?);
            }
            let target: ID2D1RenderTarget = {
                #[cfg(test)]
                if let Some(target) = test_target {
                    target
                } else {
                    let Some(target) = slot.as_ref() else {
                        return Err(windows::core::Error::new(
                            windows::core::HRESULT(0x80004005u32 as i32),
                            "native render target initialization returned no target",
                        ));
                    };
                    target.cast()?
                }
                #[cfg(not(test))]
                {
                    let Some(target) = slot.as_ref() else {
                        return Err(windows::core::Error::new(
                            windows::core::HRESULT(0x80004005u32 as i32),
                            "native render target initialization returned no target",
                        ));
                    };
                    target.cast()?
                }
            };
            let resize_result = if using_test_target {
                Ok(())
            } else {
                let Some(target) = slot.as_ref() else {
                    return Err(windows::core::Error::new(
                        windows::core::HRESULT(0x80004005u32 as i32),
                        "native render target initialization returned no target",
                    ));
                };
                target.Resize(&D2D_SIZE_U { width, height })
            };
            #[cfg(test)]
            let resize_result = resize_result.and_then(|()| {
                if using_test_target {
                    Ok(())
                } else {
                    self.resize_fault
                        .take()
                        .map_or(Ok(()), |code| Err(windows::core::Error::from(code)))
                }
            });
            if let Err(error) = resize_result {
                drop(slot);
                return self.render_failure("Resize", error);
            }
            target.SetDpi(self.dpi_x.get() as f32, self.dpi_y.get() as f32);
            let palette = self.theme.get().palette();
            let native_color = |value: windows::Win32::Foundation::COLORREF| {
                color(
                    (value.0 & 0xff) as f32 / 255.0,
                    ((value.0 >> 8) & 0xff) as f32 / 255.0,
                    ((value.0 >> 16) & 0xff) as f32 / 255.0,
                )
            };
            let brush = target.CreateSolidColorBrush(&native_color(palette.foreground), None)?;
            target.BeginDraw();
            target.Clear(Some(&native_color(palette.background)));
            let mut measurement = None;
            let draw_result = (|| -> windows::core::Result<bool> {
                let key = PaintKey {
                    presentation: self.presentation.get(),
                    owner: self.document_owner(),
                    generation: self.live_generation.get(),
                    selected: self.selected.get(),
                    split: self.split.get(),
                    all_lines: self.all_lines.get(),
                    show_whitespace: self.show_whitespace.get(),
                    width,
                    height,
                    dpi: (self.dpi_x.get(), self.dpi_y.get()),
                    theme: self.theme.get(),
                    inline_revision: self.review.inline_revision.get(),
                };
                let cached = self.measured_paint.borrow().clone().filter(|paint| {
                    let mut previous = paint.key.clone();
                    previous.height = key.height;
                    previous == key && paint.rows.len() == self.layouts.borrow().len()
                });
                if let Some(mut paint) = cached {
                    if paint.key.height != height {
                        self.overview.borrow_mut().bottom = (height_dip
                            - diff_layout::OVERVIEW_BOTTOM)
                            .max(diff_layout::OVERVIEW_TOP);
                        let resized = Rc::make_mut(&mut paint);
                        resized.key.height = height;
                        resized.overview = self.overview_bitmap(&target, height_dip)?;
                        self.page_height.set(height as i32);
                        self.scroll_y
                            .set(self.scroll_y.get().clamp(0, self.max_scroll()));
                    }
                    self.measured_paint.replace(Some(paint));
                    let offset = self.scroll_y.get() as f32 * dip_from_px;
                    let mut visible_range: Option<(usize, usize)> = None;
                    if let Some(paint) = self.measured_paint.borrow().as_ref() {
                        for row in &paint.rows {
                            if row.bottom <= offset || row.top >= offset + height_dip {
                                continue;
                            }
                            let run = &paint.layouts[row.run];
                            let start = run.start;
                            let end = start + run.text.text().len();
                            visible_range =
                                Some((visible_range.map_or(start, |range| range.0), end));
                        }
                    }
                    let mut snapshot = self.visible.lock().map_err(|error| {
                        windows::core::Error::new(
                            windows::core::HRESULT(0x80004005u32 as i32),
                            format!("native cache visible snapshot update failed: {error}"),
                        )
                    })?;
                    snapshot.range = visible_range;
                    snapshot.scroll_y = self.scroll_y.get();
                    snapshot.content_height = self.content_height.get();
                    snapshot.page_height = self.page_height.get();
                    snapshot.line_height = self.line_height.get();
                    drop(snapshot);
                    return self.draw_measured_viewport(&target, width_dip, height_dip);
                }
                let previous = self.measured_paint.borrow().clone();
                self.measured_paint.replace(None);
                let measured_at = std::time::Instant::now();
                let Some(file) = self.measurement_file(previous.as_deref()) else {
                    self.overview.replace(Overview::default());
                    self.fold_bounds.borrow_mut().clear();
                    self.layouts.replace(Rc::default());
                    let text: Vec<u16> = "No changed files".encode_utf16().collect();
                    let layout =
                        self.create_text_layout(&text, &self.format, width_dip, height_dip)?;
                    target.DrawTextLayout(
                        Vector2 { X: 0.0, Y: 0.0 },
                        &layout,
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                    let text = "No changed files".to_owned();
                    let snapshot = TextSnapshot::new(text.clone());
                    let lines = native_line_boundaries(&text, &[(0, &layout, &snapshot)])?;
                    self.publish_visible(
                        text,
                        Some((0, "No changed files".len())),
                        Vec::new(),
                        1.0 / dip_from_px,
                        height as i32,
                        lines,
                    )?;
                    return Ok(false);
                };
                if let Some(notice) = file.notice.as_ref() {
                    let retain_confirmed = self.live_loading.get()
                        && self.live_same_presented_file(self.selected.get(), self.selected.get())
                        && self.live_confirmed_source_body();
                    if !retain_confirmed {
                        self.overview.replace(Overview::default());
                        self.fold_bounds.borrow_mut().clear();
                        let layout = self.create_text_layout(
                            &notice.encode_utf16().collect::<Vec<_>>(),
                            &self.format,
                            width_dip,
                            f32::MAX,
                        )?;
                        let mut metrics = Default::default();
                        layout.GetMetrics(&mut metrics)?;
                        self.content_height
                            .set((metrics.height / dip_from_px).ceil() as i32);
                        self.page_height.set(height as i32);
                        let clamped = self.scroll_y.get().clamp(0, self.max_scroll());
                        self.scroll_y.set(clamped);
                        target.DrawTextLayout(
                            Vector2 {
                                X: 0.0,
                                Y: -(self.scroll_y.get() as f32) * dip_from_px,
                            },
                            &layout,
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                        self.layouts.replace(Rc::default());
                        let snapshot = TextSnapshot::new(notice.clone());
                        let lines = native_line_boundaries(notice, &[(0, &layout, &snapshot)])?;
                        self.publish_visible(
                            notice.clone(),
                            Some((0, notice.len())),
                            Vec::new(),
                            1.0 / dip_from_px,
                            height as i32,
                            lines,
                        )?;
                        return Ok(false);
                    }
                }
                let split = self.split.get();
                let content_width = (width_dip - diff_layout::OVERVIEW_GUTTER).max(1.0);
                let column_width = if split {
                    content_width / 2.0
                } else {
                    content_width
                };
                let offset = self.scroll_y.get() as f32 * dip_from_px;
                let mut y = diff_layout::DOCUMENT_PADDING;
                let fold_format = self.write.CreateTextFormat(
                    w!("Consolas"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    11.0,
                    w!("en-US"),
                )?;
                let mut document = String::new();
                let mut visible_range: Option<(usize, usize)> = None;
                let mut measured_rows = Vec::new();
                let mut layouts = Vec::new();
                let mut paint_rows = Vec::new();
                let line_text_height;
                let mut fold_bounds = Vec::new();

                let mut changes = Vec::new();

                {
                    let file_index = self.selected.get();
                    let file = file.as_ref();

                    self.record_render_work(|work| {
                        work.tokenizations += 2;
                        work.token_bytes += file.old.text().len() + file.new.text().len();
                    });
                    let word_highlights = diff_layout::word_highlights(file);
                    let mut whitespace_glyphs = Vec::new();
                    if self.show_whitespace.get() {
                        for glyph in ["\u{00b7}", "\u{2192}", "\u{21b5}"] {
                            let layout = self.create_text_layout(
                                &glyph.encode_utf16().collect::<Vec<_>>(),
                                &self.format,
                                f32::MAX,
                                f32::MAX,
                            )?;
                            let mut metrics = DWRITE_TEXT_METRICS::default();
                            layout.GetMetrics(&mut metrics)?;
                            whitespace_glyphs
                                .push((layout, metrics.widthIncludingTrailingWhitespace));
                        }
                    }
                    let old_tokens = diff_layout::tokens(&file.path, file.old.text());
                    let new_tokens = diff_layout::tokens(&file.path, file.new.text());
                    let largest_number = file
                        .rows
                        .iter()
                        .flat_map(|row| [row.old, row.new])
                        .flatten()
                        .map(|span| span.number)
                        .max()
                        .unwrap_or(1);
                    let number_layout = self.create_text_layout(
                        &largest_number
                            .to_string()
                            .encode_utf16()
                            .collect::<Vec<_>>(),
                        &self.format,
                        f32::MAX,
                        f32::MAX,
                    )?;
                    let mut number_metrics = DWRITE_TEXT_METRICS::default();
                    number_layout.GetMetrics(&mut number_metrics)?;
                    line_text_height = number_metrics.height.max(GUTTER_PLUS_SIZE);
                    let gutter_width = number_metrics.widthIncludingTrailingWhitespace
                        + diff_layout::TEXT_PADDING
                        + GUTTER_PLUS_LEFT_RESERVE;
                    let gutter_width = gutter_width.max(if split {
                        diff_layout::SPLIT_GUTTER_WIDTH
                    } else {
                        diff_layout::GUTTER_WIDTH
                    });
                    let space_layout =
                        self.create_text_layout(&[b' ' as u16], &self.format, f32::MAX, f32::MAX)?;
                    let mut space_metrics = DWRITE_TEXT_METRICS::default();
                    space_layout.GetMetrics(&mut space_metrics)?;
                    let visual_rows = self.visual_rows_for(file_index, file);
                    let inline_threads = self.review.inline_threads.borrow().clone();
                    let anchored_threads = crate::inline_comments::anchor_inline_threads(
                        &visual_rows,
                        &inline_threads,
                    );
                    let inline_composer = self.review.composer.borrow().clone();
                    let composer_row_slot = inline_composer.as_ref().map(|comp| {
                        let (side, line) = match &comp.mode {
                            InlineComposerMode::NewRange(r) => (r.side, Some(r.end_line)),
                            InlineComposerMode::Reply {
                                side, anchor_line, ..
                            } => (*side, *anchor_line),
                        };
                        line.and_then(|ln| {
                            crate::inline_comments::find_visual_row_for_line(&visual_rows, side, ln)
                        })
                        .unwrap_or_else(|| visual_rows.len().saturating_sub(1))
                    });
                    let has_inline_cards =
                        !anchored_threads.is_empty() || inline_composer.is_some();
                    let (card_header_fmt, card_body_fmt, card_btn_fmt) = if has_inline_cards {
                        let header_f = self.write.CreateTextFormat(
                            w!("Segoe UI"),
                            None,
                            windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_SEMI_BOLD,
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            11.5,
                            w!("en-US"),
                        )?;
                        let body_f = self.write.CreateTextFormat(
                            w!("Segoe UI"),
                            None,
                            DWRITE_FONT_WEIGHT_NORMAL,
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            12.0,
                            w!("en-US"),
                        )?;
                        let btn_f = self.write.CreateTextFormat(
                            w!("Segoe UI"),
                            None,
                            windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_SEMI_BOLD,
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            11.0,
                            w!("en-US"),
                        )?;
                        (Some(header_f), Some(body_f), Some(btn_f))
                    } else {
                        (None, None, None)
                    };
                    let mut inline_hits = Vec::new();
                    let mut inline_edit_rect_doc: Option<(f32, f32, f32, f32)> = None;
                    let card_left = diff_layout::OVERVIEW_GUTTER + 24.0;
                    let card_right = (width_dip - 24.0).max(card_left + 200.0);
                    let card_text_width = (card_right - card_left - 24.0).max(120.0);
                    for (visual_idx, row) in visual_rows.into_iter().enumerate() {
                        if let VisualRow::Fold(range) = row {
                            let label = diff_layout::fold_label(&range);
                            let layout = self.create_text_layout(
                                &label.encode_utf16().collect::<Vec<_>>(),
                                &fold_format,
                                (content_width
                                    - diff_layout::CONTEXT_TEXT_LEFT
                                    - diff_layout::TEXT_PADDING)
                                    .max(1.0),
                                f32::MAX,
                            )?;
                            let mut metrics = DWRITE_TEXT_METRICS::default();
                            layout.GetMetrics(&mut metrics)?;
                            let band_height = diff_layout::CONTEXT_HEIGHT.max(metrics.height);
                            let action = label
                                .find("Expand context")
                                .expect("fold label includes its action");
                            let action_range =
                                windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_RANGE {
                                    startPosition: action as u32,
                                    length: "Expand context".len() as u32,
                                };
                            layout.SetFontFamilyName(w!("Segoe UI"), action_range)?;
                            layout.SetFontSize(10.0, action_range)?;
                            let effect = target.CreateSolidColorBrush(
                                &native_color(self.theme.get().palette().accent),
                                None,
                            )?;
                            layout.SetDrawingEffect(&effect, action_range)?;
                            if !document.is_empty() {
                                document.push('\n');
                            }
                            let start = document.len();
                            document.push_str(&label);
                            if y < offset + height_dip && y + band_height > offset {
                                visible_range =
                                    Some((visible_range.map_or(start, |r| r.0), document.len()));
                            }
                            paint_rows.push(RowPaint {
                                run: layouts.len(),
                                top: y,
                                bottom: y + band_height,
                                kind: RowPaintKind::Fold(fold_bounds.len()),
                            });
                            layouts.push(LayoutRun {
                                changed_words: Vec::new(),
                                layout,
                                text: Rc::new(TextSnapshot::new(label.clone())),
                                start,
                                body: 0,
                                side: true,
                                x: diff_layout::OVERVIEW_GUTTER + diff_layout::CONTEXT_TEXT_LEFT,
                                y: y + (band_height - metrics.height) / 2.0,
                                width: content_width,
                                height: metrics.height,
                                terminator: String::new(),
                                selectable: false,
                            });
                            fold_bounds.push(FoldBounds {
                                file: file_index,
                                range,
                                top: y,
                                bottom: y + band_height,
                            });
                            y += band_height;
                            continue;
                        }
                        let VisualRow::Source { old, new } = row else {
                            unreachable!()
                        };
                        let sides = if split {
                            vec![
                                (
                                    old,
                                    &file.old,
                                    &old_tokens,
                                    diff_layout::OVERVIEW_GUTTER,
                                    false,
                                ),
                                (
                                    new,
                                    &file.new,
                                    &new_tokens,
                                    diff_layout::OVERVIEW_GUTTER + column_width,
                                    true,
                                ),
                            ]
                        } else if new.is_none() {
                            vec![(
                                old,
                                &file.old,
                                &old_tokens,
                                diff_layout::OVERVIEW_GUTTER,
                                false,
                            )]
                        } else {
                            vec![(
                                new,
                                &file.new,
                                &new_tokens,
                                diff_layout::OVERVIEW_GUTTER,
                                true,
                            )]
                        };
                        let mut row_height: f32 = 0.0;
                        let mut prepared = Vec::new();
                        for (span, source, tokens, column_x, side) in sides {
                            if let Some((row_index, span)) = span {
                                let kind = file.rows[row_index].kind;
                                let raw = source.slice(span.start, span.end).unwrap_or("");
                                let label = drawn_label(kind, span.number, raw);
                                if !document.is_empty() {
                                    document.push('\n');
                                }
                                let start = document.len();
                                document.push_str(&label);
                                let body_text = raw.trim_end_matches(['\r', '\n']);
                                let gutter = if split {
                                    gutter_width
                                } else {
                                    gutter_width * 2.0
                                };
                                let x = column_x
                                    + gutter
                                    + diff_layout::SIGN_WIDTH
                                    + diff_layout::TEXT_PADDING;
                                let body_width = (column_width
                                    - gutter
                                    - diff_layout::SIGN_WIDTH
                                    - diff_layout::TEXT_PADDING * 2.0)
                                    .max(1.0);
                                let text: Vec<u16> = body_text.encode_utf16().collect();
                                let layout = self.create_text_layout(
                                    &text,
                                    &self.format,
                                    body_width,
                                    f32::MAX,
                                )?;
                                // CSS tab-size:4, using the actual source font's measured space advance.
                                layout.SetIncrementalTabStop(
                                    space_metrics.widthIncludingTrailingWhitespace * 4.0,
                                )?;
                                let first_token =
                                    tokens.partition_point(|token| token.range.end <= span.start.0);
                                for token in tokens[first_token..].iter().take_while(|token| {
                                    token.range.start < span.start.0 + body_text.len()
                                }) {
                                    let first = token.range.start.max(span.start.0) - span.start.0;
                                    let last = token.range.end.min(span.start.0 + body_text.len())
                                        - span.start.0;
                                    let effect = target.CreateSolidColorBrush(
                                        &native_color(syntax_color(self.theme.get(), token.kind)),
                                        None,
                                    )?;
                                    let position =
                                        u32::try_from(body_text[..first].encode_utf16().count())
                                            .map_err(|e| invalid_text(e.to_string()))?;
                                    let length = u32::try_from(
                                        body_text[first..last].encode_utf16().count(),
                                    )
                                    .map_err(|e| invalid_text(e.to_string()))?;
                                    layout.SetDrawingEffect(
                                        &effect,
                                        windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_RANGE {
                                            startPosition: position,
                                            length,
                                        },
                                    )?;
                                }
                                let mut metrics = Default::default();
                                layout.GetMetrics(&mut metrics)?;
                                let run = LayoutRun {
                                    changed_words: word_highlights[row_index]
                                        .iter()
                                        .map(|range| {
                                            let base = start + label.len() - body_text.len();
                                            base + range.start - span.start.0
                                                ..base + range.end - span.start.0
                                        })
                                        .collect(),

                                    layout: layout.clone(),
                                    text: Rc::new(TextSnapshot::new(label.clone())),
                                    start,
                                    body: label.len() - body_text.len(),
                                    side,
                                    x,
                                    y,
                                    width: body_width,
                                    height: metrics.height,
                                    terminator: raw[body_text.len()..].to_owned(),
                                    selectable: true,
                                };
                                row_height =
                                    row_height.max(metrics.height).max(diff_layout::ROW_HEIGHT);
                                let note_side = if side {
                                    soda_ui_contract::NativeNoteSide::New
                                } else {
                                    soda_ui_contract::NativeNoteSide::Old
                                };
                                prepared.push((
                                    run,
                                    row_index,
                                    kind,
                                    column_x,
                                    note_side,
                                    span.number as u64,
                                ));
                            }
                        }
                        for (run, row_index, kind, column_x, note_side, line_number) in prepared {
                            let whitespace = Self::whitespace_markers(&run, &whitespace_glyphs)?;
                            if kind != RowKind::Context {
                                changes.push(ChangeBand {
                                    row: row_index,
                                    top: y,
                                    bottom: y + row_height,
                                    kind,
                                });
                            }
                            let mut gutters = Vec::new();
                            let numbers = if split {
                                vec![(if run.side { new } else { old }, column_x, gutter_width)]
                            } else {
                                vec![
                                    (old, column_x, gutter_width),
                                    (new, column_x + gutter_width, gutter_width),
                                ]
                            };
                            for (number, left, width) in numbers {
                                if let Some((_, number)) = number {
                                    let number = number
                                        .number
                                        .to_string()
                                        .encode_utf16()
                                        .collect::<Vec<_>>();
                                    let gutter = self.create_text_layout(
                                        &number,
                                        &self.format,
                                        (width - diff_layout::TEXT_PADDING).max(1.0),
                                        row_height,
                                    )?;
                                    gutter.SetTextAlignment(windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING)?;
                                    gutters.push((gutter, left, palette.muted));
                                }
                            }
                            if kind != RowKind::Context {
                                let sign = if kind == RowKind::Insert { "+" } else { "-" };
                                let marker = self.create_text_layout(
                                    &sign.encode_utf16().collect::<Vec<_>>(),
                                    &self.format,
                                    diff_layout::SIGN_WIDTH,
                                    row_height,
                                )?;
                                marker.SetTextAlignment(windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER)?;
                                gutters.push((
                                    marker,
                                    column_x + gutter_width * if split { 1.0 } else { 2.0 },
                                    change_color(self.theme.get(), kind),
                                ));
                            }
                            self.line_height
                                .set((row_height / dip_from_px).ceil() as i32);
                            paint_rows.push(RowPaint {
                                run: layouts.len(),
                                top: y,
                                bottom: y + row_height,
                                kind: RowPaintKind::Source {
                                    kind,
                                    column_x,
                                    column_width,
                                    gutters,
                                    whitespace,
                                    row_index,
                                    side: note_side,
                                    line_number,
                                },
                            });
                            measured_rows.push(RowBounds {
                                file: file_index,
                                side: run.side,
                                row_index,
                                start: run.start,
                                end: run.start + run.text.text().len(),
                                top: y,
                            });
                            if y < offset + height_dip && y + row_height > offset {
                                visible_range = Some((
                                    visible_range.map_or(run.start, |range| range.0),
                                    run.start + run.text.text().len(),
                                ));
                            }
                            layouts.push(run);
                        }
                        y += row_height;

                        if has_inline_cards {
                            let (Some(header_fmt), Some(body_fmt), Some(btn_fmt)) = (
                                card_header_fmt.as_ref(),
                                card_body_fmt.as_ref(),
                                card_btn_fmt.as_ref(),
                            ) else {
                                continue;
                            };
                            for &(slot, thread_idx) in &anchored_threads {
                                if slot != visual_idx {
                                    continue;
                                }
                                let thread = &inline_threads[thread_idx];
                                let header_str = format!(
                                    "{} · {}",
                                    crate::inline_comments::format_thread_anchor(thread),
                                    thread
                                        .messages
                                        .first()
                                        .map(|m| m.actor.as_str())
                                        .unwrap_or("note")
                                );
                                let header_layout = self.create_text_layout(
                                    &header_str.encode_utf16().collect::<Vec<_>>(),
                                    header_fmt,
                                    card_text_width,
                                    24.0,
                                )?;
                                let mut header_metrics = DWRITE_TEXT_METRICS::default();
                                header_layout.GetMetrics(&mut header_metrics)?;
                                let body_str = if thread.messages.len() <= 1 {
                                    thread
                                        .messages
                                        .first()
                                        .map(|m| m.body.clone())
                                        .unwrap_or_default()
                                } else {
                                    thread
                                        .messages
                                        .iter()
                                        .map(|m| format!("{}: {}", m.actor, m.body))
                                        .collect::<Vec<_>>()
                                        .join("\n\n")
                                };
                                let body_layout = self.create_text_layout(
                                    &body_str.encode_utf16().collect::<Vec<_>>(),
                                    body_fmt,
                                    card_text_width,
                                    f32::MAX,
                                )?;
                                let mut body_metrics = DWRITE_TEXT_METRICS::default();
                                body_layout.GetMetrics(&mut body_metrics)?;

                                let card_top = y;
                                let body_top = card_top + 11.0 + header_metrics.height + 5.0;
                                let btn_top = body_top + body_metrics.height + 10.0;
                                let btn_h = 24.0;
                                let card_bottom = btn_top + btn_h + 14.0;

                                let anchor_line = if thread.end_line > 0 {
                                    Some(thread.end_line)
                                } else if thread.start_line > 0 {
                                    Some(thread.start_line)
                                } else {
                                    None
                                };
                                let mut buttons = Vec::new();
                                let mut bx = card_left + 12.0;
                                for (lbl, width_b, danger, action) in [
                                    (
                                        "Reply",
                                        58.0f32,
                                        false,
                                        InlineHitAction::Reply {
                                            thread_id: thread.id.clone(),
                                            side: thread.side,
                                            anchor_line,
                                        },
                                    ),
                                    (
                                        "Resolve",
                                        68.0f32,
                                        false,
                                        InlineHitAction::Resolve(thread.id.clone()),
                                    ),
                                    (
                                        "Delete",
                                        64.0f32,
                                        true,
                                        InlineHitAction::Abandon(thread.id.clone()),
                                    ),
                                ] {
                                    let l = self.create_text_layout(
                                        &lbl.encode_utf16().collect::<Vec<_>>(),
                                        btn_fmt,
                                        width_b,
                                        btn_h,
                                    )?;
                                    l.SetTextAlignment(
                                        windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER,
                                    )?;
                                    let b_right = bx + width_b;
                                    inline_hits.push(InlineHitTarget {
                                        left: bx,
                                        top: btn_top,
                                        right: b_right,
                                        bottom: btn_top + btn_h,
                                        action,
                                    });
                                    buttons.push(InlineCardButton {
                                        label: l,
                                        left: bx,
                                        top: btn_top,
                                        right: b_right,
                                        bottom: btn_top + btn_h,
                                        primary: false,
                                        danger,
                                    });
                                    bx = b_right + 8.0;
                                }

                                paint_rows.push(RowPaint {
                                    run: usize::MAX,
                                    top: card_top,
                                    bottom: card_bottom,
                                    kind: RowPaintKind::InlineThread {
                                        card_left,
                                        card_right,
                                        header: header_layout,
                                        body: body_layout,
                                        body_top,
                                        buttons,
                                    },
                                });
                                y = card_bottom;
                            }

                            if composer_row_slot == Some(visual_idx) {
                                if let Some(comp) = inline_composer.as_ref() {
                                    let header_layout = self.create_text_layout(
                                        &comp.header.encode_utf16().collect::<Vec<_>>(),
                                        header_fmt,
                                        card_text_width,
                                        24.0,
                                    )?;
                                    let mut header_metrics = DWRITE_TEXT_METRICS::default();
                                    header_layout.GetMetrics(&mut header_metrics)?;
                                    let card_top = y;
                                    let ed_left = card_left + 12.0;
                                    let ed_right = card_right - 12.0;
                                    let ed_top = card_top + 11.0 + header_metrics.height + 6.0;
                                    let ed_bottom = ed_top + 66.0;
                                    let btn_top = ed_bottom + 10.0;
                                    let btn_h = 26.0;
                                    let card_bottom = btn_top + btn_h + 14.0;
                                    inline_edit_rect_doc =
                                        Some((ed_left, ed_top, ed_right, ed_bottom));

                                    let mut buttons = Vec::new();
                                    let submit_w = 138.0f32;
                                    let cancel_w = 88.0f32;
                                    let submit_left = ed_right - submit_w;
                                    let cancel_left = submit_left - 8.0 - cancel_w;
                                    for (lbl, left_b, width_b, primary, action) in [
                                        (
                                            "Cancel  Esc",
                                            cancel_left,
                                            cancel_w,
                                            false,
                                            InlineHitAction::CancelComposer,
                                        ),
                                        (
                                            "Comment  Ctrl+Enter",
                                            submit_left,
                                            submit_w,
                                            true,
                                            InlineHitAction::SubmitComposer,
                                        ),
                                    ] {
                                        let l = self.create_text_layout(
                                            &lbl.encode_utf16().collect::<Vec<_>>(),
                                            btn_fmt,
                                            width_b,
                                            btn_h,
                                        )?;
                                        l.SetTextAlignment(
                                            windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER,
                                        )?;
                                        let right_b = left_b + width_b;
                                        inline_hits.push(InlineHitTarget {
                                            left: left_b,
                                            top: btn_top,
                                            right: right_b,
                                            bottom: btn_top + btn_h,
                                            action,
                                        });
                                        buttons.push(InlineCardButton {
                                            label: l,
                                            left: left_b,
                                            top: btn_top,
                                            right: right_b,
                                            bottom: btn_top + btn_h,
                                            primary,
                                            danger: false,
                                        });
                                    }
                                    paint_rows.push(RowPaint {
                                        run: usize::MAX,
                                        top: card_top,
                                        bottom: card_bottom,
                                        kind: RowPaintKind::InlineComposer {
                                            card_left,
                                            card_right,
                                            header: header_layout,
                                            edit_rect: (ed_left, ed_top, ed_right, ed_bottom),
                                            buttons,
                                        },
                                    });
                                    y = card_bottom;
                                }
                            }
                        }
                    }
                    self.review.inline_hits.replace(inline_hits);
                    self.review.inline_edit_rect_doc.set(inline_edit_rect_doc);
                }

                let overview = Overview {
                    left: diff_layout::OVERVIEW_LEFT,
                    top: diff_layout::OVERVIEW_TOP,
                    bottom: (height_dip - diff_layout::OVERVIEW_BOTTOM)
                        .max(diff_layout::OVERVIEW_TOP),
                    document_height: y,
                    bands: changes,
                };
                self.overview.replace(overview);
                let overview_bitmap = self.overview_bitmap(&target, height_dip)?;
                self.fold_bounds.replace(fold_bounds);

                let physical_height = (y / dip_from_px).ceil();
                if physical_height >= i32::MAX as f32 {
                    return Err(windows::core::Error::new(
                        windows::core::HRESULT(0x80070057u32 as i32),
                        "native document exceeds the Win32 scrollbar coordinate range",
                    ));
                }
                self.content_height.set(physical_height as i32);
                self.page_height.set(height as i32);
                self.layouts.replace(Rc::new(layouts));
                let retained_layouts = self.layouts.borrow().clone();
                let bodies: Vec<_> = retained_layouts
                    .iter()
                    .map(|run| TextSnapshot::new(run.text.text()[run.body..].to_owned()))
                    .collect();
                let runs: Vec<_> = retained_layouts
                    .iter()
                    .zip(&bodies)
                    .map(|(run, body)| (run.start + run.body, &run.layout, body))
                    .collect();
                self.record_render_work(|work| work.line_queries += runs.len());
                let lines = native_line_boundaries(&document, &runs)?;

                self.publish_visible(
                    document,
                    visible_range,
                    measured_rows,
                    1.0 / dip_from_px,
                    height as i32,
                    lines,
                )?;
                let navigation = {
                    let snapshot = self
                        .visible
                        .lock()
                        .map_err(|error| invalid_text(error.to_string()))?;
                    let mut positions = std::collections::BTreeMap::new();
                    for row in &snapshot.rows {
                        positions
                            .entry((row.file, row.row_index))
                            .or_insert((row.top * snapshot.pixels_per_dip).floor() as i32);
                    }
                    let mut navigation = ChangeNavigation::default();
                    for row in file.change_rows() {
                        navigation.rows.push(row);
                        if let Some(top) = positions.get(&(self.selected.get(), row)) {
                            navigation.positions.push((row, *top));
                        } else if navigation.first_missing.is_none() {
                            navigation.first_missing = Some(row);
                        }
                    }
                    navigation
                };
                let source_bytes = file.old.text().len() + file.new.text().len();
                let document_bytes = self
                    .visible
                    .lock()
                    .map_err(|error| invalid_text(error.to_string()))?
                    .text
                    .len();
                measurement = Some(format!(
                    "native measured presentation: presentation={} files={} runs={} document_bytes={} source_bytes={} elapsed_us={} work={:?}",
                    key.presentation, self.files.borrow().len(), paint_rows.len(),
                    document_bytes,
                    source_bytes, measured_at.elapsed().as_micros(), self.render_work.get(),
                ));
                self.measured_paint.replace(Some(Rc::new(MeasuredPaint {
                    key,
                    rows: paint_rows,
                    line_text_height,
                    overview: overview_bitmap,
                    navigation,
                    layouts: self.layouts.borrow().clone(),
                    file,
                })));
                self.draw_measured_viewport(&target, width_dip, height_dip)
            })();
            let end_result = target.EndDraw(None, None);
            #[cfg(test)]
            let end_result = end_result.and_then(|()| {
                self.end_draw_fault
                    .take()
                    .map_or(Ok(()), |code| Err(windows::core::Error::from(code)))
            });
            if end_result.is_err() {
                self.measured_paint.replace(None);
                self.layouts.replace(Rc::default());
                if !using_test_target {
                    *slot = None;
                }
            }
            drop(slot);
            let confirm_eligible = matches!(&draw_result, Ok(true));
            if draw_result.is_ok() && end_result.is_ok() {
                if confirm_eligible {
                    self.confirm_presented_source_body();
                }
                self.update_scrollbar()?;
            }
            // Do not let a recoverable presentation error hide an earlier
            // layout/publication failure.
            draw_result?;
            if let Err(error) = end_result {
                return self.render_failure("EndDraw", error);
            }
            let remeasured = measurement.is_some();
            if let Some(message) = measurement {
                (self.diagnostic)(&message).map_err(invalid_text)?;
            }
            if self.recreating.replace(false) {
                (self.diagnostic)(
                    "native Direct2D EndDraw: recreated frame presented successfully",
                )
                .map_err(|message| {
                    windows::core::Error::new(
                        windows::Win32::Foundation::E_FAIL,
                        format!("native renderer diagnostic failed: {message}"),
                    )
                })?;
            }
            self.observe_successful_live_presentation()?;
            if self.land_first_change()? {
                return self.draw_rows();
            }
            if remeasured && !self.toolbar.is_invalid() {
                // Re-publish commands after a fresh paint builds measured_paint so
                // change counts and arrows recover when replace_presentation ran
                // without pending_first_change (for example on same-file Refresh).
                self.publish_command_state()?;
            }
            self.sync_inline_edit_position()?;
            Ok(false)
        }
    }

    fn whitespace_markers(
        run: &LayoutRun,
        glyphs: &[(IDWriteTextLayout, f32)],
    ) -> windows::core::Result<Vec<(IDWriteTextLayout, Vector2)>> {
        let mut marks = Vec::new();
        if glyphs.is_empty() {
            return Ok(marks);
        }
        let mut position = 0;
        let mut positions = Vec::new();
        for character in run.text.text()[run.body..].chars() {
            match character {
                ' ' => positions.push((position, 0)),
                '\t' => positions.push((position, 1)),
                _ => {}
            }
            position += character.len_utf16();
        }
        if !run.terminator.is_empty() {
            positions.push((position, 2));
        }
        for (position, glyph) in positions {
            let (mut x, mut y) = (0.0, 0.0);
            let mut hit = DWRITE_HIT_TEST_METRICS::default();
            // SAFETY: Offsets count original source UTF-16 units in this retained native layout.
            unsafe {
                run.layout.HitTestTextPosition(
                    u32::try_from(position).map_err(|error| invalid_text(error.to_string()))?,
                    false,
                    &mut x,
                    &mut y,
                    &mut hit,
                )?;
            }
            let (layout, width) = &glyphs[glyph];
            marks.push((
                layout.clone(),
                Vector2 {
                    X: run.x + x + (hit.width - width).max(0.0) / 2.0,
                    Y: run.y + y,
                },
            ));
        }
        Ok(marks)
    }

    fn max_scroll(&self) -> i32 {
        (self.content_height.get() - self.page_height.get()).max(0)
    }

    fn set_scroll(&self, position: i32) -> windows::core::Result<()> {
        let position = position.clamp(0, self.max_scroll());
        let changed = self.scroll_y.replace(position) != position;
        if changed {
            self.selected_change.set(None);
            self.sync_inline_edit_position()?;
            // SAFETY: This pane belongs to State and this helper runs only on its UI thread.
            unsafe {
                RedrawWindow(
                    Some(self.pane),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
                )
                .ok()?;
            }
        }
        self.update_scrollbar()?;

        self.publish_command_state()
    }

    fn update_scrollbar(&self) -> windows::core::Result<()> {
        let position = self.scroll_y.get().clamp(0, self.max_scroll());
        if self.scroll_y.replace(position) != position {
            // SAFETY: Repaint when a resize or new layout clamps the viewport.
            unsafe {
                InvalidateRect(Some(self.pane), None, false).ok()?;
            }
        }
        {
            let mut snapshot = self.visible.lock().map_err(|error| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    format!("native scroll snapshot update failed: {error}"),
                )
            })?;
            snapshot.scroll_y = position;
            snapshot.content_height = self.content_height.get();
            snapshot.page_height = self.page_height.get();
            snapshot.line_height = self.line_height.get();
        }
        let info = SCROLLINFO {
            cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: (self.content_height.get() - 1).max(0),
            nPage: self.page_height.get().max(0) as u32,
            nPos: position,
            ..Default::default()
        };
        // SAFETY: The Win32 scrollbar copies this stack-owned description before returning.
        unsafe { SetScrollInfo(self.pane, SB_VERT, &info, true) };

        Ok(())
    }

    fn scroll_command(&self, command: u16) -> windows::core::Result<()> {
        let line = self.line_height.get();
        let page = self.page_height.get();
        let position = match SCROLLBAR_COMMAND(command as i32) {
            SB_TOP => 0,
            SB_BOTTOM => self.max_scroll(),
            SB_LINEUP => self.scroll_y.get().saturating_sub(line),
            SB_LINEDOWN => self.scroll_y.get().saturating_add(line),
            SB_PAGEUP => self.scroll_y.get().saturating_sub(page),
            SB_PAGEDOWN => self.scroll_y.get().saturating_add(page),
            SB_THUMBTRACK | SB_THUMBPOSITION => {
                let mut info = SCROLLINFO {
                    cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                    fMask: SIF_TRACKPOS,
                    ..Default::default()
                };
                // SAFETY: GetScrollInfo writes a complete 32-bit thumb coordinate into this local buffer.
                unsafe { GetScrollInfo(self.pane, SB_VERT, &mut info)? };
                info.nTrackPos
            }
            _ => return Ok(()),
        };
        self.set_scroll(position)
    }

    fn wheel(&self, delta: i32) -> windows::core::Result<()> {
        let accumulated = self.wheel_delta.get() + delta;
        let notches = accumulated / WHEEL_DELTA as i32;
        self.wheel_delta.set(accumulated % WHEEL_DELTA as i32);
        let mut lines = 0u32;
        // SAFETY: SPI_GETWHEELSCROLLLINES writes the user's native wheel preference into a u32.
        unsafe {
            SystemParametersInfoW(
                SPI_GETWHEELSCROLLLINES,
                0,
                Some((&mut lines as *mut u32).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
            )?;
        }
        // SPI_GETWHEELSCROLLLINES uses UINT_MAX to request page scrolling.
        let step = if lines == u32::MAX {
            self.page_height.get()
        } else {
            self.line_height
                .get()
                .saturating_mul(lines.min(i32::MAX as u32) as i32)
        };
        self.set_scroll(
            self.scroll_y
                .get()
                .saturating_sub(notches.saturating_mul(step)),
        )
    }

    fn resize(&self, frame: HWND) -> windows::core::Result<()> {
        // SAFETY: All child HWNDs are owned by the live frame. No Rust mutable borrow spans these reentrant calls.
        unsafe {
            let mut rect = RECT::default();
            GetClientRect(frame, &mut rect)?;
            let mut previous_tree = RECT::default();
            let previous_tree_width = if GetWindowRect(self.tree, &mut previous_tree).is_ok() {
                Some(previous_tree.right - previous_tree.left)
            } else {
                None
            };
            // Initial chrome proportions are the independently measured 96-DPI reference.
            let scale = self.dpi_x.get() as f32 / 96.0;
            let toolbar_height = (38.0 * self.dpi_y.get() as f32 / 96.0)
                .round()
                .min(rect.bottom as f32) as i32;
            let separator = (shell::SPLITTER_WIDTH * scale).round() as i32;
            let max_autofit = (rect.right as f32 * SIDEBAR_AUTOFIT_MAX_RATIO).round() as i32;
            let mut tree_width = self
                .sidebar_dips
                .get()
                .map_or_else(
                    || {
                        let autofit = self
                            .autofit_sidebar_dips
                            .get()
                            .map_or((rect.right as f32 * 0.24).max(260.0 * scale), |dips| {
                                dips * scale
                            })
                            .round() as i32;
                        autofit.min(max_autofit)
                    },
                    |width| (width * scale).round() as i32,
                )
                .clamp(0, (rect.right - separator).max(0));
            let has_sources =
                !self.source_combo.is_invalid() && self.source_bindings.borrow().len() > 1;
            MoveWindow(
                self.toolbar,
                tree_width + separator,
                0,
                (rect.right - tree_width - separator).max(0),
                toolbar_height,
                true,
            )?;
            let open_notes = self.review.open_note_count.get();
            let minimum_toolbar_width = shell::layout_toolbar(
                self.toolbar,
                &self.change_position(),
                open_notes,
                toolbar_height,
            )?;
            if rect.right - tree_width - separator < minimum_toolbar_width {
                // Reserve the measured primary controls and overflow before the sidebar.
                // Retain the requested DIPs so a wider frame restores the user's width.
                tree_width = (rect.right - separator - minimum_toolbar_width).max(0);
                MoveWindow(
                    self.toolbar,
                    tree_width + separator,
                    0,
                    (rect.right - tree_width - separator).max(0),
                    toolbar_height,
                    true,
                )?;
                shell::layout_toolbar(
                    self.toolbar,
                    &self.change_position(),
                    open_notes,
                    toolbar_height,
                )?;
            }
            let status_inset = (10.0 * scale).round() as i32;
            let status_margin =
                windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CYEDGE, self.dpi_y.get());
            let inline_merge_open =
                self.action_draft.borrow().is_some() && self.action_prompt.get().is_merge();
            let status_text_height = self.status_height((rect.right - status_inset * 2).max(1))?;
            let status_height =
                (status_text_height + status_margin * 2).max(if !inline_merge_open {
                    (25.0 * scale).round() as i32
                } else {
                    0
                });
            let action_height = {
                let _ = ShowWindow(self.action_label, SW_SHOW);
                // Built-in STATIC lacks CS_HREDRAW; discard preserved bits on resize so
                // right-aligned status items and diff counts repaint cleanly.
                SetWindowPos(
                    self.action_label,
                    None,
                    status_inset,
                    if inline_merge_open {
                        toolbar_height + status_margin
                    } else {
                        (rect.bottom - status_height).max(toolbar_height)
                    },
                    (rect.right - status_inset * 2).max(0),
                    if !inline_merge_open {
                        status_height
                    } else {
                        status_text_height
                    },
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                )?;
                let _ = InvalidateRect(Some(self.action_label), None, false);
                if inline_merge_open {
                    let mut apply_size = windows::Win32::Foundation::SIZE::default();
                    let mut cancel_size = windows::Win32::Foundation::SIZE::default();
                    for (button, size) in [
                        (self.action_apply, &mut apply_size),
                        (self.action_cancel, &mut cancel_size),
                    ] {
                        if SendMessageW(
                            button,
                            windows::Win32::UI::Controls::BCM_GETIDEALSIZE,
                            None,
                            Some(LPARAM(
                                (size as *mut windows::Win32::Foundation::SIZE) as isize,
                            )),
                        )
                        .0 == 0
                        {
                            return Err(invalid_text("native action button measurement failed"));
                        }
                    }
                    let height = toolbar_height.max(apply_size.cy).max(cancel_size.cy);
                    let input_width = (rect.right - apply_size.cx - cancel_size.cx).max(0);
                    let cl_width = if self.action_prompt.get() == NativeActionPrompt::AssignLine {
                        input_width / 2
                    } else {
                        input_width
                    };
                    let top = toolbar_height + status_height;
                    MoveWindow(self.action_input, 0, top, cl_width, height, true)?;
                    MoveWindow(
                        self.action_line,
                        cl_width,
                        top,
                        input_width - cl_width,
                        height,
                        true,
                    )?;
                    MoveWindow(
                        self.action_apply,
                        input_width,
                        top,
                        apply_size.cx,
                        height,
                        true,
                    )?;
                    MoveWindow(
                        self.action_cancel,
                        input_width + apply_size.cx,
                        top,
                        cancel_size.cx,
                        height,
                        true,
                    )?;
                    let preview_height = if self.action_prompt.get().is_merge() {
                        let chunk = self.action_prompt.get() == NativeActionPrompt::ResolveChunk;
                        let reference_width = if chunk { input_width / 2 } else { input_width };
                        let dropdown_height = (rect.bottom - top).max(height);
                        MoveWindow(
                            self.merge_reference,
                            0,
                            top,
                            reference_width,
                            dropdown_height,
                            true,
                        )?;
                        MoveWindow(
                            self.merge_chunk,
                            reference_width,
                            top,
                            input_width - reference_width,
                            dropdown_height,
                            true,
                        )?;
                        let preview_height = (rect.bottom - top - height).max(0) / 2;
                        let pane_gap = (4.0 * scale).round() as i32;
                        let stage_row_height = height;
                        let stage_button_count = self.merge_stage_buttons.len() as i32;
                        let stage_button_width = (rect.right / stage_button_count).max(1);
                        for (index, button) in self.merge_stage_buttons.iter().enumerate() {
                            let bx = stage_button_width * index as i32;
                            let bw = if index + 1 == self.merge_stage_buttons.len() {
                                (rect.right - bx).max(0)
                            } else {
                                (stage_button_width - pane_gap).max(0)
                            };
                            MoveWindow(
                                *button,
                                bx,
                                top + height + pane_gap,
                                bw,
                                stage_row_height,
                                true,
                            )?;
                        }
                        let panes_top = top + height + pane_gap + stage_row_height + pane_gap;
                        let panes_budget =
                            (preview_height - stage_row_height - pane_gap * 2).max(0);
                        let three_pane_height = (panes_budget * 3) / 5;
                        let selected_height = (panes_budget - three_pane_height - pane_gap).max(0);
                        let columns =
                            crate::conflict_preview::three_pane_columns(rect.right, pane_gap);
                        for (pane, (col_x, col_w)) in self.merge_panes.iter().zip(columns) {
                            MoveWindow(*pane, col_x, panes_top, col_w, three_pane_height, true)?;
                        }
                        MoveWindow(
                            self.merge_preview,
                            0,
                            panes_top + three_pane_height + pane_gap,
                            rect.right,
                            selected_height,
                            true,
                        )?;
                        preview_height
                    } else {
                        0
                    };
                    status_height + height + preview_height
                } else {
                    0
                }
            };
            if !inline_merge_open {
                rect.bottom = (rect.bottom - status_height).max(0);
            }
            let content_top = toolbar_height + action_height;
            let sidebar_top = if action_height > 0 { content_top } else { 0 };
            let source_height = (if has_sources { 36.0 } else { 26.0 } * scale).round() as i32;
            let inset = (10.0 * scale).round() as i32;
            let gap = (8.0 * scale).round() as i32;
            let _ = ShowWindow(
                self.chrome.source_caption,
                if has_sources { SW_SHOW } else { SW_HIDE },
            );
            let source_top = sidebar_top + gap;
            let source_slot_height = source_height - gap;
            let caption_width = if has_sources {
                let dc = windows::Win32::Graphics::Gdi::GetDC(Some(self.chrome.source_caption));
                let font = windows::Win32::Graphics::Gdi::HFONT(
                    SendMessageW(self.chrome.source_caption, WM_GETFONT, None, None).0 as *mut _,
                );
                let previous = windows::Win32::Graphics::Gdi::SelectObject(dc, font.into());
                let mut measured = RECT::default();
                windows::Win32::Graphics::Gdi::DrawTextW(
                    dc,
                    &mut "Change".encode_utf16().collect::<Vec<_>>(),
                    &mut measured,
                    windows::Win32::Graphics::Gdi::DT_CALCRECT
                        | windows::Win32::Graphics::Gdi::DT_SINGLELINE,
                );
                windows::Win32::Graphics::Gdi::SelectObject(dc, previous);
                windows::Win32::Graphics::Gdi::ReleaseDC(Some(self.chrome.source_caption), dc);
                measured.right
            } else {
                0
            };
            MoveWindow(
                self.chrome.source_caption,
                inset,
                source_top,
                caption_width,
                source_slot_height,
                true,
            )?;
            let picker_inset = inset + if has_sources { caption_width + gap } else { 0 };
            if !self.source_combo.is_invalid() {
                let _ = ShowWindow(
                    self.source_combo,
                    if has_sources { SW_SHOW } else { SW_HIDE },
                );
                let button_height = (26.0 * scale).round() as i32;
                let button_top = source_top + (source_slot_height - button_height) / 2;
                SetWindowPos(
                    self.source_combo,
                    None,
                    picker_inset,
                    button_top,
                    (tree_width - picker_inset - inset).max(0),
                    button_height,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                )?;
                let _ = InvalidateRect(Some(self.source_combo), None, false);
            }
            let _ = ShowWindow(
                self.chrome.source,
                if has_sources { SW_HIDE } else { SW_SHOW },
            );
            MoveWindow(
                self.chrome.source,
                inset,
                source_top,
                (tree_width - inset * 2).max(0),
                source_slot_height,
                true,
            )?;
            let search_left = inset;
            let search_top = sidebar_top + source_height + gap;
            let search_width = (tree_width - inset * 2).max(0);
            let search_height = (28.0 * scale).round() as i32;
            // Built-in STATIC lacks CS_HREDRAW; discard preserved bits and invalidate
            // the full control so rounded right borders never leave ghost trails.
            SetWindowPos(
                self.chrome.search_field,
                None,
                search_left,
                search_top,
                search_width,
                search_height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
            )?;
            let _ = InvalidateRect(Some(self.chrome.search_field), None, false);
            let left_margin = (30.0 * scale).round() as i32;
            let right_margin = (7.0 * scale).round() as i32;
            let dc = windows::Win32::Graphics::Gdi::GetDC(Some(self.chrome.search));
            let font = windows::Win32::Graphics::Gdi::HFONT(
                SendMessageW(self.chrome.search, WM_GETFONT, None, None).0 as *mut _,
            );
            let previous = windows::Win32::Graphics::Gdi::SelectObject(dc, font.into());
            let mut metrics = windows::Win32::Graphics::Gdi::TEXTMETRICW::default();
            let measured = windows::Win32::Graphics::Gdi::GetTextMetricsW(dc, &mut metrics);
            windows::Win32::Graphics::Gdi::SelectObject(dc, previous);
            windows::Win32::Graphics::Gdi::ReleaseDC(Some(self.chrome.search), dc);
            measured.ok()?;
            let edge =
                windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CYEDGE, self.dpi_y.get());
            let text_height = metrics.tmHeight.min((search_height - edge * 2).max(0));
            // The Edit's clipping rectangle excludes the fixed icon and border.
            SetWindowPos(
                self.chrome.search,
                Some(HWND_TOP),
                search_left + left_margin,
                search_top + search_height - edge - text_height,
                (search_width - left_margin - right_margin).max(0),
                text_height,
                SWP_NOACTIVATE,
            )?;
            SendMessageW(
                self.chrome.search,
                windows::Win32::UI::Controls::EM_SETMARGINS,
                Some(WPARAM(
                    (windows::Win32::UI::WindowsAndMessaging::EC_LEFTMARGIN
                        | windows::Win32::UI::WindowsAndMessaging::EC_RIGHTMARGIN)
                        as usize,
                )),
                Some(LPARAM(0)),
            );
            self.layout_search_actions()?;
            let tree_top = sidebar_top + source_height + toolbar_height + gap;
            let pane_left = tree_width + separator;
            let pane_width = (rect.right - pane_left).max(0);
            let find_open = self.find.borrow().open && !self.chrome.find_field.is_invalid();
            let find_bar_height = if find_open {
                (36.0 * scale).round() as i32
            } else {
                0
            };
            if !self.chrome.find_field.is_invalid() {
                let show = if find_open { SW_SHOW } else { SW_HIDE };
                for control in [
                    self.chrome.find_field,
                    self.chrome.find_input,
                    self.chrome.find_status,
                    self.chrome.find_case,
                    self.chrome.find_prev,
                    self.chrome.find_next,
                    self.chrome.find_close,
                ] {
                    let _ = ShowWindow(control, show);
                }
                if find_open {
                    let pad = (8.0 * scale).round() as i32;
                    let btn_gap = (4.0 * scale).round() as i32;
                    let ctrl_h = (26.0 * scale).round() as i32;
                    let ctrl_top = content_top + ((find_bar_height - 1) - ctrl_h) / 2;
                    let close_w = (26.0 * scale).round() as i32;
                    let nav_w = (26.0 * scale).round() as i32;
                    let case_w = (30.0 * scale).round() as i32;
                    let status_w = (78.0 * scale).round() as i32;
                    let close_left = (rect.right - pad - close_w).max(pane_left + pad);
                    let next_left = (close_left - btn_gap - nav_w).max(pane_left + pad);
                    let prev_left = (next_left - btn_gap - nav_w).max(pane_left + pad);
                    let case_left = (prev_left - btn_gap - case_w).max(pane_left + pad);
                    let status_left = (case_left - btn_gap - status_w).max(pane_left + pad);
                    let field_left = pane_left + pad;
                    let field_max_w = (status_left - pad - field_left).max(0);
                    let field_w = field_max_w.min((360.0 * scale).round() as i32);

                    SetWindowPos(
                        self.chrome.find_field,
                        None,
                        field_left,
                        ctrl_top,
                        field_w,
                        ctrl_h,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                    )?;
                    let _ = InvalidateRect(Some(self.chrome.find_field), None, false);

                    let find_text_h = metrics.tmHeight.min((ctrl_h - edge * 2).max(0));
                    SetWindowPos(
                        self.chrome.find_input,
                        Some(HWND_TOP),
                        field_left + left_margin,
                        ctrl_top + ctrl_h - edge - find_text_h,
                        (field_w - left_margin - right_margin).max(0),
                        find_text_h,
                        SWP_NOACTIVATE,
                    )?;
                    SendMessageW(
                        self.chrome.find_input,
                        windows::Win32::UI::Controls::EM_SETMARGINS,
                        Some(WPARAM(
                            (windows::Win32::UI::WindowsAndMessaging::EC_LEFTMARGIN
                                | windows::Win32::UI::WindowsAndMessaging::EC_RIGHTMARGIN)
                                as usize,
                        )),
                        Some(LPARAM(0)),
                    );

                    for (control, left, width) in [
                        (self.chrome.find_status, status_left, status_w),
                        (self.chrome.find_case, case_left, case_w),
                        (self.chrome.find_prev, prev_left, nav_w),
                        (self.chrome.find_next, next_left, nav_w),
                        (self.chrome.find_close, close_left, close_w),
                    ] {
                        SetWindowPos(
                            control,
                            None,
                            left,
                            ctrl_top,
                            width,
                            ctrl_h,
                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                        )?;
                        let _ = InvalidateRect(Some(control), None, false);
                    }
                    let bar_dirty = RECT {
                        left: pane_left,
                        top: content_top,
                        right: rect.right,
                        bottom: content_top + find_bar_height,
                    };
                    let _ = InvalidateRect(Some(frame), Some(&bar_dirty), true);
                }
            }
            let pane_top = content_top + find_bar_height;
            MoveWindow(
                self.tree,
                0,
                tree_top,
                tree_width,
                (rect.bottom - tree_top).max(0),
                true,
            )?;
            MoveWindow(
                self.pane,
                pane_left,
                pane_top,
                pane_width,
                (rect.bottom - pane_top).max(0),
                true,
            )?;
            // Invalidate the swept splitter track on the parent frame so previous
            // splitter borders in the exposed sidebar gaps are erased.
            if let Some(old_edge) = previous_tree_width.filter(|&edge| edge != tree_width) {
                let dirty = RECT {
                    left: old_edge.min(tree_width),
                    top: 0,
                    right: old_edge.max(tree_width) + separator,
                    bottom: rect.bottom,
                };
                let _ = InvalidateRect(Some(frame), Some(&dirty), true);
            }
            let _ = InvalidateRect(Some(self.pane), None, false);
            Ok(())
        }
    }

    fn measurement_file(&self, previous: Option<&MeasuredPaint>) -> Option<Rc<TextFile>> {
        self.record_render_work(|work| work.source_projections += 1);
        let files = self.files.borrow();
        let file = files.get(self.selected.get())?;
        Some(
            previous
                .filter(|paint| {
                    paint.key.owner.same_binding(&self.document_owner())
                        && paint.file.as_ref() == file
                })
                .map_or_else(|| Rc::new(file.clone()), |paint| paint.file.clone()),
        )
    }

    #[cfg(any(test, feature = "test-probe"))]
    fn visible_text(&self) -> String {
        let files = self.files.borrow();
        let index = self.selected.get();
        let Some(file) = files.get(index) else {
            return "No changed files".to_owned();
        };
        if let Some(notice) = file
            .notice
            .as_ref()
            .filter(|_| !(self.live_loading.get() && self.live_confirmed_source_body()))
        {
            return notice.clone();
        }
        let mut labels = Vec::new();
        for row in self.visual_rows_for(index, file) {
            if let VisualRow::Fold(range) = row {
                labels.push(diff_layout::fold_label(&range));
                continue;
            }
            let VisualRow::Source { old, new } = row else {
                unreachable!()
            };
            // Same side choice as draw_rows. Unified shows the new side, except a delete shows the old side.
            let sides = if self.split.get() {
                vec![(old, &file.old), (new, &file.new)]
            } else if new.is_none() {
                vec![(old, &file.old)]
            } else {
                vec![(new, &file.new)]
            };
            for (span, source) in sides {
                if let Some((index, span)) = span {
                    labels.push(drawn_label(
                        file.rows[index].kind,
                        span.number,
                        source.slice(span.start, span.end).unwrap_or(""),
                    ));
                }
            }
        }
        labels.join("\n")
    }

    fn sidebar_pointer(&self, message: u32, lparam: LPARAM) -> windows::core::Result<()> {
        let x = (lparam.0 as u16 as i16) as i32;
        if message == WM_LBUTTONDOWN {
            let mut pane = RECT::default();
            let mut origin = windows::Win32::Foundation::POINT::default();
            // SAFETY: Owned pane/frame HWNDs and stack geometry remain live during these calls.
            unsafe {
                GetWindowRect(self.pane, &mut pane)?;
                origin.x = pane.left;
                origin.y = pane.top;
                windows::Win32::Graphics::Gdi::ScreenToClient(self.frame, &mut origin).ok()?;
            }
            let width = (shell::SPLITTER_WIDTH * self.dpi_x.get() as f32 / 96.0).round() as i32;
            if x < origin.x - width || x >= origin.x {
                return Ok(());
            }
            self.dragging_sidebar.set(Some(x - (origin.x - width)));
            // SAFETY: The publishing STA takes capture only for its own frame.
            unsafe {
                SetCapture(self.frame);
                if windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() != self.frame {
                    return Err(windows::core::Error::from_thread());
                }
            }
        } else if let Some(offset) = self.dragging_sidebar.get() {
            // Store DIPs so resize and DPI changes retain the user's width.
            self.sidebar_dips.set(Some(
                ((x - offset).max(0) as f32) * 96.0 / self.dpi_x.get() as f32,
            ));
            self.resize(self.frame)?;
            if message == WM_LBUTTONUP {
                self.dragging_sidebar.set(None);
                // SAFETY: The matching button-down acquired this frame's capture.
                unsafe {
                    ReleaseCapture()?;
                }
            }
        }
        Ok(())
    }

    fn navigate_file(&self, forward: bool) -> windows::core::Result<()> {
        let next = {
            let files = self.file_navigation.borrow();
            let position = files
                .iter()
                .position(|file| file.file == self.selected.get());
            position
                .and_then(|position| {
                    if forward {
                        files.get(position + 1)
                    } else {
                        position.checked_sub(1).and_then(|index| files.get(index))
                    }
                })
                .and_then(|file| self.tree_items.borrow().get(file.file).copied())
        };
        let Some(next) = next.filter(|item| item.0 != 0) else {
            return Ok(());
        };
        // The actual tree selection owns presentation replacement; toolbar
        // and keyboard routes never implement a second file-selection state.
        // SAFETY: The indexed item was inserted in this owned tree on this STA.
        unsafe {
            if SendMessageW(
                self.tree,
                windows::Win32::UI::Controls::TVM_SELECTITEM,
                Some(WPARAM(windows::Win32::UI::Controls::TVGN_CARET as usize)),
                Some(LPARAM(next.0)),
            )
            .0 == 0
            {
                return Err(windows::core::Error::from_thread());
            }
        }
        Ok(())
    }

    fn land_first_change(&self) -> windows::core::Result<bool> {
        if !self.pending_first_change.get() {
            return Ok(false);
        }
        if self.pending_navigation.borrow().is_some() {
            self.pending_first_change.set(false);
            self.pending_change_edge.replace(None);
            return Ok(false);
        }
        let backward = {
            let edge = self.pending_change_edge.borrow();
            edge.as_ref().is_some_and(|edge| {
                !edge.forward
                    && edge.owner == self.document_owner()
                    && Some(&edge.identity) == self.document_identity(self.selected.get()).as_ref()
            })
        };
        if self.live_loading.get() {
            return Ok(false);
        }
        let files = self.files.borrow();
        let Some(file) = files
            .get(self.selected.get())
            .filter(|file| file.notice.is_none())
        else {
            return Ok(false);
        };
        let index = if backward {
            file.change_rows().last()
        } else {
            file.change_rows().next()
        };
        let Some(index) = index else {
            self.pending_first_change.set(false);
            self.pending_change_edge.replace(None);
            return Ok(false);
        };
        let snapshot = self
            .visible
            .lock()
            .map_err(|error| invalid_text(error.to_string()))?;
        let Some(row) = snapshot
            .rows
            .iter()
            .find(|row| row.file == self.selected.get() && row.row_index == index)
        else {
            return Ok(false);
        };
        let position = (row.top * snapshot.pixels_per_dip).floor() as i32;
        drop(snapshot);
        drop(files);
        self.pending_first_change.set(false);
        self.pending_change_edge.replace(None);

        let previous = self.scroll_y.get();
        self.set_scroll(position)?;
        self.selected_change.set(Some(index));
        self.publish_command_state()?;
        (self.diagnostic)(&format!(
            "native first-change landing: file={} row={index} scroll_y={} edge={}",
            self.selected.get(),
            self.scroll_y.get(),
            if backward { "last" } else { "first" },
        ))
        .map_err(invalid_text)?;
        Ok(previous != self.scroll_y.get())
    }

    fn change_destinations(&self) -> windows::core::Result<(Option<usize>, Option<usize>)> {
        if let Some(paint) = self.measured_paint.borrow().as_ref().filter(|paint| {
            paint.key.presentation == self.presentation.get()
                && paint.rows.len() == self.layouts.borrow().len()
                && !self.live_loading.get()
                && paint.file.notice.is_none()
        }) {
            return Ok(paint
                .navigation
                .destinations(self.selected_change.get(), self.scroll_y.get()));
        }

        let files = self.files.borrow();
        let Some(file) = files
            .get(self.selected.get())
            .filter(|file| file.notice.is_none() && !self.live_loading.get())
        else {
            return Ok((None, None));
        };
        // A replacement's adjacent deleted and inserted rows are one change.
        self.record_render_work(|work| work.navigation_scans += file.rows.len());
        let changes: Vec<usize> = file.change_rows().collect();
        if let Some(index) = self
            .selected_change
            .get()
            .and_then(|selected| changes.iter().position(|row| *row == selected))
        {
            return Ok((
                index.checked_sub(1).map(|index| changes[index]),
                changes.get(index + 1).copied(),
            ));
        }
        let snapshot = self
            .visible
            .lock()
            .map_err(|error| invalid_text(error.to_string()))?;
        let mut previous = None;
        let mut next = None;
        for index in changes {
            let position = snapshot
                .rows
                .iter()
                .find(|row| row.file == self.selected.get() && row.row_index == index)
                .map(|row| (row.top * snapshot.pixels_per_dip).floor() as i32);
            if position.is_some_and(|position| position < self.scroll_y.get()) {
                previous = Some(index);
            } else if next.is_none() {
                next = Some(index);
            }
        }
        Ok((previous, next))
    }

    fn navigate_change(&self, forward: bool) -> windows::core::Result<()> {
        // Resolve wrapped row geometry from this presentation, never from line
        // counts or a second source/hunk inventory.
        // SAFETY: This STA owns the pane. No Rust borrow spans paint dispatch.
        unsafe {
            UpdateWindow(self.pane).ok()?;
        }
        let (previous, next) = self.change_targets()?;
        if let Some((file, index)) = if forward { next } else { previous } {
            if file != self.selected.get() {
                if !self.confirm_discard_dirty_conflict_draft("Switch file") {
                    return Ok(());
                }
                self.pending_change_edge.replace(Some(PendingChangeEdge {
                    owner: self.document_owner(),
                    identity: self.document_identity(file).ok_or_else(unavailable)?,
                    forward,
                }));
                self.pending_first_change.set(true);
                self.focus_file(file)?;
                self.draw_rows()?;
                return self.publish_command_state();
            }
            let snapshot = self
                .visible
                .lock()
                .map_err(|error| invalid_text(error.to_string()))?;
            let row = snapshot
                .rows
                .iter()
                .find(|row| row.file == self.selected.get() && row.row_index == index)
                .ok_or_else(|| invalid_text("native change has no presented row geometry"))?;
            let position = (row.top * snapshot.pixels_per_dip).floor() as i32;
            let start = row.start;
            drop(snapshot);
            self.set_scroll(position)?;
            self.selected_change.set(Some(index));
            // SAFETY: The owned pane and this presentation remain live on this STA.
            unsafe {
                UpdateWindow(self.pane).ok()?;
            }
            let snapshot = self
                .visible
                .lock()
                .map_err(|error| invalid_text(error.to_string()))?;
            emit_live_observe(
                &self.diagnostic,
                LiveObserve {
                    stage: "change-navigation",
                    hwnd: self.pane,
                    command_id: None,
                    generation: snapshot.generation,
                    presentation: snapshot.presentation,
                    document_chars: snapshot.text.len(),
                    split: snapshot.split,
                    scroll_y: snapshot.scroll_y,
                    range: snapshot.range,
                    dest_start: Some(start),
                    detail: None,
                },
            )?;
        }
        self.publish_command_state()
    }

    fn install_find_input_subclass(&self) {
        if self.chrome.find_input.is_invalid() {
            return;
        }
        // SAFETY: Frame GWLP_USERDATA already points to this live State, and Drop restores
        // the original WNDPROC before GWLP_USERDATA is cleared.
        unsafe {
            SetWindowLongPtrW(self.chrome.find_input, GWLP_USERDATA, self.frame.0 as isize);
            let prev = SetWindowLongPtrW(
                self.chrome.find_input,
                GWLP_WNDPROC,
                find_edit_subclass_proc as *const () as isize,
            );
            self.chrome.find_input_prev_proc.set(prev);
        }
    }

    fn is_find_control(&self, hwnd: HWND) -> bool {
        !hwnd.is_invalid()
            && [
                self.chrome.find_field,
                self.chrome.find_input,
                self.chrome.find_status,
                self.chrome.find_case,
                self.chrome.find_prev,
                self.chrome.find_next,
                self.chrome.find_close,
            ]
            .contains(&hwnd)
    }

    fn handle_find_escape(&self, message: &MSG) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
        if message.message == WM_KEYDOWN
            && message.wParam.0 as u16 == VK_ESCAPE.0
            && self.find.borrow().open
            && self.is_find_control(message.hwnd)
        {
            // SAFETY: The publishing STA dispatches to its own live frame.
            unsafe {
                SendMessageW(
                    self.frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::FIND_CLOSE)),
                    Some(LPARAM(0)),
                );
            }
            return true;
        }
        false
    }

    fn selected_single_line_for_find(&self) -> windows::core::Result<Option<String>> {
        let selected = self
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .selection;
        let Some(selected) = selected else {
            return Ok(None);
        };
        if selected.whole_source {
            return Ok(None);
        }
        let runs = self.layouts.borrow();
        let mut text = String::new();
        for run in runs
            .iter()
            .filter(|r| r.selectable && r.side == selected.side)
        {
            let bounds = run.body_bounds();
            let start = selected.start.max(bounds.start);
            let end = selected.end.min(bounds.end);
            if start < end {
                if !text.is_empty() {
                    return Ok(None);
                }
                text.push_str(&run.text.text()[start - run.start..end - run.start]);
                if end == bounds.end && selected.end > end {
                    return Ok(None);
                }
            }
        }
        if text.is_empty() || text.contains(['\r', '\n']) {
            return Ok(None);
        }
        Ok(Some(text))
    }

    fn first_visible_row_index(&self) -> Option<usize> {
        let paint = self.measured_paint.borrow();
        let paint = paint.as_ref()?;
        let offset = self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
        let first = paint.rows.partition_point(|row| row.bottom <= offset);
        paint.rows[first..].iter().find_map(|row| match row.kind {
            RowPaintKind::Source { row_index, .. } => Some(row_index),
            _ => None,
        })
    }

    fn sync_find_controls(&self) -> windows::core::Result<()> {
        if self.chrome.find_field.is_invalid() {
            return Ok(());
        }
        let (status, has_matches) = {
            let find = self.find.borrow();
            (find.status_text(), !find.matches.is_empty())
        };
        let wide: Vec<u16> = status.encode_utf16().chain([0]).collect();
        // SAFETY: All find controls are owned by this frame on this STA.
        unsafe {
            SetWindowTextW(self.chrome.find_status, PCWSTR(wide.as_ptr()))?;
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                self.chrome.find_prev,
                has_matches,
            );
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                self.chrome.find_next,
                has_matches,
            );
            for control in [
                self.chrome.find_status,
                self.chrome.find_case,
                self.chrome.find_prev,
                self.chrome.find_next,
            ] {
                let _ = InvalidateRect(Some(control), None, false);
            }
        }
        Ok(())
    }

    fn sync_find_matches_for_presentation(&self) -> windows::core::Result<()> {
        if !self.find.borrow().open {
            return Ok(());
        }
        let first_visible = self.first_visible_row_index();
        let files = self.files.borrow();
        let file = files.get(self.selected.get());
        self.find
            .borrow_mut()
            .recompute(file, self.split.get(), first_visible);
        drop(files);
        self.sync_find_controls()
    }

    fn open_find_bar(&self) -> windows::core::Result<()> {
        let was_open = self.find.borrow().open;
        let focus_in_find = if self.chrome.find_input.is_invalid() {
            false
        } else {
            // SAFETY: Querying focus on this STA thread.
            unsafe {
                windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() == self.chrome.find_input
            }
        };
        let seeded = if !focus_in_find {
            self.selected_single_line_for_find()?
        } else {
            None
        };
        {
            let mut find = self.find.borrow_mut();
            find.open = true;
            if let Some(ref seed) = seeded {
                find.query = seed.clone();
            }
        }
        if let Some(seed) = seeded {
            if !self.chrome.find_input.is_invalid() {
                let wide: Vec<u16> = seed.encode_utf16().chain([0]).collect();
                self.suppress_find_input_change.set(true);
                // SAFETY: Owned EDIT control copies the UTF-16 buffer synchronously.
                let set_result =
                    unsafe { SetWindowTextW(self.chrome.find_input, PCWSTR(wide.as_ptr())) };
                self.suppress_find_input_change.set(false);
                set_result?;
            }
        }
        if !was_open {
            self.resize(self.frame)?;
        }
        if !self.chrome.find_input.is_invalid() {
            // SAFETY: Owned EDIT control on this STA.
            unsafe {
                let _ = SetFocus(Some(self.chrome.find_input));
                SendMessageW(
                    self.chrome.find_input,
                    windows::Win32::UI::Controls::EM_SETSEL,
                    Some(WPARAM(0)),
                    Some(LPARAM(-1)),
                );
                let _ = InvalidateRect(Some(self.chrome.find_field), None, false);
            }
        }
        self.recompute_find(true)
    }

    fn close_find_bar(&self) -> windows::core::Result<()> {
        if !self.find.borrow().open {
            return Ok(());
        }
        self.find.borrow_mut().open = false;
        self.resize(self.frame)?;
        // SAFETY: Owned pane on this STA.
        unsafe {
            let _ = SetFocus(Some(self.pane));
            InvalidateRect(Some(self.pane), None, false).ok()?;
        }
        self.publish_command_state()
    }

    fn on_find_query_changed(&self) -> windows::core::Result<()> {
        if self.suppress_find_input_change.get() || self.chrome.find_input.is_invalid() {
            return Ok(());
        }
        let query = self.action_edit_text(self.chrome.find_input)?;
        self.find.borrow_mut().query = query;
        self.recompute_find(true)
    }

    fn toggle_find_case(&self) -> windows::core::Result<()> {
        {
            let mut find = self.find.borrow_mut();
            find.case_sensitive = !find.case_sensitive;
        }
        self.recompute_find(true)
    }

    fn recompute_find(&self, jump_to_match: bool) -> windows::core::Result<()> {
        let first_visible = self.first_visible_row_index();
        {
            let files = self.files.borrow();
            let file = files.get(self.selected.get());
            self.find
                .borrow_mut()
                .recompute(file, self.split.get(), first_visible);
        }
        self.sync_find_controls()?;
        if jump_to_match && self.find.borrow().active_match().is_some() {
            self.jump_to_active_find_match()?;
        } else {
            // SAFETY: Owned pane on this STA.
            unsafe {
                InvalidateRect(Some(self.pane), None, false).ok()?;
            }
        }
        self.publish_command_state()
    }

    fn navigate_find(&self, forward: bool) -> windows::core::Result<()> {
        let (is_open, has_query) = {
            let find = self.find.borrow();
            (find.open, !find.query.is_empty())
        };
        if !has_query {
            return self.open_find_bar();
        }
        if !is_open {
            self.find.borrow_mut().open = true;
            self.resize(self.frame)?;
            self.sync_find_matches_for_presentation()?;
        }
        if self.find.borrow_mut().step(forward).is_some() {
            self.sync_find_controls()?;
            self.jump_to_active_find_match()?;
        } else {
            self.sync_find_controls()?;
        }
        self.publish_command_state()
    }

    fn jump_to_active_find_match(&self) -> windows::core::Result<()> {
        let Some(matched) = self.find.borrow().active_match().copied() else {
            return Ok(());
        };
        if self.measured_paint.borrow().is_none() {
            self.draw_rows()?;
        }
        let find_row_bounds = || -> windows::core::Result<Option<(f32, f32, usize)>> {
            let snapshot = self
                .visible
                .lock()
                .map_err(|error| invalid_text(error.to_string()))?;
            let found = snapshot
                .rows
                .iter()
                .find(|row| {
                    row.file == self.selected.get()
                        && row.row_index == matched.row_index
                        && (row.side == matched.side || matched.mirror_context)
                })
                .map(|row| (row.top, snapshot.pixels_per_dip, row.start));
            Ok(found)
        };
        let mut target = find_row_bounds()?;
        if target.is_none() {
            let row_count = self
                .files
                .borrow()
                .get(self.selected.get())
                .map_or(0, |file| file.rows.len());
            if matched.row_index < row_count {
                let mut folds = self.folds.borrow_mut();
                if !folds
                    .expanded
                    .iter()
                    .any(|range| range.contains(&matched.row_index))
                {
                    folds.expanded.push(
                        matched
                            .row_index
                            .saturating_sub(diff_layout::CONTEXT_RADIUS)
                            ..matched
                                .row_index
                                .saturating_add(diff_layout::CONTEXT_RADIUS + 1)
                                .min(row_count),
                    );
                }
            }
            self.replace_presentation()?;
            self.draw_rows()?;
            target = find_row_bounds()?;
        }
        if let Some((row_top_dips, pixels_per_dip, row_start)) = target {
            let (match_top_dips, match_bottom_dips) = {
                let runs = self.layouts.borrow();
                runs.iter()
                    .find(|run| run.start == row_start)
                    .and_then(|run| {
                        let doc_start = run.start + run.body + matched.body_start;
                        let doc_end = run.start + run.body + matched.body_end;
                        run.rectangles(doc_start, doc_end).ok().and_then(|hits| {
                            let first = hits.first()?;
                            let last = hits.last()?;
                            Some((first.top, last.top + last.height))
                        })
                    })
                    .unwrap_or((row_top_dips, row_top_dips + 20.0))
            };
            let top_px = (match_top_dips * pixels_per_dip).floor() as i32;
            let bottom_px = (match_bottom_dips * pixels_per_dip).ceil() as i32;
            let scroll = self.scroll_y.get();
            let page = self.page_height.get();
            if page <= 0 || top_px < scroll || bottom_px > scroll + page {
                let desired = if page > 0 {
                    (top_px - page / 3).max(0)
                } else {
                    top_px.max(0)
                };
                self.set_scroll(desired)?;
            }
        }
        // SAFETY: Owned pane on this STA.
        unsafe {
            InvalidateRect(Some(self.pane), None, false).ok()?;
        }
        Ok(())
    }

    fn change_targets(&self) -> windows::core::Result<ChangeTargets> {
        let (previous, next) = self.change_destinations()?;
        let selected = self.selected.get();
        let mut targets = (
            previous.map(|row| (selected, row)),
            next.map(|row| (selected, row)),
        );
        if self.live_loading.get()
            || self
                .files
                .borrow()
                .get(selected)
                .is_none_or(|file| file.notice.is_some())
            || (self.pending_first_change.get() && self.pending_change_edge.borrow().is_some())
        {
            return Ok((None, None));
        }
        let files = self.file_navigation.borrow();
        let Some(position) = files.iter().position(|file| file.file == selected) else {
            return Ok(targets);
        };
        if targets.0.is_none() {
            targets.0 = files[..position]
                .iter()
                .rev()
                .find_map(|file| file.last.map(|row| (file.file, row)));
        }
        if targets.1.is_none() {
            targets.1 = files[position + 1..]
                .iter()
                .find_map(|file| file.first.map(|row| (file.file, row)));
        }
        Ok(targets)
    }

    fn source_row_at_screen_point(
        &self,
        screen_x: i32,
        screen_y: i32,
    ) -> Option<(usize, soda_ui_contract::NativeNoteSide, u64)> {
        let mut pt = windows::Win32::Foundation::POINT {
            x: screen_x,
            y: screen_y,
        };
        // SAFETY: self.pane is owned by this STA.
        unsafe {
            if !windows::Win32::Graphics::Gdi::ScreenToClient(self.pane, &mut pt).as_bool() {
                return None;
            }
        }
        let dip_x = pt.x as f32 * 96.0 / self.dpi_x.get() as f32;
        let doc_y = (pt.y + self.scroll_y.get()) as f32 * 96.0 / self.dpi_y.get() as f32;
        let measured = self.measured_paint.borrow();
        let measured = measured.as_ref()?;
        let mut fallback = None;
        for row in &measured.rows {
            if doc_y >= row.top && doc_y < row.bottom {
                if let RowPaintKind::Source {
                    column_x,
                    column_width,
                    row_index,
                    side,
                    line_number,
                    ..
                } = row.kind
                {
                    if dip_x >= column_x && dip_x < column_x + column_width {
                        return Some((row_index, side, line_number));
                    }
                    if fallback.is_none() {
                        fallback = Some((row_index, side, line_number));
                    }
                }
            }
        }
        fallback
    }

    fn mutable_file_available(&self) -> (bool, bool) {
        let mutable_source = matches!(self.live, Some(LiveBridge::Sources(_)))
            && self.live_actions_enabled.get()
            && *self.live_source_identity.borrow() == SourceIdentity::WorkingSet
            && self.has_action_owner()
            && !self.action_in_flight.get();
        let (known, merge) = {
            let inventory = self.live_merge_files.borrow();
            let active = self.live_active.borrow();
            let merge = inventory.as_ref().and_then(|files| {
                files.iter().find(|file| {
                    active
                        .as_ref()
                        .is_some_and(|(path, cl)| file.file == *path && file.changelist == *cl)
                })
            });
            (inventory.is_some(), merge.is_some())
        };
        (mutable_source && known && !merge, mutable_source && merge)
    }

    fn context_menu(&self, position: LPARAM) -> windows::core::Result<()> {
        let context_error = |operation: &str, error: windows::core::Error| {
            windows::core::Error::new(
                error.code(),
                format!("native context menu {operation}: {error}"),
            )
        };
        let cleanup = self
            .control_font
            .borrow()
            .as_ref()
            .map(|font| font.1.clone())
            .ok_or_else(unavailable)?;
        let (x, y) = if position.0 == -1 {
            let mut rect = RECT::default();
            // SAFETY: self.pane is owned by this STA.
            unsafe {
                GetWindowRect(self.pane, &mut rect)
                    .map_err(|e| context_error("pane rectangle", e))?;
            }
            (rect.left, rect.top)
        } else {
            (
                position.0 as u16 as i16 as i32,
                (position.0 >> 16) as u16 as i16 as i32,
            )
        };
        let clicked_row = if position.0 == -1 {
            None
        } else {
            self.source_row_at_screen_point(x, y)
        };
        self.context_menu_row.set(clicked_row);
        let has_source = self
            .files
            .borrow()
            .get(self.selected.get())
            .is_some_and(|file| file.notice.is_none());
        let has_selection = self
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .selection
            .is_some();
        let can_comment = self.live.is_some() && self.has_action_owner() && has_source;
        let (mutable_file, _) = self.mutable_file_available();
        let chunk_span = clicked_row.and_then(|(row_index, _, _)| {
            self.files
                .borrow()
                .get(self.selected.get())
                .and_then(|file| crate::inline_comments::find_chunk_span_at_row(file, row_index))
        });
        let comment_label: Vec<u16> = match clicked_row {
            Some((_, side, line)) => format!(
                "Add comment on {} line {line}\tC",
                match side {
                    soda_ui_contract::NativeNoteSide::Old => "old",
                    soda_ui_contract::NativeNoteSide::New => "new",
                }
            ),
            None => "Add comment\tC".to_owned(),
        }
        .encode_utf16()
        .chain([0])
        .collect();
        // No layout/provider/selection lock or RefCell borrow crosses the
        // native menu's modal loop. The popup is owned, not attached to a frame.
        // SAFETY: This STA owns the popup/HWND; native calls copy labels and Menu frees HMENU after the modal loop.
        let command = unsafe {
            let popup = Menu(
                Some(CreatePopupMenu().map_err(|e| context_error("create", e))?),
                cleanup,
            );
            let menu = popup.0.ok_or_else(unavailable)?;
            AppendMenuW(
                menu,
                MF_STRING | if can_comment { MF_ENABLED } else { MF_GRAYED },
                ADD_COMMENT_COMMAND,
                PCWSTR(comment_label.as_ptr()),
            )
            .map_err(|e| context_error("append Add comment", e))?;
            if mutable_file && chunk_span.is_some() {
                AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())
                    .map_err(|e| context_error("append separator", e))?;
                AppendMenuW(
                    menu,
                    MF_STRING | MF_ENABLED,
                    REVERT_CHUNK_COMMAND,
                    w!("Revert chunk"),
                )
                .map_err(|e| context_error("append Revert chunk", e))?;
                AppendMenuW(
                    menu,
                    MF_STRING | MF_ENABLED,
                    ASSIGN_LINE_COMMAND,
                    w!("Assign chunk to changelist..."),
                )
                .map_err(|e| context_error("append Assign chunk", e))?;
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())
                .map_err(|e| context_error("append separator", e))?;
            AppendMenuW(
                menu,
                MF_STRING
                    | if has_source && has_selection {
                        MF_ENABLED
                    } else {
                        MF_GRAYED
                    },
                COPY_COMMAND,
                w!("Copy"),
            )
            .map_err(|e| context_error("append Copy", e))?;
            AppendMenuW(
                menu,
                MF_STRING | if has_source { MF_ENABLED } else { MF_GRAYED },
                SELECT_ALL_COMMAND,
                w!("Select all"),
            )
            .map_err(|e| context_error("append Select all", e))?;
            if self.live.is_some() && self.has_action_owner() {
                AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())
                    .map_err(|e| context_error("append separator", e))?;
                AppendMenuW(
                    menu,
                    MF_STRING | MF_ENABLED,
                    BLAME_OLD_COMMAND,
                    w!("Blame old"),
                )
                .map_err(|e| context_error("append Blame old", e))?;
                AppendMenuW(
                    menu,
                    MF_STRING | MF_ENABLED,
                    BLAME_NEW_COMMAND,
                    w!("Blame new"),
                )
                .map_err(|e| context_error("append Blame new", e))?;
            }
            windows::Win32::Foundation::SetLastError(windows::Win32::Foundation::WIN32_ERROR(0));
            signal_owned_modal_entered();
            let command = if worker_has_exited() {
                0
            } else {
                TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                    x,
                    y,
                    None,
                    self.frame,
                    None,
                )
                .0 as usize
            };
            if command == 0
                && windows::Win32::Foundation::GetLastError().0 != 0
                && !worker_has_exited()
            {
                return Err(context_error(
                    "track popup",
                    windows::core::Error::from_thread(),
                ));
            }
            command
        };
        // The menu has closed and its owned HMENU has been destroyed before
        // dispatching an action or opening another modal surface.
        match command {
            ADD_COMMENT_COMMAND => self.open_inline_composer_for_selection(),
            REVERT_CHUNK_COMMAND => self.revert_chunk_at_context_row(),
            ASSIGN_LINE_COMMAND => self.open_file_action(NativeActionPrompt::AssignLine),
            COPY_COMMAND => self.copy_selection(),
            SELECT_ALL_COMMAND => self.select_all(),
            BLAME_OLD_COMMAND => {
                self.open_blame_drawer(soda_ui_contract::NativeContextAction::Blame { old: true })
            }
            BLAME_NEW_COMMAND => {
                self.open_blame_drawer(soda_ui_contract::NativeContextAction::Blame { old: false })
            }
            _ => Ok(()), // Native cancellation is not an action failure.
        }
    }

    fn tree_context_menu(&self, position: LPARAM) -> windows::core::Result<()> {
        use windows::Win32::UI::Controls::{
            TVGN_CARET, TVHITTESTINFO, TVM_GETNEXTITEM, TVM_HITTEST, TVM_SELECTITEM,
        };
        let cleanup = self
            .control_font
            .borrow()
            .as_ref()
            .map(|font| font.1.clone())
            .ok_or_else(unavailable)?;
        let (x, y) = if position.0 == -1 {
            let mut rect = RECT::default();
            // SAFETY: self.tree is owned by this STA.
            unsafe { GetWindowRect(self.tree, &mut rect)? };
            (rect.left + 20, rect.top + 20)
        } else {
            (
                position.0 as u16 as i16 as i32,
                (position.0 >> 16) as u16 as i16 as i32,
            )
        };
        let hit_item = unsafe {
            let mut client_pt = windows::Win32::Foundation::POINT { x, y };
            if position.0 != -1
                && windows::Win32::Graphics::Gdi::ScreenToClient(self.tree, &mut client_pt)
                    .as_bool()
            {
                let mut ht = TVHITTESTINFO {
                    pt: client_pt,
                    ..Default::default()
                };
                let item = SendMessageW(
                    self.tree,
                    TVM_HITTEST,
                    None,
                    Some(LPARAM(&mut ht as *mut _ as isize)),
                )
                .0;
                if item != 0 {
                    SendMessageW(
                        self.tree,
                        TVM_SELECTITEM,
                        Some(WPARAM(TVGN_CARET as usize)),
                        Some(LPARAM(item)),
                    );
                    item
                } else {
                    SendMessageW(
                        self.tree,
                        TVM_GETNEXTITEM,
                        Some(WPARAM(TVGN_CARET as usize)),
                        None,
                    )
                    .0
                }
            } else {
                SendMessageW(
                    self.tree,
                    TVM_GETNEXTITEM,
                    Some(WPARAM(TVGN_CARET as usize)),
                    None,
                )
                .0
            }
        };
        if hit_item == 0 {
            return Ok(());
        }
        let item_lparam = unsafe {
            let mut tvi = TVITEMW {
                mask: TVIF_PARAM,
                hItem: HTREEITEM(hit_item),
                ..Default::default()
            };
            if SendMessageW(
                self.tree,
                windows::Win32::UI::Controls::TVM_GETITEMW,
                None,
                Some(LPARAM(&mut tvi as *mut _ as isize)),
            )
            .0 == 0
            {
                return Ok(());
            }
            tvi.lParam.0 as usize
        };
        let is_file = item_lparam < self.files.borrow().len();
        let (mutable_file, mutable_merge) = self.mutable_file_available();
        let is_reviewed = is_file && self.selected_is_reviewed();
        let review_label: Vec<u16> = if is_reviewed {
            "Unmark reviewed"
        } else {
            "Mark as reviewed"
        }
        .encode_utf16()
        .chain([0])
        .collect();

        // SAFETY: STA owns the popup menu and frame.
        let command = unsafe {
            let popup = Menu(Some(CreatePopupMenu()?), cleanup);
            let menu = popup.0.ok_or_else(unavailable)?;
            if is_file {
                AppendMenuW(
                    menu,
                    MF_STRING | MF_ENABLED,
                    shell::REVIEWED,
                    PCWSTR(review_label.as_ptr()),
                )?;
                AppendMenuW(
                    menu,
                    MF_STRING | MF_ENABLED,
                    TREE_COPY_PATH_COMMAND,
                    w!("Copy relative path"),
                )?;
                if mutable_file || mutable_merge {
                    AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
                }
                if mutable_file {
                    AppendMenuW(
                        menu,
                        MF_STRING | MF_ENABLED,
                        REVERT_FILE_COMMAND,
                        w!("Revert file..."),
                    )?;
                    AppendMenuW(
                        menu,
                        MF_STRING | MF_ENABLED,
                        ASSIGN_FILE_COMMAND,
                        w!("Assign file to changelist..."),
                    )?;
                }
                if mutable_merge {
                    AppendMenuW(
                        menu,
                        MF_STRING | MF_ENABLED,
                        RESOLVE_FILE_COMMAND,
                        w!("Resolve conflict..."),
                    )?;
                }
                if self.live.is_some() && self.has_action_owner() {
                    AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
                    AppendMenuW(
                        menu,
                        MF_STRING | MF_ENABLED,
                        BLAME_OLD_COMMAND,
                        w!("Blame old"),
                    )?;
                    AppendMenuW(
                        menu,
                        MF_STRING | MF_ENABLED,
                        BLAME_NEW_COMMAND,
                        w!("Blame new"),
                    )?;
                }
            } else {
                AppendMenuW(
                    menu,
                    MF_STRING | if mutable_file { MF_ENABLED } else { MF_GRAYED },
                    REVERT_CL_COMMAND,
                    w!("Revert changelist..."),
                )?;
                AppendMenuW(
                    menu,
                    MF_STRING | if mutable_file { MF_ENABLED } else { MF_GRAYED },
                    SUBMIT_CL_COMMAND,
                    w!("Submit changelist..."),
                )?;
            }
            if worker_has_exited() {
                0
            } else {
                TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                    x,
                    y,
                    None,
                    self.frame,
                    None,
                )
                .0 as usize
            }
        };
        match command {
            shell::REVIEWED => self.toggle_reviewed(),
            TREE_COPY_PATH_COMMAND => {
                let path = self
                    .files
                    .borrow()
                    .get(self.selected.get())
                    .map(|f| f.path.clone());
                if let Some(path) = path {
                    put_clipboard(self.frame, &path)?;
                    self.set_action_status(&format!("Copied path: {path}"))?;
                }
                Ok(())
            }
            REVERT_FILE_COMMAND => self.open_file_action(NativeActionPrompt::Revert),
            ASSIGN_FILE_COMMAND => self.open_file_action(NativeActionPrompt::Assign),
            RESOLVE_FILE_COMMAND => self.open_file_action(NativeActionPrompt::ResolveFile),
            REVERT_CL_COMMAND => self.open_file_action(NativeActionPrompt::RevertChangelist),
            SUBMIT_CL_COMMAND => self.open_file_action(NativeActionPrompt::SubmitChangelist),
            BLAME_OLD_COMMAND => {
                self.open_blame_drawer(soda_ui_contract::NativeContextAction::Blame { old: true })
            }
            BLAME_NEW_COMMAND => {
                self.open_blame_drawer(soda_ui_contract::NativeContextAction::Blame { old: false })
            }
            _ => Ok(()),
        }
    }

    fn layout_search_actions(&self) -> windows::core::Result<()> {
        // SAFETY: These native sibling controls are owned by this frame on its STA.
        unsafe {
            let mut field = RECT::default();
            let mut edit = RECT::default();
            GetWindowRect(self.chrome.search_field, &mut field)?;
            GetWindowRect(self.chrome.search, &mut edit)?;
            let mut origin = windows::Win32::Foundation::POINT {
                x: field.left,
                y: field.top,
            };
            windows::Win32::Graphics::Gdi::ScreenToClient(self.frame, &mut origin).ok()?;
            let edge =
                windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CYEDGE, self.dpi_y.get());
            let size = (field.bottom - field.top - edge * 2).max(0);
            let has_text = GetWindowTextLengthW(self.chrome.search) > 0;
            let right_inset = if has_text {
                size + edge * 2
            } else {
                (7.0 * self.dpi_x.get() as f32 / 96.0).round() as i32
            };
            let width = (field.right - right_inset - edit.left).max(0);
            if width != edit.right - edit.left {
                SetWindowPos(
                    self.chrome.search,
                    None,
                    0,
                    0,
                    width,
                    edit.bottom - edit.top,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                )?;
            }
            SetWindowPos(
                self.chrome.clear_search,
                Some(HWND_TOP),
                origin.x + field.right - field.left - edge - size,
                origin.y + edge,
                size,
                size,
                SWP_NOACTIVATE,
            )?;
            let _ = ShowWindow(
                self.chrome.clear_search,
                if has_text { SW_SHOW } else { SW_HIDE },
            );
            let _ = InvalidateRect(Some(self.chrome.search_field), None, false);
        }
        Ok(())
    }

    fn install_tooltips(&self, cleanup: Rc<RefCell<Option<String>>>) -> windows::core::Result<()> {
        use windows::core::PWSTR;
        use windows::Win32::UI::Controls::*;
        // SAFETY: This STA owns the frame, controls and tooltip. The tooltip copies
        // each tool record. Its text callback borrows State only while State is live.
        unsafe {
            let window = Frame(
                CreateWindowExW(
                    WS_EX_TOPMOST,
                    TOOLTIPS_CLASSW,
                    PCWSTR::null(),
                    WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    Some(self.frame),
                    None,
                    Some(GetModuleHandleW(None)?.into()),
                    None,
                )?,
                cleanup,
            );
            let mut client = RECT::default();
            GetClientRect(self.frame, &mut client)?;
            SendMessageW(
                window.0,
                TTM_SETMAXTIPWIDTH,
                None,
                Some(LPARAM((client.right - client.left) as isize)),
            );
            let toolbar_tips = HWND(
                SendMessageW(self.toolbar, TB_GETTOOLTIPS, None, None).0 as *mut std::ffi::c_void,
            );
            if !toolbar_tips.is_invalid() {
                let current_style = GetWindowLongW(toolbar_tips, GWL_STYLE) as u32;
                SetWindowLongW(
                    toolbar_tips,
                    GWL_STYLE,
                    (current_style | TTS_ALWAYSTIP | TTS_NOPREFIX) as i32,
                );
                SendMessageW(
                    toolbar_tips,
                    TTM_SETMAXTIPWIDTH,
                    None,
                    Some(LPARAM((client.right - client.left).max(320) as isize)),
                );
            }
            for (id, control) in [
                (HISTORY_SOURCE_CONTROL, self.source_combo),
                (shell::SEARCH, self.chrome.search),
                (shell::CLEAR_SEARCH, self.chrome.clear_search),
                (shell::FIND_INPUT, self.chrome.find_input),
                (shell::FIND_CASE, self.chrome.find_case),
                (shell::FIND_PREVIOUS, self.chrome.find_prev),
                (shell::FIND_NEXT, self.chrome.find_next),
                (shell::FIND_CLOSE, self.chrome.find_close),
                (shell::PANE_BUTTON_TOOLTIP, self.pane),
                (APPLY_ACTION_COMMAND, self.action_apply),
                (CANCEL_ACTION_COMMAND, self.action_cancel),
                (ACTION_INPUT_CONTROL, self.action_input),
                (ACTION_LINE_CONTROL, self.action_line),
                (ACTION_STATUS_CONTROL, self.action_label),
                (MERGE_REFERENCE_CONTROL, self.merge_reference),
                (MERGE_CHUNK_CONTROL, self.merge_chunk),
                (STAGE_OURS_COMMAND, self.merge_stage_buttons[0]),
                (STAGE_THEIRS_COMMAND, self.merge_stage_buttons[1]),
                (STAGE_BASE_COMMAND, self.merge_stage_buttons[2]),
                (STAGE_BOTH_OURS_FIRST_COMMAND, self.merge_stage_buttons[3]),
                (STAGE_BOTH_THEIRS_FIRST_COMMAND, self.merge_stage_buttons[4]),
                (EDIT_RESULT_COMMAND, self.merge_stage_buttons[5]),
                (UNDO_STAGED_COMMAND, self.merge_stage_buttons[6]),
                (DISCARD_STAGED_COMMAND, self.merge_stage_buttons[7]),
                (MERGE_PREVIEW_CONTROL, self.merge_preview),
                (MERGE_PANE_OURS_CONTROL, self.merge_panes[0]),
                (MERGE_PANE_BASE_CONTROL, self.merge_panes[1]),
                (MERGE_PANE_THEIRS_CONTROL, self.merge_panes[2]),
                (REVIEW_TEXT_CONTROL, self.review.blame_text),
                (CLOSE_REVIEW_COMMAND, self.review.blame_close),
            ] {
                if control.is_invalid() {
                    continue;
                }
                let add = |control: HWND| {
                    let tool = TTTOOLINFOW {
                        // The standard tooltip class accepts the TOOLINFO v2
                        // prefix, not the reserved v3 extension in the bindings.
                        cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
                        uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                        hwnd: self.frame,
                        uId: control.0 as usize,
                        lpszText: PWSTR(-1isize as *mut u16),
                        lParam: LPARAM(id as isize),
                        ..Default::default()
                    };
                    if SendMessageW(
                        window.0,
                        TTM_ADDTOOLW,
                        None,
                        Some(LPARAM(&tool as *const _ as isize)),
                    )
                    .0 == 0
                    {
                        return Err(invalid_text(format!(
                            "native tooltip registration failed for control {id}"
                        )));
                    }
                    Ok(())
                };
                add(control)?;
                if matches!(id, MERGE_REFERENCE_CONTROL | MERGE_CHUNK_CONTROL) {
                    let mut combo = COMBOBOXINFO {
                        cbSize: std::mem::size_of::<COMBOBOXINFO>() as u32,
                        ..Default::default()
                    };
                    GetComboBoxInfo(control, &mut combo)?;
                    if !combo.hwndItem.is_invalid() && combo.hwndItem != control {
                        add(combo.hwndItem)?;
                    }
                }
            }
            self.control_tooltips.replace(Some(ControlTooltips {
                window,
                text: RefCell::new(Vec::new()),
            }));
        }
        Ok(())
    }

    fn toolbar_tooltip(&self, command: usize) -> windows::core::Result<String> {
        use windows::Win32::UI::Controls::TB_GETBUTTONTEXTW;
        let text = match command {
            shell::REFRESH => {
                "Reload all files and update the file list for the current review (F5)."
            }
            shell::CHANGES => "Show changes with surrounding context.",
            shell::ALL => "Show all lines in the selected file.",
            shell::UNIFIED => "Show old and new lines in one column.",
            shell::SPLIT => "Show old and new source side by side.",
            shell::IGNORE_WHITESPACE => {
                "Compare lines without whitespace differences. Keep original source text."
            }
            shell::SHOW_WHITESPACE => {
                "Show spaces, tabs, and line endings without changing source text."
            }
            shell::REVIEWED if self.selected_is_reviewed() => {
                "Unmark the selected file as reviewed for its displayed content and diff options."
            }
            shell::REVIEWED => {
                "Mark the selected file as reviewed for its displayed content and diff options."
            }
            COPY_ALL_NOTES_COMMAND => {
                "Copy all unresolved inline comments across the review as agent instructions."
            }
            PREVIOUS_CHANGE_COMMAND | NEXT_CHANGE_COMMAND => {
                // SAFETY: The owned toolbar supplies its copied navigation caption.
                let caption = unsafe {
                    let length =
                        SendMessageW(self.toolbar, TB_GETBUTTONTEXTW, Some(WPARAM(command)), None)
                            .0;
                    if length < 0 {
                        return Err(invalid_text("native navigation tooltip text unavailable"));
                    }
                    let mut text = vec![0; length as usize + 1];
                    SendMessageW(
                        self.toolbar,
                        TB_GETBUTTONTEXTW,
                        Some(WPARAM(command)),
                        Some(LPARAM(text.as_mut_ptr() as isize)),
                    );
                    String::from_utf16_lossy(&text[..length as usize])
                };
                if let Some(destination) = caption.strip_prefix("Previous file: ") {
                    return Ok(format!("Open the previous file: {destination}"));
                }
                if let Some(destination) = caption.strip_prefix("Next file: ") {
                    return Ok(format!("Open the next file: {destination}"));
                }
                if command == PREVIOUS_CHANGE_COMMAND {
                    "Go to the previous change (Shift+F7)."
                } else {
                    "Go to the next change (F7)."
                }
            }
            shell::CHANGE_POSITION => "Current change and total number of changes.",
            PREVIOUS_FILE_COMMAND => "Open the previous file (Alt+Up).",
            NEXT_FILE_COMMAND => "Open the next file (Alt+Down).",
            shell::PREVIOUS_SOURCE => "Compare the previous history source (Alt+Left).",
            shell::NEXT_SOURCE => "Compare the next history source (Alt+Right).",
            shell::MORE_NAVIGATION => "Open additional file and history navigation commands.",
            shell::LIVE if self.live.is_some() => "This review updates when its source changes.",
            shell::LIVE => "Captured snapshot. Source changes are not monitored.",
            shell::THEME if self.theme.get() == shell::Theme::Dark => {
                "Switch to light theme (Ctrl+Shift+L)."
            }
            shell::THEME => "Switch to dark theme (Ctrl+Shift+L).",
            _ => {
                return Err(invalid_text(format!(
                    "unknown native toolbar tooltip {command}"
                )))
            }
        };
        Ok(text.to_owned())
    }

    fn control_tooltip(&self, command: usize) -> windows::core::Result<String> {
        let text = match command {
            HISTORY_SOURCE_CONTROL => "Choose the changelist, commit, or merge source to compare.",
            shell::SEARCH => "Filter the file list by path (Ctrl+P).",
            shell::CLEAR_SEARCH => "Clear the file filter.",
            shell::FIND_INPUT => "Find text in the selected file (Ctrl+F).",
            shell::FIND_CASE => "Match exact letter case (Alt+C).",
            shell::FIND_PREVIOUS => "Go to the previous match (Shift+F3).",
            shell::FIND_NEXT => "Go to the next match (F3).",
            shell::FIND_CLOSE => "Close the find bar (Esc).",
            shell::PANE_BUTTON_TOOLTIP => {
                return Ok(self.pane_tooltip_text.borrow().clone().unwrap_or_default());
            }
            APPLY_ACTION_COMMAND => match self.action_prompt.get() {
                NativeActionPrompt::Assign => "Move the selected file to the target changelist.",
                NativeActionPrompt::AssignLine => {
                    "Move the specified changed line to the target changelist."
                }
                NativeActionPrompt::Revert => "Discard the working changes in the selected file.",
                NativeActionPrompt::RevertChangelist => {
                    "Discard the working changes in this changelist."
                }
                NativeActionPrompt::SubmitChangelist => {
                    "Create a local commit from this changelist."
                }
                NativeActionPrompt::ResolveFile => {
                    "Replace the working file with the selected conflict source."
                }
                NativeActionPrompt::ResolveChunk => {
                    "Resolve the selected conflict chunk with the chosen source."
                }
            },
            CANCEL_ACTION_COMMAND => {
                "Close the action without applying it. A queued action cannot be undone."
            }
            ACTION_INPUT_CONTROL
                if matches!(
                    self.action_prompt.get(),
                    NativeActionPrompt::RevertChangelist | NativeActionPrompt::SubmitChangelist
                ) =>
            {
                "Files included in the changelist action."
            }
            ACTION_INPUT_CONTROL => "Enter the target changelist.",
            ACTION_LINE_CONTROL => "Enter the working-copy line to assign.",
            ACTION_STATUS_CONTROL => return self.action_edit_text(self.action_label),
            MERGE_REFERENCE_CONTROL => "Choose the source whose content will resolve the conflict.",
            MERGE_CHUNK_CONTROL => "Choose the conflict chunk to resolve.",
            STAGE_OURS_COMMAND => "Stage current (ours) locally without writing to disk.",
            STAGE_THEIRS_COMMAND => "Stage incoming (theirs) locally without writing to disk.",
            STAGE_BASE_COMMAND => "Stage base locally without writing to disk.",
            STAGE_BOTH_OURS_FIRST_COMMAND => {
                "Stage both sides (ours then theirs) locally without writing to disk."
            }
            STAGE_BOTH_THEIRS_FIRST_COMMAND => {
                "Stage both sides (theirs then ours) locally without writing to disk."
            }
            EDIT_RESULT_COMMAND => {
                "Toggle manual UTF-8 editing of the staged conflict result before Apply."
            }
            UNDO_STAGED_COMMAND => "Undo the previous local staged conflict pick before Apply.",
            DISCARD_STAGED_COMMAND => "Discard all unsaved local staged conflict picks.",
            MERGE_PREVIEW_CONTROL => "Preview the content from the chosen conflict source.",
            MERGE_PANE_OURS_CONTROL => "Read-only preview of the current (ours) conflict source.",
            MERGE_PANE_BASE_CONTROL => "Read-only preview of the common base conflict source.",
            MERGE_PANE_THEIRS_CONTROL => {
                "Read-only preview of the incoming (theirs) conflict source."
            }
            POST_NOTE_COMMAND => "Post a review note for the selected file and line.",
            REPLY_NOTE_COMMAND => "Add a reply to the selected review thread.",
            RESOLVE_THREAD_COMMAND => "Resolve the selected review thread as human.",
            ABANDON_THREAD_COMMAND => "Abandon the selected review thread as human.",
            RELEASE_THREAD_COMMAND => "Revoke an active agent claim on the selected thread.",
            COPY_ALL_NOTES_COMMAND => {
                "Copy all unresolved review notes as agent instructions without mutating notes."
            }
            CLOSE_REVIEW_COMMAND => "Close the review panel without changing its notes.",
            REVIEW_THREAD_CONTROL => "Choose the review thread to read or reply to.",
            REVIEW_SIDE_CONTROL => {
                "Choose whether a line range targets new or old (deleted) lines."
            }
            REVIEW_RANGE_CONTROL => "Optional line or start-end range (for example 12 or 12-18).",
            REVIEW_INPUT_CONTROL => "Enter the review note or reply text.",
            REVIEW_TEXT_CONTROL => "Read the messages in the selected review thread.",
            _ => {
                return Err(invalid_text(format!(
                    "unknown native control tooltip {command}"
                )))
            }
        };
        Ok(text.to_owned())
    }

    fn describe_tooltip(&self, lparam: LPARAM) -> windows::core::Result<()> {
        use windows::core::PWSTR;
        use windows::Win32::UI::Controls::*;
        // SAFETY: WM_NOTIFY lends the matching native notification until this
        // handler returns. Callback text stays owned until the next request.
        unsafe {
            let header = &*(lparam.0 as *const NMHDR);
            if header.hwndFrom == self.toolbar {
                let info = &mut *(lparam.0 as *mut NMTBGETINFOTIPW);
                if info.cchTextMax <= 0 || info.pszText.is_null() {
                    return Err(invalid_text("native toolbar tooltip buffer unavailable"));
                }
                let mut text: Vec<_> = self
                    .toolbar_tooltip(info.iItem as usize)?
                    .encode_utf16()
                    .take(info.cchTextMax as usize - 1)
                    .collect();
                if text.last().is_some_and(|c| (0xd800..=0xdbff).contains(c)) {
                    text.pop();
                }
                text.push(0);
                std::ptr::copy_nonoverlapping(text.as_ptr(), info.pszText.0, text.len());
            } else {
                let info = &mut *(lparam.0 as *mut NMTTDISPINFOW);
                let text = self.control_tooltip(info.lParam.0 as usize)?;
                let tooltips = self.control_tooltips.borrow();
                let tooltips = tooltips
                    .as_ref()
                    .ok_or_else(|| invalid_text("native control tooltips unavailable"))?;
                tooltips
                    .text
                    .replace(text.encode_utf16().chain([0]).collect());
                info.lpszText = PWSTR(tooltips.text.borrow_mut().as_mut_ptr());
            }
        }
        Ok(())
    }

    fn publish_visible(
        &self,
        text: String,
        range: Option<(usize, usize)>,
        rows: Vec<RowBounds>,
        pixels_per_dip: f32,
        page_height: i32,
        _lines: Vec<usize>,
    ) -> windows::core::Result<()> {
        self.record_render_work(|work| work.documents += 1);
        let mut snapshot = self.visible.lock().map_err(|error| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                format!("native visible text snapshot lock failed: {error}"),
            )
        })?;
        *snapshot = VisibleSnapshot {
            text,
            range,
            rows,
            pixels_per_dip,
            page_height,
            live: true,
            scroll_y: self.scroll_y.get(),
            content_height: self.content_height.get(),
            line_height: self.line_height.get(),
            presentation: self.presentation.get(),
            selection: if snapshot.presentation == self.presentation.get() {
                snapshot.selection
            } else {
                None
            },
            bodies: self
                .layouts
                .borrow()
                .iter()
                .filter(|run| run.selectable)
                .map(LayoutRun::body_bounds)
                .collect(),
            #[cfg(test)]
            lines: _lines,
            split: self.split.get(),
            generation: self.live_generation.get(),
        };
        Ok(())
    }

    fn retire_visible(&self) -> windows::core::Result<()> {
        self.visible
            .lock()
            .map_err(|error| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    format!("native visible text snapshot retirement failed: {error}"),
                )
            })?
            .live = false;
        Ok(())
    }

    fn compare_whitespace(&self, files: &mut [TextFile]) {
        let mut originals = self.original_rows.borrow_mut();
        originals.clear();
        if self.ignore_whitespace.get() {
            for file in files {
                let rows = diff_layout::whitespace_comparison(file);
                originals.push(std::mem::replace(&mut file.rows, rows));
            }
        }
    }

    fn toggle_ignore_whitespace(&self) -> windows::core::Result<()> {
        {
            let mut files = self.files.borrow_mut();
            if self
                .ignore_whitespace
                .replace(!self.ignore_whitespace.get())
            {
                let originals = self.original_rows.take();
                if originals.len() != files.len() {
                    return Err(invalid_text(
                        "native whitespace comparison lost its source rows",
                    ));
                }
                for (file, rows) in files.iter_mut().zip(originals) {
                    file.rows = rows;
                }
            } else {
                self.compare_whitespace(&mut files);
            }
        }
        self.pending_change_edge.replace(None);
        self.folds.replace(FoldState::default());
        self.rebuild_file_tree()?;
        self.replace_presentation()
    }

    fn replace_presentation(&self) -> windows::core::Result<()> {
        self.publish_shell_status()?;
        let generation = self
            .presentation
            .get()
            .checked_add(1)
            .ok_or_else(|| invalid_text("native presentation identity exhausted"))?;
        self.presentation.set(generation);
        {
            self.measured_paint.replace(None);
        }

        self.selected_change.set(None);
        {
            self.anchor.set(None);
        }
        self.layouts.replace(Rc::default());
        {
            let mut visible = self
                .visible
                .lock()
                .map_err(|e| invalid_text(e.to_string()))?;
            visible.presentation = generation;
            visible.selection = None;
            visible.bodies.clear();
        }
        // SAFETY: Release only this pane's capture; no Rust borrow survives dispatch.
        unsafe {
            if self.anchor.get().is_none()
                && windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() == self.pane
            {
                ReleaseCapture()?;
            }
            InvalidateRect(Some(self.pane), None, false).ok()?;
        }
        self.sync_find_matches_for_presentation()?;
        self.publish_command_state()?;
        if self.live.is_none() {
            return Ok(());
        }
        let (document_chars, range) = {
            let visible = self
                .visible
                .lock()
                .map_err(|error| invalid_text(error.to_string()))?;
            (visible.text.len(), visible.range)
        };
        let pending = self.pending_navigation.borrow();
        emit_live_observe(
            &self.diagnostic,
            LiveObserve {
                stage: "replace-presentation",
                hwnd: self.pane,
                command_id: pending.as_ref().map(|pending| pending.command_id.as_str()),
                generation: self.live_generation.get(),
                presentation: self.presentation.get(),
                document_chars,
                split: self.split.get(),
                scroll_y: self.scroll_y.get(),
                range,
                dest_start: None,
                detail: None,
            },
        )?;
        Ok(())
    }

    fn live_confirmed_source_body(&self) -> bool {
        match (
            self.live_confirmed.borrow().as_ref(),
            self.live_active.borrow().as_ref(),
            self.live_identities.borrow().get(self.selected.get()),
        ) {
            (Some(confirmed), Some(active), Some(selected)) => {
                confirmed == active && confirmed == selected
            }
            _ => false,
        }
    }

    fn confirm_presented_source_body(&self) {
        let Some(active) = self.live_active.borrow().clone() else {
            return;
        };
        let selected = self
            .live_identities
            .borrow()
            .get(self.selected.get())
            .cloned();
        if selected.as_ref() == Some(&active) {
            self.live_confirmed.replace(Some(active));
        }
    }

    fn live_same_presented_file(&self, previous: usize, index: usize) -> bool {
        if self.live.is_none() {
            return previous == index && self.files.borrow().get(index).is_some();
        }
        let identities = self.live_identities.borrow();
        match (self.live_active.borrow().as_ref(), identities.get(index)) {
            (Some(active), Some(incoming)) => active == incoming,
            _ => false,
        }
    }

    fn request_live_select(&self, index: usize) -> windows::core::Result<()> {
        if self.applying_adopt.get() {
            return Ok(());
        }
        let retain_edge = self
            .pending_change_edge
            .borrow()
            .as_ref()
            .is_some_and(|edge| {
                edge.owner == self.document_owner()
                    && Some(&edge.identity) == self.document_identity(index).as_ref()
            });
        if !retain_edge {
            self.pending_change_edge.replace(None);
        }
        self.pending_first_change.set(true);
        self.action_status_message.replace(None);
        let Some(live) = self.live.as_ref() else {
            self.replace_presentation()?;
            return self.resize(self.frame);
        };
        let generation = self
            .live_generation
            .get()
            .checked_add(1)
            .ok_or_else(|| invalid_text("live viewer requires a generation-bound snapshot"))?;
        if generation == 0 {
            return Err(invalid_text(
                "live viewer requires a generation-bound snapshot",
            ));
        }
        self.live_generation.set(generation);
        {
            let mut files = self.files.borrow_mut();
            if let Some(file) = files.get_mut(index) {
                file.notice = Some(format!("Loading — {}", file.path));
            }
        }
        self.live_confirmed.replace(None);
        let identity = self.live_identities.borrow().get(index).cloned();
        let send = match self.live.as_ref() {
            Some(LiveBridge::Sources(_)) => live.send_source(SourceLiveCommand::Select {
                index,
                generation,
                source_identity: self.live_source_identity.borrow().clone(),
                file_identity: identity,
                binding_revision: self.live_binding_revision.get(),
                inventory_revision: self.live_inventory_revision.get(),
            }),
            _ => live.send_live(LiveCommand::Select { index, generation }),
        };
        send.map_err(invalid_text)?;
        {
            self.replace_presentation()?;
        }
        self.resize(self.frame)
    }

    fn sync_frame_caption(&self) -> windows::core::Result<()> {
        self.publish_shell_status()?;
        let title = if self.live_loading.get() {
            self.files
                .borrow()
                .get(self.selected.get())
                .and_then(|file| file.notice.clone())
                .unwrap_or_else(|| self.frame_title.clone())
        } else {
            self.frame_title.clone()
        };
        let mut wide: Vec<u16> = title.encode_utf16().collect();
        wide.push(0);
        unsafe { SetWindowTextW(self.frame, PCWSTR(wide.as_ptr())) }
    }

    fn rebuild_file_tree(&self) -> windows::core::Result<()> {
        use windows::Win32::UI::Controls::{
            TVE_EXPAND, TVGN_CARET, TVI_LAST, TVI_ROOT, TVM_EXPAND, TVM_SELECTITEM,
        };
        let query = self.action_edit_text(self.chrome.search)?;
        let reviewed_flags = {
            let files = self.files.borrow();
            let identities = self.live_identities.borrow();
            let source = self.live_source_identity.borrow();
            let options = self.reviewed_diff_options();
            self.reviewed
                .borrow()
                .file_flags(&source, &files, &identities, options)
        };
        let mut rows = shell::tree_rows(
            &self.files.borrow(),
            &self.live_identities.borrow(),
            &reviewed_flags,
            &query,
        );
        if let Some(repository) = self.repository.as_ref().filter(|_| !rows.is_empty()) {
            for row in &mut rows {
                row.parent = Some(row.parent.map_or(0, |parent| parent + 1));
            }
            rows.insert(
                0,
                shell::TreeRow {
                    label: repository
                        .file_name()
                        .unwrap_or(repository.as_os_str())
                        .to_string_lossy()
                        .into_owned(),
                    parent: None,
                    file: None,
                    reviewed: false,
                },
            );
        }
        // Native child order is depth-first, not inventory insertion order.
        // Cache change edges here so command-state updates do not rescan source rows.
        let mut children = vec![Vec::new(); rows.len() + 1];
        for (index, row) in rows.iter().enumerate() {
            children[row.parent.unwrap_or(rows.len())].push(index);
        }
        let mut pending: Vec<_> = children[rows.len()].iter().rev().copied().collect();
        let mut navigation = Vec::new();
        {
            let files = self.files.borrow();
            while let Some(index) = pending.pop() {
                if let Some(file) = rows[index].file {
                    let mut changes = files[file]
                        .change_rows()
                        .filter(|_| files[file].notice.is_none());
                    let first = changes.next();
                    let last = changes.last().or(first);
                    navigation.push(FileNavigation { file, first, last });
                }
                pending.extend(children[index].iter().rev().copied());
            }
        }
        self.file_navigation.replace(navigation);
        let was_applying = self.applying_adopt.replace(true);
        let same_structure = {
            let existing = self.tree_rows.borrow();
            existing.len() == rows.len()
                && existing
                    .iter()
                    .zip(rows.iter())
                    .all(|(a, b)| a.label == b.label && a.parent == b.parent && a.file == b.file)
        };
        let result = (|| {
            if same_structure {
                *self.tree_rows.borrow_mut() = rows.clone();
                self.tree_items
                    .borrow_mut()
                    .resize(self.files.borrow().len(), HTREEITEM::default());
                {
                    let files = self.files.borrow();
                    let items = self.tree_items.borrow();
                    for row in &rows {
                        let Some(index) = row.file else {
                            continue;
                        };
                        let Some(handle) = items.get(index).copied().filter(|item| item.0 != 0)
                        else {
                            continue;
                        };
                        let Some(file) = files.get(index) else {
                            continue;
                        };
                        let mut text: Vec<u16> =
                            format!("{} {}", file_status_badge(file).0, row.label)
                                .encode_utf16()
                                .chain([0])
                                .collect();
                        let item = TVITEMW {
                            mask: TVIF_TEXT,
                            hItem: handle,
                            pszText: windows::core::PWSTR(text.as_mut_ptr()),
                            ..Default::default()
                        };
                        // SAFETY: This STA owns the tree and handle, and TVM_SETITEMW copies text synchronously.
                        unsafe {
                            SendMessageW(
                                self.tree,
                                windows::Win32::UI::Controls::TVM_SETITEMW,
                                Some(WPARAM(0)),
                                Some(LPARAM(&item as *const _ as isize)),
                            );
                        }
                    }
                }
                // SAFETY: Repaint custom-drawn status badges after in-place file replacement.
                unsafe {
                    let _ = InvalidateRect(Some(self.tree), None, false);
                }
                self.publish_shell_status()?;
                if let Some(item) = self
                    .tree_items
                    .borrow()
                    .get(self.selected.get())
                    .copied()
                    .filter(|item| item.0 != 0)
                {
                    // SAFETY: This STA owns the cached item. Avoid selecting the same caret and scrolling it.
                    unsafe {
                        let caret = SendMessageW(
                            self.tree,
                            windows::Win32::UI::Controls::TVM_GETNEXTITEM,
                            Some(WPARAM(TVGN_CARET as usize)),
                            None,
                        );
                        if caret.0 != item.0 {
                            SendMessageW(
                                self.tree,
                                TVM_SELECTITEM,
                                Some(WPARAM(TVGN_CARET as usize)),
                                Some(LPARAM(item.0)),
                            );
                        }
                    }
                }
                return self.publish_shell_status();
            }
            // SAFETY: This STA owns the tree. TVI_ROOT requests deletion without borrowing an item pointer.
            unsafe {
                SendMessageW(self.tree, TVM_DELETEITEM, None, Some(LPARAM(TVI_ROOT.0)));
            }
            let mut items = vec![HTREEITEM::default(); self.files.borrow().len()];
            let mut handles = Vec::new();
            for row in &rows {
                let mut text: Vec<u16> = row.label.encode_utf16().chain([0]).collect();
                if let Some(index) = row.file {
                    let files = self.files.borrow();
                    if let Some(file) = files.get(index) {
                        let status = file_status_badge(file).0;
                        text = format!("{status} {}", row.label)
                            .encode_utf16()
                            .chain([0])
                            .collect();
                    }
                }
                let root = self.repository.is_some() && row.parent.is_none();
                let group = if self.repository.is_some() {
                    row.parent == Some(0)
                } else {
                    row.parent.is_none()
                };
                let image = if row.file.is_some() {
                    0
                } else if group
                    && self
                        .live_identities
                        .borrow()
                        .iter()
                        .any(|(_, cl)| cl == &row.label)
                {
                    2
                } else {
                    1
                };
                let insertion = TVINSERTSTRUCTW {
                    hParent: row.parent.map_or(TVI_ROOT, |index| handles[index]),
                    hInsertAfter: TVI_LAST,
                    Anonymous: TVINSERTSTRUCTW_0 {
                        item: TVITEMW {
                            mask: TVIF_TEXT
                                | TVIF_PARAM
                                | windows::Win32::UI::Controls::TVIF_IMAGE
                                | windows::Win32::UI::Controls::TVIF_SELECTEDIMAGE
                                | windows::Win32::UI::Controls::TVIF_STATE,
                            pszText: windows::core::PWSTR(text.as_mut_ptr()),
                            lParam: LPARAM(row.file.map_or(-1, |index| index as isize)),
                            iImage: image,
                            iSelectedImage: image,
                            state: if root {
                                windows::Win32::UI::Controls::TVIS_BOLD
                            } else {
                                Default::default()
                            },
                            stateMask: windows::Win32::UI::Controls::TVIS_BOLD,
                            ..Default::default()
                        },
                    },
                };
                // SAFETY: The synchronous insertion copies this live stack structure and UTF-16 text.
                let item = unsafe {
                    SendMessageW(
                        self.tree,
                        TVM_INSERTITEMW,
                        Some(WPARAM(0)),
                        Some(LPARAM(&insertion as *const _ as isize)),
                    )
                }
                .0;
                if item == 0 {
                    return Err(windows::core::Error::from_thread());
                }
                let handle = HTREEITEM(item);
                handles.push(handle);
                if let Some(index) = row.file {
                    items[index] = handle;
                }
                if let Some(parent) = row.parent {
                    // SAFETY: The parent handle was inserted earlier in this owned tree rebuild.
                    unsafe {
                        SendMessageW(
                            self.tree,
                            TVM_EXPAND,
                            Some(WPARAM(TVE_EXPAND.0 as usize)),
                            Some(LPARAM(handles[parent].0)),
                        );
                    }
                }
            }
            if let Some(item) = items.get(self.selected.get()).filter(|item| item.0 != 0) {
                // SAFETY: The selected leaf belongs to this rebuild. Adopt suppression prevents re-selection work.
                unsafe {
                    SendMessageW(
                        self.tree,
                        TVM_SELECTITEM,
                        Some(WPARAM(TVGN_CARET as usize)),
                        Some(LPARAM(item.0)),
                    );
                }
            }
            *self.tree_items.borrow_mut() = items;
            *self.tree_rows.borrow_mut() = rows;
            if query.is_empty() || self.autofit_sidebar_dips.get().is_none() {
                self.update_sidebar_autofit(&handles)?;
            }
            self.publish_shell_status()
        })();
        self.applying_adopt.set(was_applying);
        result
    }

    fn update_sidebar_autofit(&self, handles: &[HTREEITEM]) -> windows::core::Result<()> {
        use windows::Win32::Graphics::Gdi::{
            GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject, HFONT,
        };
        use windows::Win32::UI::Controls::{
            ImageList_GetIconSize, HIMAGELIST, TVM_GETIMAGELIST, TVM_GETINDENT, TVM_GETITEMRECT,
            TVSIL_NORMAL,
        };
        use windows::Win32::UI::WindowsAndMessaging::{GetScrollPos, SB_HORZ, SM_CXVSCROLL};

        if self.tree.is_invalid() {
            return Ok(());
        }
        let rows = self.tree_rows.borrow();
        let dpi = self.dpi_x.get().max(96);
        let scale = dpi as f32 / 96.0;
        let measured_dips = if rows.is_empty() {
            SIDEBAR_AUTOFIT_MIN_DIPS
        } else {
            // SAFETY: This STA owns self.tree and queries read-only layout metrics on it.
            unsafe {
                let indent = (SendMessageW(self.tree, TVM_GETINDENT, None, None).0 as i32)
                    .max((16.0 * scale).round() as i32);
                let images = HIMAGELIST(
                    SendMessageW(
                        self.tree,
                        TVM_GETIMAGELIST,
                        Some(WPARAM(TVSIL_NORMAL as usize)),
                        None,
                    )
                    .0,
                );
                let mut icon_width = (16.0 * scale).round() as i32;
                let mut icon_height = 0;
                if images.0 != 0 {
                    let _ = ImageList_GetIconSize(
                        images,
                        Some(&mut icon_width),
                        Some(&mut icon_height),
                    );
                }
                let hscroll = GetScrollPos(self.tree, SB_HORZ);
                let dc = GetDC(Some(self.tree));
                if dc.is_invalid() {
                    return Ok(());
                }
                let font = HFONT(SendMessageW(self.tree, WM_GETFONT, None, None).0 as *mut _);
                let previous = if font.0.is_null() {
                    Default::default()
                } else {
                    SelectObject(dc, font.into())
                };
                let mut depths = vec![0i32; rows.len()];
                let mut max_px = 0i32;
                let files = self.files.borrow();
                let open_counts = self.review.file_open_counts.borrow();
                let indicator_width = (18.0 * scale).round() as i32;
                let name_gap = (4.0 * scale).round() as i32;
                // Reserve space for the reviewed checkmark and right margin so toggling
                // reviewed state never clips file names.
                let file_right_pad = (26.0 * scale).round() as i32;
                let folder_right_pad = (18.0 * scale).round() as i32;
                let icon_gap = (6.0 * scale).round() as i32;
                for (index, row) in rows.iter().enumerate() {
                    let depth = row.parent.map_or(0, |p| depths[p] + 1);
                    depths[index] = depth;
                    let mut label_left = (depth + 1) * indent + icon_width + icon_gap;
                    if let Some(&handle) = handles.get(index) {
                        if handle.0 != 0 {
                            let mut rect = RECT::default();
                            std::ptr::write_unaligned(
                                (&mut rect as *mut RECT).cast::<isize>(),
                                handle.0,
                            );
                            if SendMessageW(
                                self.tree,
                                TVM_GETITEMRECT,
                                Some(WPARAM(1)),
                                Some(LPARAM(&mut rect as *mut _ as isize)),
                            )
                            .0 != 0
                            {
                                label_left = (rect.left + hscroll).max(0);
                            }
                        }
                    }
                    let mut extent = windows::Win32::Foundation::SIZE::default();
                    let row_px = if let Some(file_index) = row.file {
                        let name = files
                            .get(file_index)
                            .map(|file| file.path.rsplit(['/', '\\']).next().unwrap_or(&file.path))
                            .unwrap_or(row.label.as_str());
                        let wide: Vec<u16> = name.encode_utf16().collect();
                        let _ = GetTextExtentPoint32W(dc, &wide, &mut extent);
                        let comments = files
                            .get(file_index)
                            .and_then(|file| open_counts.get(&file.path).copied())
                            .unwrap_or(0);
                        let comment_pad = if comments > 0 {
                            (24.0 * scale).round() as i32
                        } else {
                            0
                        };
                        label_left
                            + indicator_width
                            + name_gap
                            + extent.cx
                            + file_right_pad
                            + comment_pad
                    } else {
                        let wide: Vec<u16> = row.label.encode_utf16().collect();
                        let _ = GetTextExtentPoint32W(dc, &wide, &mut extent);
                        let bold_pad = if row.parent.is_none() && self.repository.is_some() {
                            (8.0 * scale).round() as i32
                        } else {
                            0
                        };
                        label_left + extent.cx + folder_right_pad + bold_pad
                    };
                    max_px = max_px.max(row_px);
                }
                if !font.0.is_null() {
                    SelectObject(dc, previous);
                }
                ReleaseDC(Some(self.tree), dc);
                let vscroll = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXVSCROLL, dpi);
                let total_dips = (max_px + vscroll) as f32 / scale;
                total_dips.max(SIDEBAR_AUTOFIT_MIN_DIPS)
            }
        };
        drop(rows);
        let changed = self
            .autofit_sidebar_dips
            .get()
            .is_none_or(|prev| (prev - measured_dips).abs() >= 1.0);
        self.autofit_sidebar_dips.set(Some(measured_dips));
        if changed && self.sidebar_dips.get().is_none() && !self.frame.is_invalid() {
            // SAFETY: Read-only client rect query on owned frame.
            let has_size = unsafe {
                let mut client = RECT::default();
                GetClientRect(self.frame, &mut client).is_ok()
                    && client.right > 0
                    && client.bottom > 0
            };
            if has_size {
                self.resize(self.frame)?;
            }
        }
        Ok(())
    }

    fn file_header<R>(&self, present: impl FnOnce(&FileHeaderPresentation<'_>) -> R) -> R {
        let identities = self.live_identities.borrow();
        present(&FileHeaderPresentation {
            files: &self.files.borrow(),
            identities: &identities,
            selected: &self.selected,
        })
    }

    #[cfg(test)]
    fn painted_file_title(&self) -> String {
        self.file_header(|header| header.title())
    }

    fn apply_live_adopt(&self) -> windows::core::Result<()> {
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        let adopts = live.drain_adopts().map_err(invalid_text)?;
        for (adopt, source) in adopts {
            if let Some(error) = adopt
                .error
                .as_deref()
                .filter(|error| error.starts_with("fatal: "))
            {
                self.live_loading.set(false);
                let _ = self.stop_refresh_spinner();
                *self.error.borrow_mut() = Some(error.to_owned());
                unsafe {
                    PostMessageW(Some(self.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
                }
                return Ok(());
            }
            let notice = adopt
                .files
                .get(adopt.selected)
                .and_then(|file| file.notice.as_deref());
            let source_detail = source.as_ref().map_or_else(
                || " source=legacy binding=none inventory=none".to_owned(),
                |source| {
                    format!(
                        " source={:?} binding={} inventory={}",
                        source.source_identity, source.binding_revision, source.inventory_revision,
                    )
                },
            );
            let detail = format!(
                " active={}{} files={} loading={} notice={} selected={}",
                live_identity_label(adopt.active_file_identity.as_ref()),
                source_detail,
                live_identity_list(&adopt.file_identities),
                adopt.loading,
                live_notice_kind(notice),
                adopt.selected,
            );
            emit_live_observe(
                &self.diagnostic,
                LiveObserve {
                    stage: "adopt",
                    hwnd: self.pane,
                    command_id: adopt.navigation_command_id.as_deref(),
                    generation: adopt.generation,
                    presentation: self.presentation.get(),
                    document_chars: 0,
                    split: self.split.get(),
                    scroll_y: self.scroll_y.get(),
                    range: None,
                    dest_start: None,
                    detail: Some(&detail),
                },
            )?;
            if adopt.generation == 0 {
                continue;
            }
            let current = self.live_generation.get();
            if adopt.generation < current {
                if let Some(command_id) = adopt.navigation_command_id.as_deref() {
                    if let Some(source) = source.as_ref() {
                        self.acknowledge_navigation_owner(
                            &PendingNavigationApply {
                                generation: adopt.generation,
                                command_id: command_id.to_owned(),
                                line: adopt.destination_line,
                                row: source.navigation_row,
                                source_identity: Some(source.source_identity.clone()),
                                file_identity: adopt.active_file_identity.clone(),
                                binding_revision: Some(source.binding_revision),
                                inventory_revision: Some(source.inventory_revision),
                            },
                            false,
                            Some("soda: live native vdiff rejected stale navigation.".to_owned()),
                        )?;
                    } else {
                        self.acknowledge_navigation(
                            command_id,
                            false,
                            Some("soda: live native vdiff rejected stale navigation.".to_owned()),
                        )?;
                    }
                }
                continue;
            }
            self.live_generation.set(adopt.generation);
            let Some(adopt) = adopt.accept(self.live_generation.get()) else {
                continue;
            };
            if adopt.file_identities.len() != adopt.files.len() {
                return Err(invalid_text(format!(
                    "soda: live native vdiff adopt file identities ({}) do not match files ({}).",
                    adopt.file_identities.len(),
                    adopt.files.len(),
                )));
            }

            let incoming = adopt.active_file_identity.clone();
            let same_file = match (self.live_active.borrow().as_ref(), incoming.as_ref()) {
                (Some(active), Some(incoming)) => active == incoming,
                _ => false,
            };
            if adopt.navigation_command_id.is_some() {
                self.pending_first_change.set(false);
                self.pending_change_edge.replace(None);
            } else if !same_file {
                self.pending_first_change.set(true);
            }
            let confirmed_matches = match (self.live_confirmed.borrow().as_ref(), incoming.as_ref())
            {
                (Some(confirmed), Some(incoming)) => confirmed == incoming,
                _ => false,
            };
            let retain_confirmed = adopt.loading && same_file && confirmed_matches;
            if !retain_confirmed {
                let incoming_notice = adopt
                    .files
                    .get(adopt.selected)
                    .and_then(|file| file.notice.as_ref());
                if adopt.error.is_some() || adopt.loading || incoming_notice.is_some() {
                    self.live_confirmed.replace(None);
                }
            }
            self.live_identities.replace(adopt.file_identities.clone());
            self.live_active.replace(incoming);
            if let Some(source) = source.as_ref() {
                self.live_actions_enabled.set(source.actions_enabled);
                self.live_merge_files
                    .replace(Some(source.merge_files.clone()));
                self.live_merge_transaction
                    .replace(source.merge_transaction.clone());
                let new_file_counts: std::collections::HashMap<String, usize> = source
                    .inline_notes
                    .file_open_counts
                    .iter()
                    .cloned()
                    .collect();
                let notes_changed = *self.review.inline_threads.borrow()
                    != source.inline_notes.inline_threads
                    || self.review.open_note_count.get() != source.inline_notes.open_note_count
                    || *self.review.file_open_counts.borrow() != new_file_counts;
                self.review
                    .inline_threads
                    .replace(source.inline_notes.inline_threads.clone());
                self.review
                    .open_note_count
                    .set(source.inline_notes.open_note_count);
                self.review.file_open_counts.replace(new_file_counts);
                if notes_changed {
                    self.review
                        .inline_revision
                        .set(self.review.inline_revision.get().wrapping_add(1));
                    unsafe {
                        let _ = InvalidateRect(Some(self.tree), None, false);
                    }
                }
                self.live_source_identity
                    .replace(source.source_identity.clone());
                self.live_binding_revision.set(source.binding_revision);
                self.live_inventory_revision.set(source.inventory_revision);
                self.applying_adopt.set(true);
                let synced = self.sync_source_combo(source);
                self.applying_adopt.set(false);
                synced?;
            }
            let mut files = adopt.files;
            self.compare_whitespace(&mut files);
            *self.files.borrow_mut() = files;
            self.live_loading.set(adopt.loading);
            if !adopt.loading || adopt.error.is_some() {
                let _ = self.stop_refresh_spinner();
            }
            self.live_source_error.replace(adopt.error.clone());
            self.pending_focus.replace(None);
            self.selected.set(adopt.selected);

            if retain_confirmed {
                self.sync_frame_caption()?;
                unsafe {
                    InvalidateRect(Some(self.pane), None, false).ok()?;
                }
                self.publish_command_state()?;
                self.resize(self.frame)?;
                if let Some(command_id) = adopt.navigation_command_id.clone() {
                    *self.pending_navigation.borrow_mut() = Some(PendingNavigationApply {
                        generation: adopt.generation,
                        command_id,
                        line: adopt.destination_line,
                        row: source.as_ref().and_then(|source| source.navigation_row),
                        source_identity: source
                            .as_ref()
                            .map(|source| source.source_identity.clone()),
                        file_identity: source
                            .as_ref()
                            .and_then(|_| adopt.active_file_identity.clone()),
                        binding_revision: source.as_ref().map(|source| source.binding_revision),
                        inventory_revision: source.as_ref().map(|source| source.inventory_revision),
                    });
                }
                continue;
            }
            let previous_scroll = self.scroll_y.get();
            self.selected.set(adopt.selected);
            self.applying_adopt.set(true);
            let rebuilt = self.rebuild_file_tree();
            self.applying_adopt.set(false);
            rebuilt?;

            self.replace_presentation()?;
            if self.review.owner.borrow().as_ref() != self.action_owner().as_ref() {
                self.close_inline_composer()?;
                if self.review.blame_open.get() {
                    self.review.owner.replace(None);
                    self.review_text(
                        "Review source changed. Select Blame old or Blame new to reload.",
                    )?;
                }
            }
            self.action_context.replace(None);
            if self.action_draft.borrow().is_some() || self.action_open_owner.borrow().is_some() {
                self.inspect_actions()?;
            } else {
                self.publish_command_state()?;
            }
            if same_file {
                self.set_scroll(previous_scroll)?;
            }
            self.resize(self.frame)?;
            self.sync_frame_caption()?;
            if let Some(command_id) = adopt.navigation_command_id.clone() {
                *self.pending_navigation.borrow_mut() = Some(PendingNavigationApply {
                    generation: adopt.generation,
                    command_id,
                    line: adopt.destination_line,
                    row: source.as_ref().and_then(|source| source.navigation_row),
                    source_identity: source.as_ref().map(|source| source.source_identity.clone()),
                    file_identity: source
                        .as_ref()
                        .and_then(|_| adopt.active_file_identity.clone()),
                    binding_revision: source.as_ref().map(|source| source.binding_revision),
                    inventory_revision: source.as_ref().map(|source| source.inventory_revision),
                });
            }
        }

        self.apply_action_results()?;
        self.apply_review_results()
    }
}

fn format_source_entry_label(entry: &soda_ui_contract::NativeSourceEntry) -> String {
    let short = &entry.id[..entry.id.len().min(8)];
    let clean = |value: &str| value.replace(['\r', '\n'], " ").trim().to_owned();
    let label = clean(&entry.label);
    let date = entry
        .date
        .as_deref()
        .map(clean)
        .filter(|value| !value.is_empty());
    let author = entry
        .author
        .as_deref()
        .map(clean)
        .filter(|value| !value.is_empty());
    match (date, author) {
        (Some(date), Some(author)) => format!("{short} · {date} · {author} — {label}"),
        (Some(date), None) => format!("{short} · {date} — {label}"),
        (None, Some(author)) => format!("{short} · {author} — {label}"),
        (None, None) => format!("{short} {label}"),
    }
}

fn source_combo_entries(
    sources: &[soda_ui_contract::NativeSourceEntry],
    source_identity: &SourceIdentity,
) -> (Vec<SourceIdentity>, Vec<String>, usize) {
    let mut bindings = vec![SourceIdentity::WorkingSet];
    let mut labels = vec!["Working set".to_owned()];
    for entry in sources {
        bindings.push(SourceIdentity::History {
            oid: entry.id.clone(),
        });
        labels.push(format_source_entry_label(entry));
    }
    let selected = match source_identity {
        SourceIdentity::WorkingSet => 0,
        SourceIdentity::History { oid } => {
            if let Some(index) = bindings.iter().position(
                |binding| matches!(binding, SourceIdentity::History { oid: id } if id == oid),
            ) {
                index
            } else {
                bindings.push(SourceIdentity::History { oid: oid.clone() });
                labels.push(format!(
                    "Pinned {} (not in catalogue)",
                    &oid[..oid.len().min(12)]
                ));
                bindings.len() - 1
            }
        }
        SourceIdentity::Unspecified => {
            bindings.push(SourceIdentity::Unspecified);
            labels.push("Unspecified source".to_owned());
            bindings.len() - 1
        }
    };
    (bindings, labels, selected)
}

#[cfg(test)]
mod source_label_tests {
    use super::{format_source_entry_label, source_combo_entries, SourceIdentity};
    use soda_ui_contract::NativeSourceEntry;

    #[test]
    fn formats_author_and_date_when_present_and_preserves_legacy_fallback() {
        let full = NativeSourceEntry {
            id: "abcdef1234567890".to_owned(),
            label: "Fix conflict guard".to_owned(),
            author: Some("Marcus Markiewicz".to_owned()),
            date: Some("2026-11-24".to_owned()),
        };
        assert_eq!(
            format_source_entry_label(&full),
            "abcdef12 · 2026-11-24 · Marcus Markiewicz — Fix conflict guard"
        );

        let date_only = NativeSourceEntry {
            id: "abcdef1234567890".to_owned(),
            label: "Date only".to_owned(),
            author: Some("   ".to_owned()),
            date: Some("2026-11-24".to_owned()),
        };
        assert_eq!(
            format_source_entry_label(&date_only),
            "abcdef12 · 2026-11-24 — Date only"
        );

        let legacy = NativeSourceEntry::new("abcdef1234567890", "Legacy entry");
        assert_eq!(format_source_entry_label(&legacy), "abcdef12 Legacy entry");

        let (bindings, labels, selected) = source_combo_entries(
            std::slice::from_ref(&full),
            &SourceIdentity::History {
                oid: full.id.clone(),
            },
        );
        assert_eq!(selected, 1);
        assert_eq!(bindings[0], SourceIdentity::WorkingSet);
        assert_eq!(labels[0], "Working set");
        assert_eq!(
            labels[1],
            "abcdef12 · 2026-11-24 · Marcus Markiewicz — Fix conflict guard"
        );
    }

    #[test]
    fn tree_rows_reflect_content_keyed_reviewed_state_and_clear_on_change() {
        use crate::reviewed::{ReviewedDiffOptions, ReviewedTracker};
        use soda_ui_contract::{
            DisplayRow, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset,
        };

        let make = |path: &str, old: &str, new: &str| TextFile {
            path: path.to_owned(),
            status: None,
            notice: None,
            old: TextSnapshot::new(old.to_owned()),
            new: TextSnapshot::new(new.to_owned()),
            rows: vec![DisplayRow {
                kind: RowKind::Context,
                old: Some(SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(old.len()),
                }),
                new: Some(SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(new.len()),
                }),
            }],
        };

        let mut tracker = ReviewedTracker::default();
        let src = SourceIdentity::WorkingSet;
        let opts = ReviewedDiffOptions {
            all_lines: true,
            ignore_whitespace: false,
            show_whitespace: false,
        };
        let files_v1 = vec![
            make("src/a.rs", "old\n", "new\n"),
            make("src/b.rs", "old\n", "new\n"),
        ];
        let ids = vec![
            ("src/a.rs".to_owned(), "default".to_owned()),
            ("src/b.rs".to_owned(), "default".to_owned()),
        ];

        let key = ReviewedTracker::key_for(&src, "default", &files_v1[0], opts);
        assert!(tracker.toggle(key));

        let flags = tracker.file_flags(&src, &files_v1, &ids, opts);
        let rows = super::shell::tree_rows(&files_v1, &ids, &flags, "");
        assert!(rows
            .iter()
            .any(|r| r.file == Some(0) && r.label == "a.rs" && r.reviewed));
        assert!(rows
            .iter()
            .any(|r| r.file == Some(1) && r.label == "b.rs" && !r.reviewed));

        // Content edit invalidates the left-pane badge immediately.
        let files_v2 = vec![
            make("src/a.rs", "old\n", "edited\n"),
            make("src/b.rs", "old\n", "new\n"),
        ];
        let flags_v2 = tracker.file_flags(&src, &files_v2, &ids, opts);
        let rows_v2 = super::shell::tree_rows(&files_v2, &ids, &flags_v2, "");
        assert!(rows_v2
            .iter()
            .any(|r| r.file == Some(0) && r.label == "a.rs" && !r.reviewed));

        // Diff option change also clears the badge without mutating saved keys.
        let flags_ws = tracker.file_flags(
            &src,
            &files_v1,
            &ids,
            ReviewedDiffOptions {
                ignore_whitespace: true,
                ..opts
            },
        );
        let rows_ws = super::shell::tree_rows(&files_v1, &ids, &flags_ws, "");
        assert!(rows_ws
            .iter()
            .any(|r| r.file == Some(0) && r.label == "a.rs" && !r.reviewed));

        // Verify shell command IDs never collide across toolbar, search, and menu controls.
        let mut seen = std::collections::HashSet::new();
        for &(id, _) in super::shell::TOOLBAR {
            if id != 0 {
                assert!(seen.insert(id), "duplicate toolbar command id {id}");
            }
        }
        assert!(seen.insert(super::shell::SEARCH_FIELD));
        assert!(seen.insert(super::shell::CLEAR_SEARCH));
        assert!(seen.insert(super::shell::FIND_IN_FILE));
        assert!(seen.insert(super::shell::FIND_NEXT));
        assert!(seen.insert(super::shell::FIND_PREVIOUS));
        assert!(seen.insert(super::shell::FIND_CLOSE));
        assert!(seen.insert(super::shell::FIND_CASE));
        assert!(seen.insert(super::shell::FIND_FIELD));
        assert!(seen.insert(super::shell::FIND_INPUT));
        assert!(seen.insert(super::shell::FIND_STATUS));
    }

    #[test]
    fn parses_review_range_input_for_old_and_new_sides_and_rejects_invalid_ranges() {
        use soda_ui_contract::{NativeNoteRange, NativeNoteSide};

        assert_eq!(super::parse_review_range_input("  ", false).unwrap(), None);
        assert_eq!(
            super::parse_review_range_input("12", false).unwrap(),
            Some(NativeNoteRange {
                side: NativeNoteSide::New,
                start_line: 12,
                end_line: 12,
            })
        );
        assert_eq!(
            super::parse_review_range_input("4 - 9", true).unwrap(),
            Some(NativeNoteRange {
                side: NativeNoteSide::Old,
                start_line: 4,
                end_line: 9,
            })
        );
        assert!(super::parse_review_range_input("0-2", false).is_err());
        assert!(super::parse_review_range_input("9-4", true).is_err());
        assert!(super::parse_review_range_input("abc", false).is_err());
    }
}

impl State {
    fn sync_source_combo(&self, source: &SourceViewerAdopt) -> windows::core::Result<()> {
        if self.source_combo.is_invalid() {
            return Ok(());
        }
        let (bindings, labels, selected) =
            source_combo_entries(&source.sources, &source.source_identity);
        let heading: Vec<u16> = labels[selected].encode_utf16().chain([0]).collect();
        // SAFETY: STA owns chrome.source and source_combo.
        unsafe {
            SetWindowTextW(self.chrome.source, PCWSTR(heading.as_ptr()))?;
            let _ = InvalidateRect(Some(self.source_combo), None, false);
        }
        let mut picker_entries = Vec::with_capacity(bindings.len());
        for (idx, binding) in bindings.iter().enumerate() {
            match binding {
                SourceIdentity::WorkingSet => {
                    picker_entries.push(soda_ui_contract::NativeSourceEntry::new(
                        "working",
                        "Working set",
                    ));
                }
                SourceIdentity::History { oid } => {
                    if let Some(found) = source.sources.iter().find(|s| s.id == *oid) {
                        picker_entries.push(found.clone());
                    } else {
                        picker_entries.push(soda_ui_contract::NativeSourceEntry::new(
                            oid.clone(),
                            labels.get(idx).cloned().unwrap_or_else(|| oid.clone()),
                        ));
                    }
                }
                SourceIdentity::Unspecified => {
                    picker_entries.push(soda_ui_contract::NativeSourceEntry::new(
                        "unspecified",
                        labels
                            .get(idx)
                            .cloned()
                            .unwrap_or_else(|| "Unspecified source".to_owned()),
                    ));
                }
            }
        }
        self.source_entries.replace(picker_entries);
        self.source_labels.replace(labels);
        self.source_bindings.replace(bindings);
        self.source_selected_index.set(selected);
        if !self.applying_adopt.get() {
            self.resize(self.frame)?;
        }
        Ok(())
    }

    fn open_source_picker(&self) -> windows::core::Result<()> {
        if self.source_combo.is_invalid() || self.source_bindings.borrow().len() <= 1 {
            return Ok(());
        }
        if let Some(popup) = self.source_picker_popup.borrow().as_ref() {
            if popup.is_visible() {
                popup.hide();
                return Ok(());
            }
            let selected = self.source_selected_index.get();
            let entries = self.source_entries.borrow();
            popup.open_below(
                self.source_combo,
                &entries,
                Some(selected),
                self.theme.get() == shell::Theme::Dark,
            )?;
        }
        Ok(())
    }

    fn select_source_index(&self, index: usize) -> windows::core::Result<()> {
        if self.applying_adopt.get() {
            return Ok(());
        }
        if !self.confirm_discard_dirty_conflict_draft("Switch source") {
            return Ok(());
        }
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        let binding = self
            .source_bindings
            .borrow()
            .get(index)
            .cloned()
            .unwrap_or(SourceIdentity::Unspecified);
        self.source_selected_index.set(index);
        // SAFETY: self.source_combo is owned by this STA.
        unsafe {
            let _ = InvalidateRect(Some(self.source_combo), None, false);
        }
        let generation = self
            .live_generation
            .get()
            .checked_add(1)
            .ok_or_else(|| invalid_text("live viewer requires a generation-bound snapshot"))?;
        if generation == 0 {
            return Err(invalid_text(
                "live viewer requires a generation-bound snapshot",
            ));
        }
        let source_identity = self.live_source_identity.borrow().clone();
        let binding_revision = self.live_binding_revision.get();
        let inventory_revision = self.live_inventory_revision.get();
        match binding {
            SourceIdentity::WorkingSet => live
                .send_source(SourceLiveCommand::RestoreWorkingSet {
                    source_identity,
                    binding_revision,
                    inventory_revision,
                    generation,
                })
                .map_err(invalid_text),
            SourceIdentity::History { oid } => live
                .send_source(SourceLiveCommand::RequestHistory {
                    oid,
                    source_identity,
                    binding_revision,
                    inventory_revision,
                    generation,
                })
                .map_err(invalid_text),
            SourceIdentity::Unspecified => Ok(()),
        }
    }

    fn acknowledge_navigation(
        &self,
        command_id: &str,
        applied: bool,
        error: Option<String>,
    ) -> windows::core::Result<()> {
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        match live {
            LiveBridge::Sources(_) => self.acknowledge_navigation_owner(
                &PendingNavigationApply {
                    generation: self.live_generation.get(),
                    command_id: command_id.to_owned(),
                    line: None,
                    row: None,
                    source_identity: Some(self.live_source_identity.borrow().clone()),
                    file_identity: self
                        .live_identities
                        .borrow()
                        .get(self.selected.get())
                        .cloned(),
                    binding_revision: Some(self.live_binding_revision.get()),
                    inventory_revision: Some(self.live_inventory_revision.get()),
                },
                applied,
                error,
            ),
            LiveBridge::Legacy(_) => live
                .send_live(LiveCommand::AcknowledgeNavigation {
                    command_id: command_id.to_owned(),
                    applied,
                    error,
                })
                .map_err(invalid_text),
        }
    }

    fn acknowledge_navigation_owner(
        &self,
        pending: &PendingNavigationApply,
        applied: bool,
        error: Option<String>,
    ) -> windows::core::Result<()> {
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        let (Some(source_identity), Some(binding_revision), Some(inventory_revision)) = (
            pending.source_identity.clone(),
            pending.binding_revision,
            pending.inventory_revision,
        ) else {
            return self.acknowledge_navigation(&pending.command_id, applied, error);
        };
        match live {
            LiveBridge::Sources(_) => live
                .send_source(SourceLiveCommand::AcknowledgeNavigation {
                    command_id: pending.command_id.clone(),
                    applied,
                    error,
                    source_identity,
                    file_identity: pending.file_identity.clone(),
                    binding_revision,
                    inventory_revision,
                })
                .map_err(invalid_text),
            LiveBridge::Legacy(_) => {
                self.acknowledge_navigation(&pending.command_id, applied, error)
            }
        }
    }

    fn acknowledge_pending_navigation(
        &self,
        pending: &PendingNavigationApply,
        applied: bool,
        error: Option<String>,
    ) -> windows::core::Result<()> {
        match (
            pending.source_identity.clone(),
            pending.binding_revision,
            pending.inventory_revision,
        ) {
            (Some(_), Some(_), Some(_)) => {
                self.acknowledge_navigation_owner(pending, applied, error)
            }
            _ => self.acknowledge_navigation(&pending.command_id, applied, error),
        }
    }

    fn complete_pending_navigation(&self) -> windows::core::Result<()> {
        let Some(pending) = self.pending_navigation.borrow().clone() else {
            return Ok(());
        };
        let source_owner_current = match (
            pending.source_identity.as_ref(),
            pending.binding_revision,
            pending.inventory_revision,
            pending.file_identity.as_ref(),
        ) {
            (Some(identity), Some(binding), Some(inventory), Some(file_identity)) => {
                identity != &SourceIdentity::Unspecified
                    && identity == &*self.live_source_identity.borrow()
                    && binding == self.live_binding_revision.get()
                    && inventory == self.live_inventory_revision.get()
                    && self
                        .live_identities
                        .borrow()
                        .get(self.selected.get())
                        .is_some_and(|selected| selected == file_identity)
            }
            (None, None, None, None) => true,
            _ => false,
        };
        if !source_owner_current {
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some("soda: live native vdiff superseded stale navigation owner.".to_owned()),
            );
        }
        if pending.generation != self.live_generation.get() {
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some("soda: live native vdiff rejected stale navigation.".to_owned()),
            );
        }
        let files = self.files.borrow();
        let Some(file) = files.get(self.selected.get()) else {
            return Ok(());
        };
        if file
            .notice
            .as_deref()
            .is_some_and(|notice| notice.starts_with("Loading —"))
        {
            return Ok(());
        }
        if file.notice.is_some() {
            drop(files);
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some(
                    "soda: live native vdiff rejected navigation while source notice is visible."
                        .to_owned(),
                ),
            );
        }
        let Some(line) = pending.line else {
            drop(files);

            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(&pending, true, None);
        };
        let Ok(number) = usize::try_from(line) else {
            drop(files);
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some(format!("soda: native vdiff has no source line {line}.")),
            );
        };
        if number == 0 {
            drop(files);
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some(format!("soda: native vdiff has no source line {line}.")),
            );
        }
        let target = pending
            .row
            .and_then(|row| self.source_navigation_target(self.selected.get(), file, row));
        let Some((target_index, target_side, label)) =
            file.rows.iter().enumerate().find_map(|(index, row)| {
                if pending.row.is_some() && target.map(|target| target.0) != Some(index) {
                    return None;
                }
                let (source, span, side) = if let Some(span) = row
                    .new
                    .filter(|_| target.is_none_or(|target| target.1))
                    .filter(|span| pending.row.is_some() || span.number == number)
                {
                    (&file.new, span, true)
                } else {
                    let span = row
                        .old
                        .filter(|span| pending.row.is_some() || span.number == number)?;
                    (&file.old, span, false)
                };
                Some((
                    index,
                    side,
                    drawn_label(
                        row.kind,
                        span.number,
                        source.slice(span.start, span.end).unwrap_or(""),
                    ),
                ))
            })
        else {
            drop(files);
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some(format!("soda: native vdiff has no source line {line}.")),
            );
        };
        drop(files);
        let snapshot = self.visible.lock().map_err(|error| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                format!("native navigation viewport lock failed: {error}"),
            )
        })?;
        // Split publishes old and new labels per aligned file row, so file-row
        // index is not the published snapshot row that owns the destination label.
        let start = snapshot
            .rows
            .iter()
            .find(|row| {
                row.file == self.selected.get()
                    && row.row_index == target_index
                    && row.side == target_side
                    && snapshot.text[row.start..row.end].starts_with(&label)
            })
            .map(|row| row.start);
        let Some(start) = start else {
            drop(snapshot);
            self.pending_navigation.replace(None);
            return self.acknowledge_pending_navigation(
                &pending,
                false,
                Some(format!("soda: native vdiff has no source line {line}.")),
            );
        };
        let Some(row) = snapshot
            .rows
            .iter()
            .copied()
            .find(|row| row.start <= start && start < row.end)
        else {
            return Ok(());
        };
        // Geometry intersection acknowledges navigation only when the destination
        // remains inside the published native visible span.
        let dest_in_view = snapshot
            .range
            .is_some_and(|(range_start, range_end)| start >= range_start && start < range_end);
        let position = (row.top * snapshot.pixels_per_dip).floor() as i32;
        let position = position.max(0);
        let document_chars = snapshot.text.len();
        let range = snapshot.range;
        let split = snapshot.split;
        let scroll_y = snapshot.scroll_y;
        let generation = snapshot.generation;
        let presentation = snapshot.presentation;
        drop(snapshot);
        let stage = if dest_in_view {
            "pending-nav-applied"
        } else {
            "pending-nav-scroll"
        };
        emit_live_observe(
            &self.diagnostic,
            LiveObserve {
                stage,
                hwnd: self.pane,
                command_id: Some(&pending.command_id),
                generation,
                presentation,
                document_chars,
                split,
                scroll_y,
                range,
                dest_start: Some(start),
                detail: None,
            },
        )?;
        if dest_in_view {
            self.pending_navigation.replace(None);
            self.acknowledge_pending_navigation(&pending, true, None)
        } else {
            self.set_scroll(position)
        }
    }

    fn change_position(&self) -> String {
        let paint = self.measured_paint.borrow();
        let navigation = paint.as_ref().map(|paint| &paint.navigation);
        let Some(navigation) =
            navigation.filter(|navigation| !navigation.rows.is_empty() && !self.live_loading.get())
        else {
            return "0 of 0".to_owned();
        };
        let index = self
            .selected_change
            .get()
            .and_then(|row| navigation.rows.binary_search(&row).ok())
            .unwrap_or_else(|| {
                navigation
                    .positions
                    .partition_point(|(_, top)| *top <= self.scroll_y.get())
                    .saturating_sub(1)
            });
        format!("{} of {}", index + 1, navigation.rows.len())
    }

    fn reviewed_diff_options(&self) -> crate::reviewed::ReviewedDiffOptions {
        crate::reviewed::ReviewedDiffOptions {
            all_lines: self.all_lines.get(),
            ignore_whitespace: self.ignore_whitespace.get(),
            show_whitespace: self.show_whitespace.get(),
        }
    }

    fn selected_reviewed_key(&self) -> Option<crate::reviewed::ReviewedKey> {
        let index = self.selected.get();
        let files = self.files.borrow();
        let file = files.get(index)?;
        let identities = self.live_identities.borrow();
        let cl = identities.get(index).map_or("", |(_, cl)| cl.as_str());
        let source = self.live_source_identity.borrow();
        Some(crate::reviewed::ReviewedTracker::key_for(
            &source,
            cl,
            file,
            self.reviewed_diff_options(),
        ))
    }

    fn file_is_reviewed(&self, index: usize) -> bool {
        let files = self.files.borrow();
        let Some(file) = files.get(index) else {
            return false;
        };
        let identities = self.live_identities.borrow();
        let changelist = identities
            .get(index)
            .map_or("default", |(_, cl)| cl.as_str());
        let source = self.live_source_identity.borrow();
        let key = crate::reviewed::ReviewedTracker::key_for(
            &source,
            changelist,
            file,
            self.reviewed_diff_options(),
        );
        self.reviewed.borrow().is_reviewed(&key)
    }

    fn selected_is_reviewed(&self) -> bool {
        self.selected_reviewed_key()
            .is_some_and(|key| self.reviewed.borrow().is_reviewed(&key))
    }

    fn toggle_reviewed(&self) -> windows::core::Result<()> {
        if let Some(key) = self.selected_reviewed_key() {
            let _ = self.reviewed.borrow_mut().toggle(key);
            self.rebuild_file_tree()?;
            self.publish_command_state()?;
            // SAFETY: The owned toolbar redraws the updated Reviewed label immediately.
            unsafe {
                let _ = InvalidateRect(Some(self.toolbar), None, false);
            }
        }
        Ok(())
    }

    fn publish_command_state(&self) -> windows::core::Result<()> {
        let has_source = self
            .files
            .borrow()
            .get(self.selected.get())
            .is_some_and(|file| file.notice.is_none());
        let has_selection = self
            .visible
            .lock()
            .map_err(|error| invalid_text(error.to_string()))?
            .selection
            .is_some();
        let flags = command_availability(
            self.files.borrow().len(),
            self.selected.get(),
            has_source,
            has_selection,
        );
        let (previous_change, next_change) = self.change_targets()?;
        let (previous_file, next_file) = {
            let files = self.file_navigation.borrow();
            let position = files
                .iter()
                .position(|file| file.file == self.selected.get());
            (
                position.is_some_and(|index| index > 0),
                position.is_some_and(|index| index + 1 < files.len()),
            )
        };
        let mutable_source = matches!(self.live, Some(LiveBridge::Sources(_)))
            && self.live_actions_enabled.get()
            && *self.live_source_identity.borrow() == SourceIdentity::WorkingSet
            && self.has_action_owner()
            && !self.action_in_flight.get();
        let (known, merge, chunks) = {
            let inventory = self.live_merge_files.borrow();
            let active = self.live_active.borrow();
            let merge = inventory.as_ref().and_then(|files| {
                files.iter().find(|file| {
                    active
                        .as_ref()
                        .is_some_and(|(path, cl)| file.file == *path && file.changelist == *cl)
                })
            });
            (
                inventory.is_some(),
                merge.is_some(),
                merge.is_some_and(|file| file.has_unresolved_chunks),
            )
        };
        let mutable_file = mutable_source && known && !merge;
        let mutable_merge = mutable_source && merge;
        let commands = [
            (
                BLAME_OLD_COMMAND,
                self.live.is_some() && self.has_action_owner(),
            ),
            (
                BLAME_NEW_COMMAND,
                self.live.is_some() && self.has_action_owner(),
            ),
            (
                ADD_COMMENT_COMMAND,
                self.live.is_some() && self.has_action_owner() && has_source,
            ),
            (
                COPY_ALL_NOTES_COMMAND,
                self.live.is_some() && self.has_action_owner(),
            ),
            (PREVIOUS_FILE_COMMAND, previous_file),
            (NEXT_FILE_COMMAND, next_file),
            (COPY_COMMAND, flags.copy),
            (SELECT_ALL_COMMAND, flags.select_all),
            (shell::FIND_IN_FILE, has_source),
            (
                shell::FIND_NEXT,
                has_source && !self.find.borrow().matches.is_empty(),
            ),
            (
                shell::FIND_PREVIOUS,
                has_source && !self.find.borrow().matches.is_empty(),
            ),
            (SPLIT_COMMAND, flags.split),
            (PREVIOUS_CHANGE_COMMAND, previous_change.is_some()),
            (NEXT_CHANGE_COMMAND, next_change.is_some()),
            (ASSIGN_FILE_COMMAND, mutable_file),
            (REVERT_FILE_COMMAND, mutable_file),
            (REVERT_CL_COMMAND, mutable_file),
            (SUBMIT_CL_COMMAND, mutable_file),
            (RESOLVE_FILE_COMMAND, mutable_merge),
            (RESOLVE_CHUNK_COMMAND, mutable_merge && chunks),
            (
                CONTINUE_MERGE_COMMAND,
                self.live.is_some()
                    && !self.action_in_flight.get()
                    && self
                        .live_merge_transaction
                        .borrow()
                        .as_ref()
                        .is_some_and(|tx| tx.can_continue),
            ),
            (
                ABORT_MERGE_COMMAND,
                self.live.is_some()
                    && !self.action_in_flight.get()
                    && self.live_merge_transaction.borrow().is_some(),
            ),
            (
                ASSIGN_LINE_COMMAND,
                mutable_file
                    && self
                        .files
                        .borrow()
                        .get(self.selected.get())
                        .is_some_and(|file| !file.new.text().is_empty()),
            ),
        ];
        // SAFETY: This STA owns the toolbar and frame menu. TB_ENABLEBUTTON and
        // EnableMenuItem copy the command id; no Rust borrow spans the calls.
        unsafe {
            use windows::Win32::UI::Controls::TB_ENABLEBUTTON;
            SendMessageW(
                self.toolbar,
                TB_ENABLEBUTTON,
                Some(WPARAM(shell::CHANGE_POSITION)),
                Some(LPARAM(0)),
            );
            let change_pos = self.change_position();
            let pos_changed = {
                let mut last = self.last_change_position.borrow_mut();
                if *last != change_pos {
                    *last = change_pos.clone();
                    true
                } else {
                    false
                }
            };
            let mut caption: Vec<u16> = change_pos.encode_utf16().chain([0]).collect();
            let position = windows::Win32::UI::Controls::TBBUTTONINFOW {
                cbSize: std::mem::size_of::<windows::Win32::UI::Controls::TBBUTTONINFOW>() as u32,
                dwMask: windows::Win32::UI::Controls::TBIF_TEXT,
                pszText: windows::core::PWSTR(caption.as_mut_ptr()),
                ..Default::default()
            };
            SendMessageW(
                self.toolbar,
                windows::Win32::UI::Controls::TB_SETBUTTONINFOW,
                Some(WPARAM(shell::CHANGE_POSITION)),
                Some(LPARAM(&position as *const _ as isize)),
            );
            if pos_changed {
                let mut toolbar_rect = RECT::default();
                if GetClientRect(self.toolbar, &mut toolbar_rect).is_ok()
                    && toolbar_rect.right > 0
                    && toolbar_rect.bottom > 0
                {
                    let _ = shell::layout_toolbar(
                        self.toolbar,
                        &change_pos,
                        self.review.open_note_count.get(),
                        toolbar_rect.bottom - toolbar_rect.top,
                    );
                }
                let _ = InvalidateRect(Some(self.toolbar), None, false);
            }
            for (command, target, label, file_label, shortcut) in [
                (
                    PREVIOUS_CHANGE_COMMAND,
                    previous_change,
                    "Previous change",
                    "Previous file",
                    "Shift+F7",
                ),
                (
                    NEXT_CHANGE_COMMAND,
                    next_change,
                    "Next change",
                    "Next file",
                    "F7",
                ),
            ] {
                let caption = target
                    .filter(|(file, _)| *file != self.selected.get())
                    .and_then(|(file, _)| {
                        self.files.borrow().get(file).map(|file| file.path.clone())
                    })
                    .map_or_else(
                        || format!("{label} ({shortcut})"),
                        |path| format!("{file_label}: {path} ({shortcut})"),
                    );
                let mut caption: Vec<u16> = caption.encode_utf16().chain([0]).collect();
                let info = windows::Win32::UI::Controls::TBBUTTONINFOW {
                    cbSize: std::mem::size_of::<windows::Win32::UI::Controls::TBBUTTONINFOW>()
                        as u32,
                    dwMask: windows::Win32::UI::Controls::TBIF_TEXT,
                    pszText: windows::core::PWSTR(caption.as_mut_ptr()),
                    ..Default::default()
                };
                if SendMessageW(
                    self.toolbar,
                    windows::Win32::UI::Controls::TB_SETBUTTONINFOW,
                    Some(WPARAM(command)),
                    Some(LPARAM(&info as *const _ as isize)),
                )
                .0 == 0
                {
                    return Err(invalid_text(
                        "native toolbar could not set change navigation text",
                    ));
                }
            }
            let menu = GetMenu(self.frame);
            for (command, enabled) in commands {
                if shell::TOOLBAR.iter().any(|(id, _)| *id == command)
                    && SendMessageW(
                        self.toolbar,
                        TB_ENABLEBUTTON,
                        Some(WPARAM(command)),
                        Some(LPARAM(isize::from(enabled))),
                    )
                    .0 == 0
                {
                    return Err(invalid_text(format!(
                        "native toolbar could not set availability for command {command}"
                    )));
                }
                if !menu.is_invalid() {
                    let previous = EnableMenuItem(
                        menu,
                        command as u32,
                        MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED },
                    );
                    if previous.0 == -1 {
                        return Err(invalid_text(format!(
                            "native menu has no command {command}"
                        )));
                    }
                }
            }
            if !menu.is_invalid() {
                use windows::Win32::UI::Controls::*;
                for (command, selected, enabled) in [
                    (shell::CHANGES, !self.all_lines.get(), has_source),
                    (shell::ALL, self.all_lines.get(), has_source),
                    (shell::UNIFIED, !self.split.get(), has_source),
                    (shell::SPLIT, self.split.get(), has_source),
                    (
                        shell::IGNORE_WHITESPACE,
                        self.ignore_whitespace.get(),
                        has_source,
                    ),
                    (
                        shell::SHOW_WHITESPACE,
                        self.show_whitespace.get(),
                        has_source,
                    ),
                    (shell::REVIEWED, self.selected_is_reviewed(), has_source),
                    (
                        shell::REFRESH,
                        false,
                        self.source_command_enabled(shell::REFRESH),
                    ),
                    (shell::LIVE, self.live.is_some(), false),
                    (
                        shell::PREVIOUS_SOURCE,
                        false,
                        self.source_command_enabled(shell::PREVIOUS_SOURCE),
                    ),
                    (
                        shell::NEXT_SOURCE,
                        false,
                        self.source_command_enabled(shell::NEXT_SOURCE),
                    ),
                ] {
                    SendMessageW(
                        self.toolbar,
                        TB_ENABLEBUTTON,
                        Some(WPARAM(command)),
                        Some(LPARAM(isize::from(enabled))),
                    );
                    SendMessageW(
                        self.toolbar,
                        TB_CHECKBUTTON,
                        Some(WPARAM(command)),
                        Some(LPARAM(isize::from(selected))),
                    );
                    if command != shell::LIVE {
                        let previous = EnableMenuItem(
                            menu,
                            command as u32,
                            MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED },
                        );
                        if previous.0 == -1 {
                            return Err(invalid_text(format!(
                                "native shell menu has no command {command}"
                            )));
                        }
                        CheckMenuItem(
                            menu,
                            command as u32,
                            (MF_BYCOMMAND | if selected { MF_CHECKED } else { MF_UNCHECKED }).0,
                        );
                    }
                }
                // Only popup submenu items changed above; do not call DrawMenuBar here
                // because redrawing the top-level menu bar causes a visible white flash.
            }
        }
        self.publish_shell_status()
    }

    fn has_action_owner(&self) -> bool {
        self.live_active.borrow().is_some()
            && self.pending_focus.borrow().is_none()
            && self.live_source_error.borrow().is_none()
            && self.live_active.borrow().as_ref()
                == self.document_identity(self.selected.get()).as_ref()
            && !self.live_loading.get()
            && self
                .files
                .borrow()
                .get(self.selected.get())
                .is_some_and(|file| file.notice.is_none())
    }

    fn action_owner(&self) -> Option<NativeActionOwner> {
        if !self.has_action_owner() {
            return None;
        }
        let (file, changelist) = self.live_active.borrow().clone()?;
        let files = self.files.borrow();
        let shown = files.get(self.selected.get())?;
        if shown.notice.is_some() || self.live_loading.get() {
            return None;
        }
        Some(NativeActionOwner {
            source_identity: self.live_source_identity.borrow().clone(),
            generation: self.live_generation.get(),
            binding_revision: self.live_binding_revision.get(),
            inventory_revision: self.live_inventory_revision.get(),
            file,
            changelist,
            old_content: shown.old.text().to_owned(),
            new_content: shown.new.text().to_owned(),
        })
    }

    fn review_text(&self, text: &str) -> windows::core::Result<()> {
        if let Some(popup) = self.blame_popup.borrow().as_ref() {
            popup.set_text(text)?;
        }
        if self.review.blame_text.is_invalid() {
            return Ok(());
        }
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: This STA owns the read-only EDIT. The control copies the text.
        unsafe { SetWindowTextW(self.review.blame_text, PCWSTR(wide.as_ptr())) }
    }

    fn sync_inline_edit_position(&self) -> windows::core::Result<()> {
        if self.review.inline_edit.is_invalid() {
            return Ok(());
        }
        let Some((l, t, r, b)) = self.review.inline_edit_rect_doc.get() else {
            // SAFETY: STA owns inline_edit.
            unsafe {
                if IsWindowVisible(self.review.inline_edit).as_bool() {
                    let _ = ShowWindow(self.review.inline_edit, SW_HIDE);
                }
            }
            return Ok(());
        };
        if self.review.composer.borrow().is_none() {
            unsafe {
                if IsWindowVisible(self.review.inline_edit).as_bool() {
                    let _ = ShowWindow(self.review.inline_edit, SW_HIDE);
                }
            }
            return Ok(());
        }
        let scale_x = self.dpi_x.get() as f32 / 96.0;
        let scale_y = self.dpi_y.get() as f32 / 96.0;
        let scroll = self.scroll_y.get();
        let x = (l * scale_x).round() as i32;
        let y = (t * scale_y).round() as i32 - scroll;
        let w = ((r - l) * scale_x).round().max(40.0) as i32;
        let h = ((b - t) * scale_y).round().max(32.0) as i32;
        let mut pane_rect = RECT::default();
        // SAFETY: STA owns pane and inline_edit.
        unsafe {
            GetClientRect(self.pane, &mut pane_rect)?;
            let visible = y + h > 0 && y < pane_rect.bottom;
            if visible {
                MoveWindow(self.review.inline_edit, x, y, w, h, true)?;
                let _ = ShowWindow(self.review.inline_edit, SW_SHOW);
            } else {
                let _ = ShowWindow(self.review.inline_edit, SW_HIDE);
            }
        }
        Ok(())
    }

    fn send_review(
        &self,
        action: soda_ui_contract::NativeContextAction,
    ) -> windows::core::Result<()> {
        if self.review.in_flight.get() {
            return self.set_action_status("A review context request is pending.");
        }
        let Some(owner) = self.action_owner() else {
            return self
                .set_action_status("Review context unavailable. Select a loaded source file.");
        };
        let Some(live) = self.live.as_ref() else {
            return self.set_action_status("Captured review has no live notes session.");
        };
        let command = SourceLiveCommand::ReviewContext {
            owner: owner.clone(),
            action,
            reply: self.review.reply.clone(),
        };
        live.send_source(command).map_err(invalid_text)?;
        self.review.owner.replace(Some(owner));
        self.review.in_flight.set(true);
        Ok(())
    }

    fn open_blame_drawer(
        &self,
        action: soda_ui_contract::NativeContextAction,
    ) -> windows::core::Result<()> {
        self.review.blame_open.set(true);
        let dark = self.theme.get() == shell::Theme::Dark;
        if let Some(popup) = self.blame_popup.borrow().as_ref() {
            popup.set_text("")?;
            popup.open(dark)?;
        }
        self.send_review(action)
    }

    fn close_blame_drawer(&self) -> windows::core::Result<()> {
        self.review.blame_open.set(false);
        if let Some(popup) = self.blame_popup.borrow().as_ref() {
            popup.hide();
        }
        // SAFETY: STA owns fallback blame controls.
        unsafe {
            for control in self.review.blame_controls() {
                if !control.is_invalid() {
                    let _ = ShowWindow(control, SW_HIDE);
                }
            }
        }
        Ok(())
    }

    fn open_inline_composer_for_line(
        &self,
        side: soda_ui_contract::NativeNoteSide,
        line: u64,
    ) -> windows::core::Result<()> {
        self.open_inline_composer_for_range(soda_ui_contract::NativeNoteRange {
            side,
            start_line: line,
            end_line: line,
        })
    }

    fn open_inline_composer_for_range(
        &self,
        range: soda_ui_contract::NativeNoteRange,
    ) -> windows::core::Result<()> {
        if self.live.is_none() || !self.has_action_owner() {
            return self.set_action_status("Comments require a live review session.");
        }
        let header = format!(
            "Add comment on {}",
            crate::inline_comments::format_range_label(range)
        );
        self.review.composer.replace(Some(InlineComposerState {
            mode: InlineComposerMode::NewRange(range),
            header,
        }));
        self.review
            .inline_revision
            .set(self.review.inline_revision.get().wrapping_add(1));
        if !self.review.inline_edit.is_invalid() {
            // SAFETY: STA owns inline_edit.
            unsafe {
                let _ = SetWindowTextW(self.review.inline_edit, w!(""));
            }
        }
        self.draw_rows()?;
        self.sync_inline_edit_position()?;
        if !self.review.inline_edit.is_invalid() {
            unsafe {
                let _ = SetFocus(Some(self.review.inline_edit));
            }
        }
        Ok(())
    }

    fn open_inline_reply_composer(
        &self,
        thread_id: String,
        side: soda_ui_contract::NativeNoteSide,
        anchor_line: Option<u64>,
    ) -> windows::core::Result<()> {
        let anchor_label = match anchor_line {
            Some(line) => {
                crate::inline_comments::format_range_label(soda_ui_contract::NativeNoteRange {
                    side,
                    start_line: line,
                    end_line: line,
                })
            }
            None => "File comment".to_owned(),
        };
        let header = format!("Reply to thread ({anchor_label})");
        self.review.composer.replace(Some(InlineComposerState {
            mode: InlineComposerMode::Reply {
                thread_id,
                side,
                anchor_line,
            },
            header,
        }));
        self.review
            .inline_revision
            .set(self.review.inline_revision.get().wrapping_add(1));
        if !self.review.inline_edit.is_invalid() {
            unsafe {
                let _ = SetWindowTextW(self.review.inline_edit, w!(""));
            }
        }
        self.draw_rows()?;
        self.sync_inline_edit_position()?;
        if !self.review.inline_edit.is_invalid() {
            unsafe {
                let _ = SetFocus(Some(self.review.inline_edit));
            }
        }
        Ok(())
    }

    fn open_inline_composer_for_selection(&self) -> windows::core::Result<()> {
        if let Some((_, side, line)) = self.context_menu_row.take() {
            return self.open_inline_composer_for_line(side, line);
        }
        let selection = self
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .selection;
        if let Some(sel) = selection {
            let measured = self.measured_paint.borrow();
            let layouts = self.layouts.borrow();
            let mut min_line: Option<u64> = None;
            let mut max_line: Option<u64> = None;
            let mut sel_side = if sel.side {
                soda_ui_contract::NativeNoteSide::New
            } else {
                soda_ui_contract::NativeNoteSide::Old
            };
            if let Some(measured) = measured.as_ref() {
                for row in &measured.rows {
                    if let RowPaintKind::Source {
                        side, line_number, ..
                    } = row.kind
                    {
                        if let Some(run) = layouts.get(row.run) {
                            if run.side == sel.side
                                && run.start < sel.end
                                && run.start + run.text.text().len() > sel.start
                            {
                                sel_side = side;
                                min_line =
                                    Some(min_line.map_or(line_number, |m| m.min(line_number)));
                                max_line =
                                    Some(max_line.map_or(line_number, |m| m.max(line_number)));
                            }
                        }
                    }
                }
            }
            if let (Some(start_line), Some(end_line)) = (min_line, max_line) {
                return self.open_inline_composer_for_range(soda_ui_contract::NativeNoteRange {
                    side: sel_side,
                    start_line,
                    end_line,
                });
            }
        }
        if let Some(hover) = self.review.hovered_gutter.get() {
            return self.open_inline_composer_for_line(hover.side, hover.line);
        }
        let first = {
            let measured = self.measured_paint.borrow();
            measured.as_ref().and_then(|m| {
                m.rows.iter().find_map(|row| match row.kind {
                    RowPaintKind::Source {
                        side, line_number, ..
                    } => Some((side, line_number)),
                    _ => None,
                })
            })
        };
        if let Some((side, line)) = first {
            self.open_inline_composer_for_line(side, line)
        } else {
            self.set_action_status("No source line available to comment on.")
        }
    }

    fn close_inline_composer(&self) -> windows::core::Result<()> {
        if self.review.composer.borrow().is_none() {
            return Ok(());
        }
        self.review.composer.replace(None);
        self.review.inline_edit_rect_doc.set(None);
        self.review
            .inline_revision
            .set(self.review.inline_revision.get().wrapping_add(1));
        if !self.review.inline_edit.is_invalid() {
            // SAFETY: STA owns inline_edit and pane.
            unsafe {
                let _ = SetWindowTextW(self.review.inline_edit, w!(""));
                let _ = ShowWindow(self.review.inline_edit, SW_HIDE);
                let _ = SetFocus(Some(self.pane));
            }
        }
        unsafe {
            let _ = InvalidateRect(Some(self.pane), None, false);
        }
        Ok(())
    }

    fn submit_inline_composer(&self) -> windows::core::Result<()> {
        let Some(comp) = self.review.composer.borrow().clone() else {
            return Ok(());
        };
        let body = self.action_edit_text(self.review.inline_edit)?;
        if body.trim().is_empty() {
            return self.set_action_status("Enter a comment before posting.");
        }
        let action = match comp.mode {
            InlineComposerMode::NewRange(range) => {
                soda_ui_contract::NativeContextAction::PostRangeNote { body, range }
            }
            InlineComposerMode::Reply { thread_id, .. } => {
                soda_ui_contract::NativeContextAction::Reply {
                    thread: thread_id,
                    body,
                }
            }
        };
        self.close_inline_composer()?;
        self.send_review(action)
    }

    fn dispatch_inline_hit(&self, action: InlineHitAction) -> windows::core::Result<()> {
        match action {
            InlineHitAction::Reply {
                thread_id,
                side,
                anchor_line,
            } => self.open_inline_reply_composer(thread_id, side, anchor_line),
            InlineHitAction::Resolve(thread) => {
                self.send_review(soda_ui_contract::NativeContextAction::ResolveThread {
                    thread,
                    message: None,
                })
            }
            InlineHitAction::Abandon(thread) => {
                self.send_review(soda_ui_contract::NativeContextAction::AbandonThread {
                    thread,
                    reason: None,
                })
            }
            InlineHitAction::SubmitComposer => self.submit_inline_composer(),
            InlineHitAction::CancelComposer => self.close_inline_composer(),
        }
    }

    fn revert_chunk_at_context_row(&self) -> windows::core::Result<()> {
        let Some((row_index, _, _)) = self.context_menu_row.take() else {
            return self.set_action_status("Right-click a changed hunk to revert a chunk.");
        };
        let span = self
            .files
            .borrow()
            .get(self.selected.get())
            .and_then(|file| crate::inline_comments::find_chunk_span_at_row(file, row_index));
        let Some(span) = span else {
            return self.set_action_status("Selected line is not inside a changed chunk.");
        };
        let Some(owner) = self.action_owner() else {
            return self.set_action_status("Cannot revert chunk: file owner unavailable.");
        };
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        self.action_in_flight.set(true);
        self.set_action_status("Reverting chunk...")?;
        live.send_source(SourceLiveCommand::FileAction {
            owner,
            context: None,
            action: soda_ui_contract::NativeFileAction::RevertChunk {
                old_start: span.old_start,
                old_end: span.old_end,
                new_start: span.new_start,
                new_end: span.new_end,
            },
            reply: self.action_reply.clone(),
        })
        .map_err(invalid_text)?;
        self.publish_command_state()
    }

    fn apply_review_results(&self) -> windows::core::Result<()> {
        let replies: Vec<_> = self.review.results.borrow().try_iter().collect();
        for reply in replies {
            self.review.in_flight.set(false);
            let current = self.action_owner();
            let same_owner = current.as_ref() == Some(&reply.owner);
            let text = match reply.result {
                Ok(view) => {
                    self.review.open_note_count.set(view.open_note_count);
                    self.review
                        .file_open_counts
                        .replace(view.file_open_counts.into_iter().collect());
                    if same_owner {
                        self.review.inline_threads.replace(view.inline_threads);
                        self.review
                            .inline_revision
                            .set(self.review.inline_revision.get().wrapping_add(1));
                    }
                    if let Some(clipboard) = view.clipboard_text.as_deref() {
                        put_clipboard(self.frame, clipboard)?;
                        self.set_action_status(&format!(
                            "Copied {} comment(s) as agent instructions to clipboard.",
                            self.review.open_note_count.get()
                        ))?;
                    } else if reply.mutation {
                        self.set_action_status(&format!(
                            "Comment updated ({} open across review).",
                            self.review.open_note_count.get()
                        ))?;
                    }
                    view.text
                }
                Err(error) => {
                    self.set_action_status(&error)?;
                    error
                }
            };
            if self.review.blame_open.get() {
                self.review_text(&text).map_err(|error| {
                    invalid_text(format!("native review text update failed: {error}"))
                })?;
            }
            (self.diagnostic)(&format!("native action: review-context {text}"))
                .map_err(invalid_text)?;
            self.resize(self.frame)?;
            // SAFETY: STA owns toolbar, tree, and pane.
            unsafe {
                let _ = InvalidateRect(Some(self.toolbar), None, true);
                let _ = InvalidateRect(Some(self.tree), None, true);
                let _ = InvalidateRect(Some(self.pane), None, false);
            }
        }
        Ok(())
    }

    fn inspect_actions(&self) -> windows::core::Result<()> {
        self.action_context.replace(None);
        // SAFETY: The owned Apply button must wait for the current actor reply.
        unsafe {
            let _ =
                windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(self.action_apply, false);
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                self.action_cancel,
                !self.action_in_flight.get(),
            );
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                self.action_input,
                !self.action_in_flight.get(),
            );
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                self.action_line,
                !self.action_in_flight.get(),
            );
            for control in [self.merge_reference, self.merge_chunk] {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                    control,
                    !self.action_in_flight.get(),
                );
            }
        }
        if let (Some(live @ LiveBridge::Sources(_)), Some(owner)) =
            (self.live.as_ref(), self.action_owner())
        {
            if let Some(open_owner) = self.action_open_owner.borrow_mut().as_mut() {
                if !open_owner.same_target(&owner) {
                    return self
                        .set_action_status("Action target changed. Cancel and reopen the action.");
                }
                *open_owner = owner.clone();
            }
            live.send_source(SourceLiveCommand::FileAction {
                owner,
                context: None,
                action: NativeFileAction::Inspect,
                reply: self.action_reply.clone(),
            })
            .map_err(invalid_text)?;
        }
        self.publish_command_state()
    }

    fn set_action_status(&self, text: &str) -> windows::core::Result<()> {
        self.action_status_message.replace(Some(text.to_owned()));
        self.publish_shell_status()?;
        self.resize(self.frame)?;
        (self.diagnostic)(&format!("native action: {text}")).map_err(invalid_text)
    }

    fn status_height(&self, width: i32) -> windows::core::Result<i32> {
        let key = StatusFootprintKey {
            width,
            dpi: (self.dpi_x.get(), self.dpi_y.get()),
            font: unsafe { SendMessageW(self.action_label, WM_GETFONT, None, None).0 },
        };
        let mut slot = self.status_footprint.borrow_mut();
        if slot.as_ref().is_none_or(|cache| cache.key != key) {
            let height = self.measure_status_message(width, "")?;
            *slot = Some(StatusFootprint { key, height });
        }
        Ok(slot.as_ref().ok_or_else(unavailable)?.height)
    }

    fn measure_status_message(&self, width: i32, text: &str) -> windows::core::Result<i32> {
        self.record_render_work(|work| work.status_layouts += 1);
        unsafe { shell::status_message_height(self.action_label, width, text) }
    }

    fn footer_presentation(&self) -> windows::core::Result<shell::FooterPresentation> {
        let source = self.action_edit_text(self.chrome.source)?;
        let file_index = self
            .file_header(|header| header.current())
            .unwrap_or(self.selected.get());
        let files = self.files.borrow();
        let line = files.get(file_index).and_then(|file| {
            self.selected_change
                .get()
                .or_else(|| {
                    file.rows
                        .iter()
                        .position(|row| row.kind != RowKind::Context)
                })
                .and_then(|index| file.rows.get(index))
                .and_then(|row| row.new.or(row.old))
                .map(|line| line.number)
        });
        let file_count = {
            let items = self.tree_items.borrow();
            if items.len() == files.len() {
                let visible = items.iter().filter(|item| item.0 != 0).count();
                if visible == items.len() {
                    format!("{visible} file{}", if visible == 1 { "" } else { "s" })
                } else {
                    format!("{visible} / {} files", items.len())
                }
            } else {
                format!(
                    "{} file{}",
                    files.len(),
                    if files.len() == 1 { "" } else { "s" }
                )
            }
        };
        let totals = files.get(file_index).map(|file| {
            file.rows.iter().fold((0, 0), |(added, removed), row| {
                (
                    added + usize::from(row.kind == RowKind::Insert),
                    removed + usize::from(row.kind == RowKind::Delete),
                )
            })
        });
        Ok(shell::FooterPresentation {
            left: [
                file_count,
                source,
                files
                    .get(file_index)
                    .map_or_else(String::new, diff_layout::file_title),
            ],
            totals,
            right: [
                format!(
                    "Ln {}",
                    line.map_or_else(|| "-".to_owned(), |line| line.to_string())
                ),
                "UTF-8".to_owned(),
            ],
        })
    }

    fn publish_shell_status(&self) -> windows::core::Result<()> {
        if self.action_label == HWND::default() {
            return Ok(());
        }
        let text = {
            let files = self.files.borrow();
            let notice = files
                .get(self.selected.get())
                .and_then(|file| file.notice.as_deref());
            let error = self.live_source_error.borrow();
            let message = self.action_status_message.borrow();
            let text = if let Some(error) = error.as_deref() {
                Cow::Owned(format!("Source error: {error}"))
            } else if let Some(notice) = notice {
                Cow::Borrowed(shell_status_message(notice))
            } else if self.live_loading.get() {
                Cow::Borrowed("Loading...")
            } else if self.live.is_none()
                || *self.live_source_identity.borrow() != SourceIdentity::WorkingSet
            {
                Cow::Borrowed("Read-only")
            } else if files.get(self.selected.get()).is_none() {
                Cow::Borrowed("No file selected")
            } else {
                Cow::Borrowed("Ready")
            };
            match message.as_deref().map(shell_status_message) {
                Some(message) if text != "Ready" && message != text => format!("{text}\n{message}"),
                Some(message) => message.to_owned(),
                None => text.into_owned(),
            }
        };
        let text = if self.action_draft.borrow().is_none() {
            format!("{text}\n{}", self.footer_presentation()?.accessible_text())
        } else {
            text
        };
        if self.action_edit_text(self.action_label)? == text {
            return Ok(());
        }
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: This STA owns the STATIC control. SetWindowTextW copies the live string.
        unsafe {
            SetWindowTextW(self.action_label, PCWSTR(wide.as_ptr()))?;
            let _ = InvalidateRect(Some(self.action_label), None, false);
        }
        Ok(())
    }

    fn apply_action_results(&self) -> windows::core::Result<()> {
        let results: Vec<_> = self.action_results.borrow().try_iter().collect();
        // Publication repaints native chrome. Empty idle polls retain the painted frame.
        if results.is_empty() {
            return Ok(());
        }
        for reply in results {
            match reply.result {
                NativeActionResult::Available(context) => {
                    let context = *context;
                    if self.action_owner().as_ref() == Some(&reply.owner) {
                        if let Some((draft_owner, draft_context)) =
                            self.action_draft.borrow_mut().as_mut()
                        {
                            if draft_context == &context && draft_owner.same_target(&reply.owner) {
                                *draft_owner = reply.owner.clone();
                            }
                        }
                        let should_open =
                            self.action_open_owner.borrow().as_ref() == Some(&reply.owner);
                        self.action_context
                            .replace(Some((reply.owner.clone(), context)));
                        let can_apply = !self.action_in_flight.get()
                            && (should_open
                                || self
                                    .action_draft
                                    .borrow()
                                    .as_ref()
                                    .is_some_and(|(owner, _)| owner == &reply.owner));
                        if self.action_prompt.get().is_merge() {
                            unsafe {
                                let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                                    self.action_apply,
                                    can_apply,
                                );
                            }
                        } else if let Some(popup) = self.action_popup.borrow().as_ref() {
                            popup.set_apply_enabled(can_apply);
                        }
                        if should_open {
                            self.action_open_owner.replace(None);
                            self.show_file_action()?;
                        } else if self.conflict_draft.borrow().as_ref().is_some_and(|draft| {
                            draft.is_dirty()
                                && draft.is_stale(
                                    self.action_context
                                        .borrow()
                                        .as_ref()
                                        .map(|(_, ctx)| ctx.revision.as_str())
                                        .unwrap_or(""),
                                    self.action_context
                                        .borrow()
                                        .as_ref()
                                        .and_then(|(_, ctx)| ctx.staged_conflict.as_ref())
                                        .map(|s| &s.guard),
                                )
                        }) {
                            unsafe {
                                let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                                    self.action_apply,
                                    false,
                                );
                            }
                            self.set_action_status(
                                "Staged conflict draft is stale; discard or refresh and re-stage before applying.",
                            )?;
                        } else if !can_apply
                            && !self.action_in_flight.get()
                            && self.action_draft.borrow().is_some()
                        {
                            self.set_action_status(
                                "Action target changed. Cancel and reopen the action.",
                            )?;
                        }
                    }
                }
                NativeActionResult::Applied(message)
                | NativeActionResult::AppliedRefreshError(message) => {
                    self.action_in_flight.set(false);
                    // Undo and local staging end at Apply.
                    self.conflict_draft.replace(None);
                    self.close_action_input_force()?;
                    self.set_action_status(&format!(
                        "{} [{}]: {message}",
                        reply.owner.file, reply.owner.changelist,
                    ))?;
                }
                NativeActionResult::Failed(message) => {
                    self.action_in_flight.set(false);
                    self.set_action_status(&format!(
                        "{} [{}]: {message}",
                        reply.owner.file, reply.owner.changelist,
                    ))?;
                    self.inspect_actions()?;
                }
                NativeActionResult::Refused(message) => {
                    if !reply.inspection || self.action_owner().as_ref() == Some(&reply.owner) {
                        self.set_action_status(&message)?;
                    }
                    if !reply.inspection {
                        self.action_in_flight.set(false);
                        self.inspect_actions()?;
                    }
                }
            }
        }
        self.publish_command_state()
    }

    fn run_merge_transaction_command(&self, is_continue: bool) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return self.set_action_status("A native action is still pending.");
        }
        let Some(tx) = self.live_merge_transaction.borrow().clone() else {
            return self.set_action_status("No active merge transaction is in progress.");
        };
        if is_continue && !tx.can_continue {
            return self.set_action_status(&format!(
                "Cannot continue merge; {} unresolved conflict(s) remain.",
                tx.remaining_conflicts
            ));
        }
        let action_label = if is_continue {
            "Continue merge"
        } else {
            "Abort merge"
        };
        if !self.confirm_discard_dirty_conflict_draft(action_label) {
            return Ok(());
        }
        if !is_continue {
            let prompt: Vec<u16> = format!(
                "Abort active merge transaction for {}? Touched files will be restored to the pre-merge commit.",
                tx.target_ref
            )
            .encode_utf16()
            .chain([0])
            .collect();
            let title: Vec<u16> = "sd vdiff - Abort merge".encode_utf16().chain([0]).collect();
            // SAFETY: MessageBoxW targets the owned frame on this STA.
            let choice = unsafe {
                MessageBoxW(
                    Some(self.frame),
                    PCWSTR(prompt.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    windows::Win32::UI::WindowsAndMessaging::MB_YESNO
                        | windows::Win32::UI::WindowsAndMessaging::MB_ICONWARNING,
                )
            };
            if choice != windows::Win32::UI::WindowsAndMessaging::IDYES {
                return self.set_action_status("Kept active merge transaction.");
            }
        }
        // Invalidate and close any open conflict draft before crossing a merge transaction boundary.
        self.close_action_input_force()?;
        let Some(live) = self.live.as_ref() else {
            return self.set_action_status("Captured review source is read-only.");
        };
        let owner = self.action_owner().unwrap_or_else(|| NativeActionOwner {
            file: tx.target_ref.clone(),
            changelist: tx.origin.clone(),
            generation: 0,
            source_identity: self.live_source_identity.borrow().clone(),
            binding_revision: self.live_binding_revision.get(),
            inventory_revision: self.live_inventory_revision.get(),
            old_content: String::new(),
            new_content: String::new(),
        });
        let action = if is_continue {
            NativeFileAction::ContinueMerge {
                transaction_id: tx.id,
            }
        } else {
            NativeFileAction::AbortMerge {
                transaction_id: tx.id,
            }
        };
        live.send_source(SourceLiveCommand::FileAction {
            owner,
            context: None,
            action,
            reply: self.action_reply.clone(),
        })
        .map_err(invalid_text)?;
        self.action_in_flight.set(true);
        self.publish_command_state()?;
        self.set_action_status(if is_continue {
            "Continuing merge transaction..."
        } else {
            "Aborting merge transaction..."
        })
    }

    fn open_file_action(&self, prompt: NativeActionPrompt) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return self.set_action_status("A native action is still pending.");
        }
        if !self.close_action_input()? {
            return Ok(());
        }
        self.action_prompt.set(prompt);
        self.action_open_owner.replace(self.action_owner());
        self.inspect_actions()
    }

    fn show_file_action(&self) -> windows::core::Result<()> {
        let Some((owner, context)) = self.action_context.borrow().clone() else {
            return self.set_action_status("File actions unavailable. Refresh the current source.");
        };
        if self.action_owner().as_ref() != Some(&owner) {
            return self.set_action_status("Action target changed. Select the current file again.");
        }
        self.action_draft.replace(Some((owner, context.clone())));
        self.set_action_status(&match self.action_prompt.get() {
            NativeActionPrompt::Assign => format!(
                "Assign file {} from [{}]. Target changelist:",
                context.file, context.changelist,
            ),
            NativeActionPrompt::Revert => format!(
                "Revert file {} [{}] to its base. Apply discards its working changes.",
                context.file, context.changelist,
            ),
            NativeActionPrompt::AssignLine => format!(
                "Assign changed line in {} [{}]. Target changelist and worktree line:",
                context.file, context.changelist,
            ),
            NativeActionPrompt::RevertChangelist => format!(
                "Revert changelist [{}]. Apply discards working changes in these {} files:",
                context.changelist,
                context.changelist_files.len(),
            ),
            NativeActionPrompt::SubmitChangelist => format!(
                "Submit changelist [{}]. Apply creates a local commit with these {} files:",
                context.changelist,
                context.changelist_files.len(),
            ),
            NativeActionPrompt::ResolveFile => format!(
                "Resolve file {} [{}]. Choose a reference. Apply replaces the whole working result.",
                context.file, context.changelist,
            ),
            NativeActionPrompt::ResolveChunk => format!(
                "Resolve chunk in {} [{}]. Choose a reference and canonical chunk, then Apply.",
                context.file, context.changelist,
            ),
        })?;
        let changelist_action = matches!(
            self.action_prompt.get(),
            NativeActionPrompt::RevertChangelist | NativeActionPrompt::SubmitChangelist
        );
        let input = if changelist_action {
            context.changelist_files.join("; ")
        } else {
            context.changelist.clone()
        };
        let value: Vec<u16> = input.encode_utf16().chain([0]).collect();
        let line = self.selected_change.get().and_then(|start| {
            let files = self.files.borrow();
            files
                .get(self.selected.get())?
                .rows
                .get(start..)?
                .iter()
                .take_while(|row| row.kind != RowKind::Context)
                .find_map(|row| row.new.map(|line| line.number))
        });
        let line = match line {
            Some(line) => line.to_string(),
            None => String::new(),
        };
        if !self.action_prompt.get().is_merge() {
            if let Some(popup) = self.action_popup.borrow().as_ref() {
                let kind = match self.action_prompt.get() {
                    NativeActionPrompt::Assign => crate::dialogs::ActionDialogKind::Assign,
                    NativeActionPrompt::AssignLine => crate::dialogs::ActionDialogKind::AssignLine,
                    NativeActionPrompt::Revert => crate::dialogs::ActionDialogKind::Revert,
                    NativeActionPrompt::RevertChangelist => {
                        crate::dialogs::ActionDialogKind::RevertChangelist
                    }
                    NativeActionPrompt::SubmitChangelist => {
                        crate::dialogs::ActionDialogKind::SubmitChangelist
                    }
                    NativeActionPrompt::ResolveFile | NativeActionPrompt::ResolveChunk => {
                        unreachable!("merge actions stay inline")
                    }
                };
                let mut existing_changelists = context.available_changelists.clone();
                for (_, cl) in self.live_identities.borrow().iter() {
                    if !cl.is_empty() {
                        existing_changelists.push(cl.clone());
                    }
                }
                if !context.changelist.is_empty() {
                    existing_changelists.push(context.changelist.clone());
                }
                existing_changelists.sort();
                existing_changelists.dedup();
                if let Some(pos) = existing_changelists.iter().position(|cl| cl == "default") {
                    if pos > 0 {
                        let def = existing_changelists.remove(pos);
                        existing_changelists.insert(0, def);
                    }
                }
                let mut assignable_files: Vec<crate::dialogs::AssignableFileItem> = context
                    .assignable_files
                    .into_iter()
                    .map(|item| crate::dialogs::AssignableFileItem {
                        path: item.path,
                        changelist: item.changelist,
                    })
                    .collect();
                if assignable_files.is_empty() {
                    for (path, cl) in self.live_identities.borrow().iter() {
                        if !assignable_files.iter().any(|item| &item.path == path) {
                            assignable_files.push(crate::dialogs::AssignableFileItem {
                                path: path.clone(),
                                changelist: cl.clone(),
                            });
                        }
                    }
                }
                popup.open(crate::dialogs::ActionDialogRequest {
                    kind,
                    file: context.file,
                    changelist: context.changelist,
                    changelist_files: context.changelist_files,
                    existing_changelists,
                    assignable_files,
                    initial_line: line,
                    dark: self.theme.get() == shell::Theme::Dark,
                })?;
                return self.resize(self.frame);
            }
        }
        let line: Vec<u16> = line.encode_utf16().chain([0]).collect();
        // SAFETY: All controls are children of the owned frame. No borrow spans dispatch.
        unsafe {
            SendMessageW(
                self.action_input,
                windows::Win32::UI::Controls::EM_SETREADONLY,
                Some(WPARAM(usize::from(changelist_action))),
                None,
            );
            SetWindowTextW(self.action_input, PCWSTR(value.as_ptr()))?;
            SetWindowTextW(self.action_line, PCWSTR(line.as_ptr()))?;
            let _ = ShowWindow(
                self.action_input,
                if self.action_prompt.get() != NativeActionPrompt::Revert {
                    SW_SHOW
                } else {
                    SW_HIDE
                },
            );
            let _ = ShowWindow(
                self.action_line,
                if self.action_prompt.get() == NativeActionPrompt::AssignLine {
                    SW_SHOW
                } else {
                    SW_HIDE
                },
            );
            for control in [self.action_apply, self.action_cancel] {
                let _ = ShowWindow(control, SW_SHOW);
            }
            if self.action_prompt.get().is_merge() {
                let _ = ShowWindow(self.action_input, SW_HIDE);
                let _ = ShowWindow(self.action_line, SW_HIDE);
                for combo in [self.merge_reference, self.merge_chunk] {
                    SendMessageW(combo, CB_RESETCONTENT, None, None);
                }
                for side in &context.merge_references {
                    self.add_merge_choice(self.merge_reference, &side.label)?;
                }
                for chunk in &context.merge_chunks {
                    self.add_merge_choice(
                        self.merge_chunk,
                        &format!("Chunk {} [{}]", chunk.ordinal + 1, chunk.id),
                    )?;
                }
                let _ = ShowWindow(self.merge_reference, SW_SHOW);
                let _ = ShowWindow(
                    self.merge_chunk,
                    if self.action_prompt.get() == NativeActionPrompt::ResolveChunk {
                        SW_SHOW
                    } else {
                        SW_HIDE
                    },
                );
                for button in self.merge_stage_buttons {
                    let _ = ShowWindow(button, SW_SHOW);
                }
                for pane in self.merge_panes {
                    let _ = ShowWindow(pane, SW_SHOW);
                }
                let _ = ShowWindow(self.merge_preview, SW_SHOW);
                self.conflict_draft
                    .replace(context.staged_conflict.as_deref().cloned().map(|staged| {
                        crate::conflict_draft::ConflictDraft::new(
                            context.file.clone(),
                            context.changelist.clone(),
                            context.revision.clone(),
                            staged,
                        )
                    }));
                self.sync_stage_button_state();
                self.publish_three_pane_preview(&context, None, None)?;
            }
            let _ = SetFocus(Some(if self.action_prompt.get().is_merge() {
                self.merge_reference
            } else if self.action_prompt.get() != NativeActionPrompt::Revert {
                self.action_input
            } else {
                self.action_apply
            }));
        }
        self.resize(self.frame)
    }

    fn has_dirty_conflict_draft(&self) -> bool {
        self.conflict_draft
            .borrow()
            .as_ref()
            .is_some_and(crate::conflict_draft::ConflictDraft::is_dirty)
    }

    fn confirm_discard_dirty_conflict_draft(&self, action_label: &str) -> bool {
        let Some(warning) = self
            .conflict_draft
            .borrow()
            .as_ref()
            .and_then(crate::conflict_draft::ConflictDraft::dirty_close_warning)
        else {
            return true;
        };
        let prompt: Vec<u16> = warning.encode_utf16().chain([0]).collect();
        let title: Vec<u16> = format!("sd vdiff - {action_label}")
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: MessageBoxW targets the owned frame on this STA.
        let choice = unsafe {
            MessageBoxW(
                Some(self.frame),
                PCWSTR(prompt.as_ptr()),
                PCWSTR(title.as_ptr()),
                windows::Win32::UI::WindowsAndMessaging::MB_YESNO
                    | windows::Win32::UI::WindowsAndMessaging::MB_ICONWARNING,
            )
        };
        if choice == windows::Win32::UI::WindowsAndMessaging::IDYES {
            if let Some(draft) = self.conflict_draft.borrow_mut().as_mut() {
                draft.discard();
            }
            self.sync_stage_button_state();
            true
        } else {
            let _ = self.set_action_status("Kept unsaved staged conflict draft.");
            false
        }
    }

    fn sync_stage_button_state(&self) {
        let (has_draft, can_undo, is_dirty, editable_utf8, manual_allowed, manual_editing) = {
            let draft = self.conflict_draft.borrow();
            match draft.as_ref() {
                Some(draft) => (
                    true,
                    draft.can_undo(),
                    draft.is_dirty(),
                    draft.staged.editable_utf8,
                    draft.can_manual_edit().is_ok(),
                    draft.is_manual_editing(),
                ),
                None => (false, false, false, false, false, false),
            }
        };
        let busy = self.action_in_flight.get();
        let chunk_mode = self.action_prompt.get() == NativeActionPrompt::ResolveChunk;
        let pick_enabled = !busy && has_draft && (!chunk_mode || editable_utf8);
        let both_enabled = !busy && has_draft && editable_utf8;
        let states = [
            pick_enabled,
            pick_enabled,
            pick_enabled,
            both_enabled,
            both_enabled,
            !busy && has_draft && manual_allowed,
            !busy && can_undo,
            !busy && is_dirty,
        ];
        let edit_label = if manual_editing {
            w!("Stage Edit")
        } else {
            w!("Edit Result")
        };
        // SAFETY: All staged-pick buttons are owned children of this STA frame.
        unsafe {
            let _ = SetWindowTextW(self.merge_stage_buttons[5], edit_label);
            for (button, enabled) in self.merge_stage_buttons.into_iter().zip(states) {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(button, enabled);
            }
        }
    }

    fn set_merge_preview_text(&self, text: &str, editable: bool) -> windows::core::Result<()> {
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        self.suppress_merge_preview_change.set(true);
        // SAFETY: Owned preview EDIT control on this STA.
        let result = unsafe {
            SendMessageW(
                self.merge_preview,
                windows::Win32::UI::Controls::EM_SETREADONLY,
                Some(WPARAM(usize::from(!editable))),
                None,
            );
            SetWindowTextW(self.merge_preview, PCWSTR(wide.as_ptr()))
        };
        self.suppress_merge_preview_change.set(false);
        result
    }

    fn toggle_manual_merge_edit(&self) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return self.set_action_status("A native action is still pending.");
        }
        let is_editing = self
            .conflict_draft
            .borrow()
            .as_ref()
            .is_some_and(crate::conflict_draft::ConflictDraft::is_manual_editing);
        if is_editing {
            let editor_text = self.action_edit_text(self.merge_preview)?;
            let outcome = {
                let mut slot = self.conflict_draft.borrow_mut();
                let Some(draft) = slot.as_mut() else {
                    return self.set_action_status("No staged conflict draft is open.");
                };
                draft
                    .stage_manual_edit(&editor_text)
                    .map(|msg| (msg, draft.render_preview()))
            };
            self.sync_stage_button_state();
            return match outcome {
                Ok((message, preview)) => {
                    self.set_merge_preview_text(&preview, false)?;
                    self.set_action_status(&message)
                }
                Err(message) => self.set_action_status(&message),
            };
        }
        let outcome = {
            let mut slot = self.conflict_draft.borrow_mut();
            let Some(draft) = slot.as_mut() else {
                return self.set_action_status("No staged conflict sources available.");
            };
            draft.begin_manual_edit()
        };
        match outcome {
            Ok(editor_text) => {
                self.set_merge_preview_text(&editor_text, true)?;
                self.sync_stage_button_state();
                // SAFETY: Focus the editable preview pane on this STA.
                unsafe {
                    let _ = SetFocus(Some(self.merge_preview));
                }
                self.set_action_status(
                    "Manual edit active. Edit text below, then press Stage Edit or Apply.",
                )
            }
            Err(message) => {
                self.sync_stage_button_state();
                self.set_action_status(&message)
            }
        }
    }

    fn stage_merge_pick(
        &self,
        pick: soda_ui_contract::NativeStagedPick,
    ) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return self.set_action_status("A native action is still pending.");
        }
        let Some((_, context)) = self.action_draft.borrow().clone() else {
            return self.set_action_status("No conflict action is open.");
        };
        let chunk_id = if self.action_prompt.get() == NativeActionPrompt::ResolveChunk {
            // SAFETY: Read-only combo selection query on this STA.
            let index = unsafe { SendMessageW(self.merge_chunk, CB_GETCURSEL, None, None).0 };
            let Some(chunk) = usize::try_from(index)
                .ok()
                .and_then(|idx| context.merge_chunks.get(idx))
            else {
                return self.set_action_status("Choose a canonical conflict chunk before staging.");
            };
            Some(chunk.id.clone())
        } else {
            None
        };
        let outcome = {
            let mut draft_slot = self.conflict_draft.borrow_mut();
            let Some(draft) = draft_slot.as_mut() else {
                return self.set_action_status("No staged conflict sources available.");
            };
            let result = match chunk_id.as_deref() {
                Some(id) => draft.stage_chunk(id, pick),
                None => draft.stage_whole_file(pick),
            };
            result.map(|message| (message, draft.render_preview()))
        };
        self.sync_stage_button_state();
        match outcome {
            Ok((message, preview)) => {
                self.set_merge_preview_text(&preview, false)?;
                self.set_action_status(&message)
            }
            Err(message) => self.set_action_status(&message),
        }
    }

    fn undo_merge_draft(&self) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return self.set_action_status("A native action is still pending.");
        }
        let next_view = {
            let mut draft_slot = self.conflict_draft.borrow_mut();
            let Some(draft) = draft_slot.as_mut() else {
                return Ok(());
            };
            if !draft.undo() {
                return self.set_action_status("Nothing to undo in local conflict draft.");
            }
            draft.is_dirty().then(|| draft.render_preview())
        };
        self.sync_stage_button_state();
        if let Some(preview) = next_view {
            self.set_merge_preview_text(&preview, false)?;
            self.set_action_status("Undid previous local staged conflict pick.")
        } else {
            self.update_merge_preview()?;
            self.set_action_status("Undid local staged conflict draft back to clean state.")
        }
    }

    fn discard_merge_draft(&self) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return self.set_action_status("A native action is still pending.");
        }
        if let Some(draft) = self.conflict_draft.borrow_mut().as_mut() {
            draft.discard();
        }
        self.sync_stage_button_state();
        self.update_merge_preview()?;
        self.set_action_status("Discarded local staged conflict draft.")
    }

    fn close_action_input(&self) -> windows::core::Result<bool> {
        if self.action_in_flight.get() {
            self.set_action_status("The action is pending. Cancel cannot undo a queued mutation.")?;
            return Ok(false);
        }
        if !self.confirm_discard_dirty_conflict_draft("Discard staged conflict draft") {
            return Ok(false);
        }
        self.close_action_input_force()?;
        Ok(true)
    }

    fn close_action_input_force(&self) -> windows::core::Result<()> {
        self.action_draft.replace(None);
        self.action_open_owner.replace(None);
        if let Some(popup) = self.action_popup.borrow().as_ref() {
            popup.hide();
        }
        if let Some(draft) = self.conflict_draft.borrow_mut().as_mut() {
            draft.finalize_after_apply();
        }
        self.conflict_draft.replace(None);
        // SAFETY: These controls remain owned by the live frame.
        unsafe {
            SendMessageW(
                self.merge_preview,
                windows::Win32::UI::Controls::EM_SETREADONLY,
                Some(WPARAM(1)),
                None,
            );
            for control in [
                self.action_input,
                self.action_line,
                self.action_apply,
                self.action_cancel,
                self.merge_reference,
                self.merge_chunk,
                self.merge_stage_buttons[0],
                self.merge_stage_buttons[1],
                self.merge_stage_buttons[2],
                self.merge_stage_buttons[3],
                self.merge_stage_buttons[4],
                self.merge_stage_buttons[5],
                self.merge_stage_buttons[6],
                self.merge_stage_buttons[7],
                self.merge_panes[0],
                self.merge_panes[1],
                self.merge_panes[2],
                self.merge_preview,
            ] {
                let _ = ShowWindow(control, SW_HIDE);
            }
        }
        self.resize(self.frame)
    }

    fn add_merge_choice(&self, combo: HWND, label: &str) -> windows::core::Result<()> {
        let label: Vec<u16> = label.encode_utf16().chain([0]).collect();
        // SAFETY: The owned combo copies the string during this STA call.
        let result = unsafe {
            SendMessageW(
                combo,
                CB_ADDSTRING,
                None,
                Some(LPARAM(label.as_ptr() as isize)),
            )
        };
        if result.0 < 0 {
            return Err(invalid_text("native merge choice publication failed"));
        }
        Ok(())
    }

    fn selected_merge_target(
        &self,
        context: &NativeActionContext,
    ) -> Option<(String, Option<String>)> {
        // SAFETY: These read-only selection messages target controls owned by this STA.
        let reference = unsafe { SendMessageW(self.merge_reference, CB_GETCURSEL, None, None).0 };
        let side = usize::try_from(reference)
            .ok()
            .and_then(|index| context.merge_references.get(index))?;
        let chunk = if self.action_prompt.get() == NativeActionPrompt::ResolveChunk {
            let index = unsafe { SendMessageW(self.merge_chunk, CB_GETCURSEL, None, None).0 };
            Some(
                usize::try_from(index)
                    .ok()
                    .and_then(|index| context.merge_chunks.get(index))?
                    .id
                    .clone(),
            )
        } else {
            None
        };
        Some((side.reference.clone(), chunk))
    }

    fn publish_three_pane_preview(
        &self,
        context: &NativeActionContext,
        selected_reference: Option<&str>,
        selected_chunk: Option<&str>,
    ) -> windows::core::Result<()> {
        let preview = match crate::conflict_preview::build_three_pane_preview(
            context,
            selected_reference,
            selected_chunk,
        ) {
            Ok(preview) => preview,
            Err(message) => return self.set_action_status(&message),
        };
        for (control, text) in [
            (self.merge_panes[0], preview.ours.as_str()),
            (self.merge_panes[1], preview.base.as_str()),
            (self.merge_panes[2], preview.theirs.as_str()),
        ] {
            let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
            // SAFETY: This STA owns these read-only EDIT controls, which copy the text.
            unsafe { SetWindowTextW(control, PCWSTR(wide.as_ptr()))? };
        }
        let manual_editing = self
            .conflict_draft
            .borrow()
            .as_ref()
            .is_some_and(crate::conflict_draft::ConflictDraft::is_manual_editing);
        if !manual_editing {
            self.set_merge_preview_text(preview.selected.as_str(), false)?;
        }
        Ok(())
    }

    fn update_merge_preview(&self) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return Ok(());
        }
        let Some((_, context)) = self.action_draft.borrow().clone() else {
            return Ok(());
        };
        let chunk = if self.action_prompt.get() == NativeActionPrompt::ResolveChunk {
            // SAFETY: Read-only query on STA-owned combo box.
            let index = unsafe { SendMessageW(self.merge_chunk, CB_GETCURSEL, None, None).0 };
            usize::try_from(index)
                .ok()
                .and_then(|index| context.merge_chunks.get(index))
                .map(|entry| entry.id.clone())
        } else {
            None
        };
        // SAFETY: Read-only query on STA-owned combo box.
        let ref_index = unsafe { SendMessageW(self.merge_reference, CB_GETCURSEL, None, None).0 };
        let reference = usize::try_from(ref_index)
            .ok()
            .and_then(|index| context.merge_references.get(index))
            .map(|side| side.reference.clone());
        if reference.is_none()
            || (self.action_prompt.get() == NativeActionPrompt::ResolveChunk && chunk.is_none())
        {
            self.publish_three_pane_preview(&context, reference.as_deref(), chunk.as_deref())?;
            return self.set_action_status(
                "Choose a reference and a canonical chunk if required before Apply.",
            );
        }
        self.publish_three_pane_preview(&context, reference.as_deref(), chunk.as_deref())
    }

    fn action_edit_text(&self, control: HWND) -> windows::core::Result<String> {
        // SAFETY: The owned EDIT string is copied into a length-sized UTF-16 buffer.
        unsafe {
            let length = GetWindowTextLengthW(control);
            let mut value = vec![0u16; length as usize + 1];
            let copied = GetWindowTextW(control, &mut value);
            String::from_utf16(&value[..copied as usize])
                .map_err(|error| invalid_text(error.to_string()))
        }
    }

    fn apply_file_action(&self) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return self.set_action_status("A native action is still pending.");
        }
        let Some((owner, context)) = self.action_draft.borrow().clone() else {
            return self.set_action_status("No file action is open.");
        };
        if self.action_owner().as_ref() != Some(&owner) {
            return self.set_action_status(
                "Action target changed. Reopen and confirm the current target.",
            );
        }
        let read_action_input = || -> windows::core::Result<String> {
            if let Some(popup) = self.action_popup.borrow().as_ref() {
                if popup.is_visible() {
                    return Ok(popup.input_text());
                }
            }
            self.action_edit_text(self.action_input)
        };
        let read_action_line = || -> windows::core::Result<String> {
            if let Some(popup) = self.action_popup.borrow().as_ref() {
                if popup.is_visible() {
                    return Ok(popup.line_text());
                }
            }
            self.action_edit_text(self.action_line)
        };
        let action = match self.action_prompt.get() {
            NativeActionPrompt::Assign => {
                let mut files = self
                    .action_popup
                    .borrow()
                    .as_ref()
                    .filter(|popup| popup.is_visible())
                    .map(|popup| popup.selected_files())
                    .unwrap_or_default();
                if files.is_empty() {
                    if self
                        .action_popup
                        .borrow()
                        .as_ref()
                        .is_some_and(|popup| popup.is_visible())
                    {
                        return self.set_action_status("Select at least one file to assign.");
                    }
                    files.push(context.file.clone());
                }
                NativeFileAction::Assign {
                    changelist: read_action_input()?,
                    files,
                }
            }
            NativeActionPrompt::AssignLine => {
                let text = read_action_line()?;
                let Ok(line) = text.trim().parse::<u64>() else {
                    return self.set_action_status("Enter a positive worktree line number.");
                };
                if line == 0 {
                    return self.set_action_status("Enter a positive worktree line number.");
                }
                NativeFileAction::Chunk {
                    changelist: read_action_input()?,
                    line,
                }
            }
            NativeActionPrompt::Revert => NativeFileAction::Revert,
            NativeActionPrompt::RevertChangelist => NativeFileAction::RevertChangelist,
            NativeActionPrompt::SubmitChangelist => NativeFileAction::SubmitChangelist,
            NativeActionPrompt::ResolveFile | NativeActionPrompt::ResolveChunk => {
                let manual_editing = self
                    .conflict_draft
                    .borrow()
                    .as_ref()
                    .is_some_and(crate::conflict_draft::ConflictDraft::is_manual_editing);
                if manual_editing {
                    let editor_text = self.action_edit_text(self.merge_preview)?;
                    let stage_result = {
                        let mut slot = self.conflict_draft.borrow_mut();
                        slot.as_mut()
                            .map(|draft| draft.stage_manual_edit(&editor_text))
                    };
                    if let Some(Err(message)) = stage_result {
                        return self.set_action_status(&message);
                    }
                    self.sync_stage_button_state();
                    // SAFETY: Lock preview pane back to read-only before dispatching Apply.
                    unsafe {
                        SendMessageW(
                            self.merge_preview,
                            windows::Win32::UI::Controls::EM_SETREADONLY,
                            Some(WPARAM(1)),
                            None,
                        );
                    }
                }
                let dirty_staged = self
                    .conflict_draft
                    .borrow()
                    .as_ref()
                    .filter(|draft| draft.is_dirty())
                    .cloned();
                if let Some(draft) = dirty_staged {
                    let live_context = self
                        .action_context
                        .borrow()
                        .as_ref()
                        .map(|(_, ctx)| ctx.clone());
                    let check_context = live_context.as_ref().unwrap_or(&context);
                    match draft.build_apply_action(
                        &check_context.revision,
                        check_context.staged_conflict.as_ref().map(|s| &s.guard),
                    ) {
                        Ok(staged_action) => staged_action,
                        Err(message) => return self.set_action_status(&message),
                    }
                } else {
                    let Some((reference, chunk)) = self.selected_merge_target(&context) else {
                        return self.set_action_status(
                            "Choose a current merge reference and canonical chunk if required.",
                        );
                    };
                    match chunk {
                        Some(chunk) => NativeFileAction::ResolveChunk { reference, chunk },
                        None => NativeFileAction::ResolveFile { reference },
                    }
                }
            }
        };
        let Some(live) = self.live.as_ref() else {
            return self.set_action_status("Captured review source is read-only.");
        };
        live.send_source(SourceLiveCommand::FileAction {
            owner,
            context: Some(Box::new(context)),
            action,
            reply: self.action_reply.clone(),
        })
        .map_err(invalid_text)?;
        self.action_in_flight.set(true);
        if let Some(popup) = self.action_popup.borrow().as_ref() {
            popup.set_enabled(false);
        }
        // SAFETY: A second confirmation must wait for this actor result.
        unsafe {
            let _ =
                windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(self.action_apply, false);
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                self.action_cancel,
                false,
            );
            let _ =
                windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(self.action_input, false);
            let _ =
                windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(self.action_line, false);
            for control in [self.merge_reference, self.merge_chunk]
                .into_iter()
                .chain(self.merge_stage_buttons)
            {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(control, false);
            }
        }
        self.action_context.replace(None);
        self.set_action_status("Applying confirmed file action...")?;
        self.publish_command_state()
    }

    fn hit(&self, x: f32, y: f32, side: Option<bool>) -> windows::core::Result<(usize, bool)> {
        // Painting refreshes per-side wrapping after resize; no layout borrow spans
        // the synchronous native paint dispatch.
        // SAFETY: UpdateWindow dispatches only to the owned live pane on this STA.
        unsafe {
            UpdateWindow(self.pane).ok()?;
        }
        let x = x * 96.0 / self.dpi_x.get() as f32;
        let y = (y + self.scroll_y.get() as f32) * 96.0 / self.dpi_y.get() as f32;
        let side = if side.is_none() && self.split.get() {
            let mut rect = RECT::default();
            // SAFETY: Hit testing and painting use the same owned pane client width.
            unsafe { GetClientRect(self.pane, &mut rect)? };
            let width = rect.right as f32 * 96.0 / self.dpi_x.get() as f32;
            Some(x >= diff_layout::OVERVIEW_GUTTER + (width - diff_layout::OVERVIEW_GUTTER) / 2.0)
        } else {
            side
        };
        let layouts = self.layouts.borrow();
        let run = layouts
            .iter()
            .filter(|r| r.selectable)
            .filter(|r| side.is_none_or(|s| r.side == s))
            .min_by(|a, b| {
                let distance = |r: &LayoutRun| (r.y - y).max(0.0).max(y - r.y - r.height);
                distance(a).total_cmp(&distance(b))
            })
            .ok_or_else(unsupported)?;
        let mut trailing = Default::default();
        let mut inside = Default::default();
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: Native point hit testing uses the retained per-side STA layout.
        unsafe {
            run.layout.HitTestPoint(
                x - run.x,
                y - run.y,
                &mut trailing,
                &mut inside,
                &mut metrics,
            )?;
        }
        let position = metrics.textPosition
            + if trailing.as_bool() {
                metrics.length
            } else {
                0
            };
        let body = TextSnapshot::new(run.text.text()[run.body..].to_owned());
        let byte = body
            .to_utf8(Utf16Offset(position as usize))
            .map_err(|e| invalid_text(e.to_string()))?
            .0;
        Ok((run.start + run.body + byte.min(body.text().len()), run.side))
    }

    fn select(&self, start: usize, end: usize, side: bool) -> windows::core::Result<()> {
        self.active_side.set(side);

        {
            let mut visible = self
                .visible
                .lock()
                .map_err(|e| invalid_text(e.to_string()))?;
            visible.selection = (start != end).then_some(Selection {
                start: start.min(end),
                end: start.max(end),
                side,
                whole_source: false,
            });
        }
        // SAFETY: Snapshot lock ends before this native repaint request.
        unsafe { InvalidateRect(Some(self.pane), None, false).ok()? };

        self.publish_command_state()
    }

    #[cfg(test)]
    fn text_rectangles(
        &self,
        presentation: u64,
        start: usize,
        end: usize,
    ) -> windows::core::Result<Vec<f64>> {
        if presentation != self.presentation.get() {
            return Err(unavailable());
        }
        // SAFETY: This STA flushes its owned pane before reading layout geometry.
        unsafe {
            UpdateWindow(self.pane).ok()?;
        }
        let mut origin = windows::Win32::Foundation::POINT::default();
        // SAFETY: The pane and stack-owned point remain valid during this call.
        unsafe {
            windows::Win32::Graphics::Gdi::ClientToScreen(self.pane, &mut origin).ok()?;
        }
        let xscale = self.dpi_x.get() as f64 / 96.0;
        let yscale = self.dpi_y.get() as f64 / 96.0;
        let mut result = Vec::new();
        for run in self.layouts.borrow().iter() {
            for hit in run.rectangles(start, end)? {
                let left = hit.left.max(run.x);
                let right = (hit.left + hit.width).min(run.x + run.width);
                let top = (hit.top as f64 * yscale - self.scroll_y.get() as f64).max(0.0);
                let bottom = ((hit.top + hit.height) as f64 * yscale - self.scroll_y.get() as f64)
                    .min(self.page_height.get() as f64);
                if right > left && bottom > top {
                    result.extend([
                        origin.x as f64 + left as f64 * xscale,
                        origin.y as f64 + top,
                        (right - left) as f64 * xscale,
                        bottom - top,
                    ]);
                }
            }
        }
        Ok(result)
    }

    fn pointer(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> windows::core::Result<()> {
        let x = (lparam.0 as u16 as i16) as f32;
        let y = ((lparam.0 >> 16) as u16 as i16) as f32;
        let source_ready = || self.layouts.borrow().iter().any(|run| run.selectable);
        if message == WM_LBUTTONDOWN {
            // SAFETY: This STA flushes only its owned pane before using presented hit geometry.
            unsafe { UpdateWindow(self.pane).ok()? };
            let dip_x = x * 96.0 / self.dpi_x.get() as f32;
            let dip_y = y * 96.0 / self.dpi_y.get() as f32;
            let document_y = dip_y + self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
            let hit_inline = self
                .review
                .inline_hits
                .borrow()
                .iter()
                .find(|h| {
                    dip_x >= h.left
                        && dip_x <= h.right
                        && document_y >= h.top
                        && document_y <= h.bottom
                })
                .map(|h| h.action.clone());
            if let Some(action) = hit_inline {
                return self.dispatch_inline_hit(action);
            }
            if let Some(hover) = self
                .review
                .hovered_gutter
                .get()
                .filter(|hover| {
                    dip_x >= hover.btn_left
                        && dip_x <= hover.btn_right
                        && document_y >= hover.btn_top
                        && document_y <= hover.btn_bottom
                })
                .or_else(|| {
                    self.gutter_plus_at(dip_x, document_y).filter(|hover| {
                        dip_x >= hover.btn_left
                            && dip_x <= hover.btn_right
                            && document_y >= hover.btn_top
                            && document_y <= hover.btn_bottom
                    })
                })
            {
                return self.open_inline_composer_for_line(hover.side, hover.line);
            }
            let target = self.overview.borrow().target(dip_x, dip_y);
            if let Some(target) = target {
                self.set_scroll((target.top * self.dpi_y.get() as f32 / 96.0).floor() as i32)?;
                self.selected_change.set(Some(target.row));
                return Ok(());
            }
            let fold = self
                .fold_bounds
                .borrow()
                .iter()
                .position(|fold| document_y >= fold.top && document_y < fold.bottom);
            if let Some(index) = fold {
                return self.expand_fold(index);
            }
            if !source_ready() {
                return Ok(());
            }
            let (position, side) = self.hit(x, y, None)?;

            self.anchor.set(Some((position, side)));
            self.select(position, position, side)?;
            // SetCapture's null previous window is valid; verify resulting ownership.
            // SAFETY: Capture belongs to this owned pane on its STA.
            unsafe {
                SetCapture(self.pane);
                if windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() != self.pane {
                    return Err(windows::core::Error::from_thread());
                }
            }
        } else if let Some((anchor, side)) = self.anchor.get() {
            if message == WM_MOUSEMOVE && (wparam.0 as u32 & MK_LBUTTON.0) != MK_LBUTTON.0 {
                return Ok(());
            }
            if !source_ready() {
                if message == WM_LBUTTONUP {
                    self.anchor.set(None);

                    // SAFETY: Loading can outlive the drag; release only this pane's capture.
                    unsafe {
                        if windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() == self.pane {
                            ReleaseCapture()?;
                        }
                    }
                }
                return Ok(());
            }
            let (position, _) = self.hit(x, y, Some(side))?;
            {
                self.select(anchor, position, side)?;
            }
            if message == WM_LBUTTONUP {
                self.anchor.set(None);

                // SAFETY: The matching button-down took capture for this pane.
                unsafe {
                    ReleaseCapture()?;
                }
            }
        } else if message == WM_MOUSEMOVE {
            let dip_x = x * 96.0 / self.dpi_x.get() as f32;
            let dip_y = y * 96.0 / self.dpi_y.get() as f32;
            let document_y = dip_y + self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
            let next_hover = if self.live.is_some() && self.has_action_owner() {
                self.gutter_plus_at(dip_x, document_y)
            } else {
                None
            };
            let next_tip = self.pane_button_tooltip_at(dip_x, document_y, next_hover);
            if next_hover.is_some() || next_tip.is_some() {
                let mut tme = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<
                        windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT,
                    >() as u32,
                    dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
                    hwndTrack: self.pane,
                    dwHoverTime: 0,
                };
                // SAFETY: STA owns self.pane.
                unsafe {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut tme);
                }
            }
            if self.review.hovered_gutter.get() != next_hover {
                self.review.hovered_gutter.set(next_hover);
                // SAFETY: STA owns pane.
                unsafe {
                    let _ = InvalidateRect(Some(self.pane), None, false);
                }
            }
            self.update_pane_tooltip(next_tip);
        }
        Ok(())
    }

    fn pane_button_tooltip_at(
        &self,
        dip_x: f32,
        document_y: f32,
        gutter_hover: Option<HoveredGutterLine>,
    ) -> Option<String> {
        let inline_tip = self
            .review
            .inline_hits
            .borrow()
            .iter()
            .find(|hit| {
                dip_x >= hit.left
                    && dip_x <= hit.right
                    && document_y >= hit.top
                    && document_y <= hit.bottom
            })
            .map(|hit| match hit.action {
                InlineHitAction::Reply { .. } => "Reply to this inline comment thread.".to_owned(),
                InlineHitAction::Resolve(_) => {
                    "Mark this inline comment thread as resolved.".to_owned()
                }
                InlineHitAction::Abandon(_) => "Delete this inline comment thread.".to_owned(),
                InlineHitAction::SubmitComposer => {
                    "Post this inline comment (Ctrl+Enter).".to_owned()
                }
                InlineHitAction::CancelComposer => "Discard this comment draft (Esc).".to_owned(),
            });
        if inline_tip.is_some() {
            return inline_tip;
        }
        gutter_hover
            .filter(|hover| {
                dip_x >= hover.btn_left
                    && dip_x <= hover.btn_right
                    && document_y >= hover.btn_top
                    && document_y <= hover.btn_bottom
            })
            .map(|hover| format!("Add an inline comment on line {}.", hover.line))
    }

    fn update_pane_tooltip(&self, next: Option<String>) {
        let changed = *self.pane_tooltip_text.borrow() != next;
        if !changed {
            return;
        }
        self.pane_tooltip_text.replace(next);
        if let Some(tips) = self.control_tooltips.borrow().as_ref() {
            // SAFETY: STA owns control_tooltips; TTM_POP dismisses stale hover text immediately.
            unsafe {
                SendMessageW(
                    tips.window.0,
                    windows::Win32::UI::Controls::TTM_POP,
                    None,
                    None,
                );
            }
        }
    }

    fn gutter_plus_at(&self, dip_x: f32, document_y: f32) -> Option<HoveredGutterLine> {
        let measured = self.measured_paint.borrow();
        measured.as_ref().and_then(|m| {
            m.rows.iter().find_map(|row| {
                if document_y >= row.top && document_y < row.bottom {
                    if let RowPaintKind::Source {
                        column_x,
                        column_width,
                        row_index,
                        side,
                        line_number,
                        ..
                    } = row.kind
                    {
                        if dip_x >= column_x && dip_x < column_x + column_width {
                            let btn_left = column_x + GUTTER_PLUS_LEFT;
                            // Line numbers and code draw top-aligned at row.top; center on the first
                            // text line rather than the full row height so the button never sags below
                            // the digits or into the next row.
                            let line_h = m.line_text_height.min(row.bottom - row.top);
                            let btn_top = row.top + ((line_h - GUTTER_PLUS_SIZE) * 0.5).max(0.0);
                            return Some(HoveredGutterLine {
                                row_index,
                                side,
                                line: line_number,
                                btn_left,
                                btn_top,
                                btn_right: btn_left + GUTTER_PLUS_SIZE,
                                btn_bottom: btn_top + GUTTER_PLUS_SIZE,
                            });
                        }
                    }
                }
                None
            })
        })
    }

    fn copy_selection(&self) -> windows::core::Result<()> {
        let selected = self
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .selection;
        let Some(selected) = selected else {
            return Ok(());
        };
        if selected.whole_source {
            let files = self.files.borrow();
            let file = files.get(self.selected.get()).ok_or_else(unavailable)?;
            let source = if selected.side { &file.new } else { &file.old };
            return put_clipboard(self.pane, source.text());
        }
        let text = {
            let runs = self.layouts.borrow();
            let mut text = String::new();
            for run in runs
                .iter()
                .filter(|r| r.selectable && r.side == selected.side)
            {
                let bounds = run.body_bounds();
                let start = selected.start.max(bounds.start);
                let end = selected.end.min(bounds.end);
                if start < end {
                    text.push_str(&run.text.text()[start - run.start..end - run.start]);
                    if end == bounds.end && selected.end > end {
                        text.push_str(&run.terminator);
                    }
                }
            }
            text
        };
        put_clipboard(self.pane, &text)
    }

    fn select_all(&self) -> windows::core::Result<()> {
        // Whole-source selection uses the existing exact captured snapshot.
        // It is not reconstructed from labels: an empty line or final CRLF
        // must survive even though it has no drawn body rectangle.
        // SAFETY: The owned live pane is flushed on its publishing STA without a borrowed layout.
        unsafe {
            UpdateWindow(self.pane).ok()?;
        }
        let side = if self.split.get() {
            self.active_side.get()
        } else {
            true
        };

        let bounds = {
            let layouts = self.layouts.borrow();
            let mut runs = layouts.iter().filter(|run| run.side == side);
            runs.next().map(|first| {
                let start = first.body_bounds().start;
                let end = runs.next_back().unwrap_or(first).body_bounds().end;
                (start, end)
            })
        };
        let mut visible = self
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?;
        visible.selection = bounds.map(|(start, end)| Selection {
            start,
            end,
            side,
            whole_source: true,
        });
        drop(visible);
        // SAFETY: The snapshot lock is released before invalidating the owned pane.
        unsafe { InvalidateRect(Some(self.pane), None, false).ok()? };
        self.publish_command_state()
    }
}

fn unavailable() -> windows::core::Error {
    windows::core::Error::from(windows::core::HRESULT(0x80004005u32 as i32))
}

fn native_hwnd_render_target_properties() -> D2D1_RENDER_TARGET_PROPERTIES {
    D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
        ..D2D1_RENDER_TARGET_PROPERTIES::default()
    }
}

fn invalid_text(message: impl AsRef<str>) -> windows::core::Error {
    windows::core::Error::new(
        windows::core::HRESULT(0x80004005u32 as i32),
        message.as_ref(),
    )
}

fn global_free(memory: HGLOBAL) -> windows::core::Result<()> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        #[link_name = "GlobalFree"]
        fn win32_global_free(hmem: HGLOBAL) -> HGLOBAL;
    }
    // SAFETY: memory is an owned GMEM_MOVEABLE HGLOBAL from GlobalAlloc on this
    // thread. Native GlobalFree consumes it. NULL means success. A leftover
    // handle means failure, and GetLastError is the native code.
    let leftover = unsafe { win32_global_free(memory) };
    if leftover.0.is_null() {
        Ok(())
    } else {
        Err(windows::core::Error::from_thread())
    }
}

#[cfg(not(test))]
fn clipboard_opener_identity() -> String {
    // SAFETY: GetOpenClipboardWindow/GetWindowThreadProcessId read the current
    // clipboard owner. A NULL HWND is unknown, not proof that no caller holds
    // the clipboard. OpenClipboard(None) also yields NULL.
    match unsafe { GetOpenClipboardWindow() } {
        Ok(hwnd) if !hwnd.0.is_null() => {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            format!("HWND={hwnd:?} PID={pid}")
        }
        _ => "HWND=unknown PID=unknown".to_string(),
    }
}

#[cfg(test)]
fn put_clipboard(_hwnd: HWND, text: &str) -> windows::core::Result<()> {
    *TEST_CLIPBOARD_TEXT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = text.to_owned();
    Ok(())
}

#[cfg(not(test))]
fn put_clipboard(_hwnd: HWND, text: &str) -> windows::core::Result<()> {
    let _clipboard = CLIPBOARD_ACCESS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let units: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let bytes = units
        .len()
        .checked_mul(2)
        .ok_or_else(|| invalid_text("clipboard allocation size overflow"))?;
    // Transfer exactly once to Windows on successful SetClipboardData. Every failure before
    // that transfer frees our allocation. CloseClipboard runs on all opened paths.
    // SAFETY: Moveable storage is filled within its allocation while locked, then transferred or freed.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes)?;
        let result = (|| {
            let pointer = GlobalLock(memory).cast::<u16>();
            if pointer.is_null() {
                let error = windows::core::Error::from_thread();
                return Err(windows::core::Error::new(
                    error.code(),
                    format!("clipboard GlobalLock failed: {error}"),
                ));
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), pointer, units.len());
            windows::Win32::Foundation::SetLastError(windows::Win32::Foundation::WIN32_ERROR(0));
            if let Err(error) = GlobalUnlock(memory) {
                if windows::Win32::Foundation::GetLastError().0 != 0 {
                    return Err(windows::core::Error::new(
                        error.code(),
                        format!("clipboard GlobalUnlock failed: {error}"),
                    ));
                }
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            loop {
                match OpenClipboard(None) {
                    Ok(()) => break,
                    Err(_error) if std::time::Instant::now() < deadline => {
                        std::thread::yield_now();
                    }
                    Err(error) => {
                        return Err(windows::core::Error::new(
                            error.code(),
                            format!("clipboard OpenClipboard failed: {error}"),
                        ));
                    }
                }
            }
            let write = EmptyClipboard().and_then(|()| {
                SetClipboardData(13, Some(windows::Win32::Foundation::HANDLE(memory.0))).map(|_| ())
            });
            let close = CloseClipboard();
            Ok((write.is_ok(), write.and(close)))
        })();
        match result {
            Ok((true, result)) => result,
            Ok((false, result)) => {
                global_free(memory)?;
                result
            }
            Err(error) => {
                let opener = clipboard_opener_identity();
                match global_free(memory) {
                    Ok(()) => Err(windows::core::Error::new(
                        error.code(),
                        format!("clipboard failed: {error}; opener {opener}; cleanup succeeded"),
                    )),
                    Err(cleanup) => Err(windows::core::Error::new(
                        error.code(),
                        format!(
                            "clipboard failed: {error}; opener {opener}; cleanup failed: {cleanup}"
                        ),
                    )),
                }
            }
        }
    }
}

fn drawn_label(kind: RowKind, number: usize, raw: &str) -> String {
    let marker = match kind {
        RowKind::Context => " ",
        RowKind::Delete => "-",
        RowKind::Insert => "+",
    };
    // The span includes the source line terminator. DirectWrite breaks on it, so each row used two line heights.
    let line = raw.trim_end_matches(['\r', '\n']);
    format!("{number} {marker} {line}")
}

fn unsupported() -> windows::core::Error {
    windows::core::Error::new(
        windows::core::HRESULT(0x80004005u32 as i32),
        "native text operation unsupported",
    )
}

#[cfg(test)]
fn native_word_boundaries(text: &str) -> windows::core::Result<Rc<[usize]>> {
    let snapshot = TextSnapshot::new(text.to_owned());
    let utf16 = snapshot.utf16();
    if utf16.is_empty() {
        return Ok(Rc::from([0]));
    }

    let module = unsafe { LoadLibraryExW(w!("Msftedit.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)? };
    let hwnd = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            MSFTEDIT_CLASS,
            w!(""),
            WS_POPUP | WINDOW_STYLE(ES_MULTILINE as u32),
            0,
            0,
            1,
            1,
            None,
            None,
            Some(HINSTANCE(module.0)),
            None,
        )
    } {
        Ok(hwnd) => hwnd,
        Err(error) => {
            unsafe {
                let _ = FreeLibrary(module);
            }
            return Err(error);
        }
    };

    let result = (|| {
        let mut raw_ole: *mut c_void = std::ptr::null_mut();
        let message = unsafe {
            SendMessageW(
                hwnd,
                EM_GETOLEINTERFACE,
                None,
                Some(LPARAM((&mut raw_ole as *mut *mut c_void) as isize)),
            )
        };
        if message.0 == 0 || raw_ole.is_null() {
            return Err(invalid_text("RichEdit EM_GETOLEINTERFACE failed"));
        }
        let ole = unsafe { IRichEditOle::from_raw(raw_ole) };
        let document: ITextDocument = ole.cast()?;
        let mut lexical_starts = Vec::new();

        let mut process_span = |utf8_start: usize,
                                utf8_end: usize,
                                utf16_start: usize,
                                utf16_end: usize|
         -> windows::core::Result<()> {
            let span = utf16
                .get(utf16_start..utf16_end)
                .ok_or_else(|| invalid_text("RichEdit Word span exceeded source UTF-16"))?;
            let span_length = i32::try_from(span.len()).map_err(|error| {
                invalid_text(format!("RichEdit Word span length overflow: {error}"))
            })?;
            let current = unsafe { document.Range(0, 0)? };
            let current_length = unsafe { current.GetStoryLength()? };
            if current_length < 0 {
                return Err(invalid_text("RichEdit returned a negative story length"));
            }
            let target = unsafe { document.Range(0, current_length)? };
            let bstr = BSTR::from_wide(span);
            unsafe { target.SetText(&bstr)? };
            let expected_length = span_length
                .checked_add(1)
                .ok_or_else(|| invalid_text("RichEdit Word story length overflow"))?;
            let actual_length = unsafe { document.Range(0, 0)?.GetStoryLength()? };
            if actual_length != expected_length {
                return Err(invalid_text(format!(
                    "RichEdit TOM SetText story length mismatch: expected {} including the terminal story marker, got {}",
                    expected_length, actual_length
                )));
            }
            let actual_text = unsafe { document.Range(0, span_length)?.GetText()? };
            if &*actual_text != span {
                return Err(invalid_text(
                    "RichEdit TOM SetText text did not match the original counted UTF-16 span",
                ));
            }

            let mut local_start = 0usize;
            while local_start < span.len() {
                let cp = i32::try_from(local_start).map_err(|error| {
                    invalid_text(format!("RichEdit Word range start overflow: {error}"))
                })?;
                let range = unsafe { document.Range(cp, cp)? };
                let movement = unsafe { range.Move(tomWord.0, 1)? };
                if movement <= 0 {
                    return Err(invalid_text(
                        "RichEdit TOM Word movement made no forward progress",
                    ));
                }
                let raw_start = cp;
                let raw_end = unsafe { range.GetStart()? };
                if raw_start < 0 || raw_end < 0 {
                    return Err(invalid_text("RichEdit returned a negative Word range"));
                }
                let raw_start = usize::try_from(raw_start).map_err(|error| {
                    invalid_text(format!("RichEdit Word start overflow: {error}"))
                })?;
                let raw_end = usize::try_from(raw_end).map_err(|error| {
                    invalid_text(format!("RichEdit Word end overflow: {error}"))
                })?;
                if raw_start != local_start || raw_end <= raw_start || raw_end > span.len() {
                    return Err(invalid_text(
                        "RichEdit TOM Word ranges were not contiguous and in bounds",
                    ));
                }
                let absolute_start = utf16_start
                    .checked_add(raw_start)
                    .ok_or_else(|| invalid_text("RichEdit Word start offset overflow"))?;
                let absolute_end = utf16_start
                    .checked_add(raw_end)
                    .ok_or_else(|| invalid_text("RichEdit Word end offset overflow"))?;
                if absolute_end > utf16_end {
                    return Err(invalid_text("RichEdit Word range crossed its source span"));
                }
                let start = snapshot
                    .to_utf8(Utf16Offset(absolute_start))
                    .map_err(|error| {
                        invalid_text(format!(
                            "RichEdit Word start was not a scalar boundary: {error}"
                        ))
                    })?
                    .0;
                let end = snapshot
                    .to_utf8(Utf16Offset(absolute_end))
                    .map_err(|error| {
                        invalid_text(format!(
                            "RichEdit Word end was not a scalar boundary: {error}"
                        ))
                    })?
                    .0;
                if start < utf8_start || end > utf8_end || end <= start {
                    return Err(invalid_text(
                        "RichEdit Word UTF-8 range was outside its source span",
                    ));
                }
                let source = text.get(start..end).ok_or_else(|| {
                    invalid_text("RichEdit Word UTF-8 range was not a source boundary")
                })?;
                if source.chars().any(char::is_alphanumeric) {
                    lexical_starts.push(start);
                }
                local_start = raw_end;
            }
            Ok(())
        };

        let mut span_utf8_start = 0usize;
        let mut span_utf16_start = 0usize;
        for (position, character) in text.char_indices() {
            if !matches!(character, '\0' | '\n' | '\r') {
                continue;
            }
            let span_utf8_end = position;
            let span_utf16_end = snapshot
                .to_utf16(Utf8Offset(position))
                .map_err(|error| {
                    invalid_text(format!("RichEdit span boundary was invalid: {error}"))
                })?
                .0;
            if span_utf8_start < span_utf8_end {
                process_span(
                    span_utf8_start,
                    span_utf8_end,
                    span_utf16_start,
                    span_utf16_end,
                )?;
            }
            span_utf8_start = position
                .checked_add(character.len_utf8())
                .ok_or_else(|| invalid_text("RichEdit separator offset overflow"))?;
            span_utf16_start = span_utf16_end
                .checked_add(character.len_utf16())
                .ok_or_else(|| invalid_text("RichEdit separator UTF-16 offset overflow"))?;
        }
        if span_utf8_start < text.len() {
            process_span(span_utf8_start, text.len(), span_utf16_start, utf16.len())?;
        }

        let mut boundaries = vec![0];
        for start in lexical_starts.into_iter().skip(1) {
            if boundaries.last().copied() != Some(start) {
                boundaries.push(start);
            }
        }
        if boundaries.last().copied() != Some(text.len()) {
            boundaries.push(text.len());
        }
        Ok(Rc::from(boundaries))
    })();

    let destroy = unsafe { DestroyWindow(hwnd) };
    match destroy {
        Err(destroy_error) => match result {
            Ok(_) => Err(windows::core::Error::new(
                destroy_error.code(),
                format!(
                    "RichEdit Word cleanup failed: DestroyWindow failed: {destroy_error}; \
                     Msftedit.dll remains loaded because the HWND was not destroyed"
                ),
            )),
            Err(error) => Err(windows::core::Error::new(
                error.code(),
                format!(
                    "{error}; cleanup failed: DestroyWindow failed: {destroy_error}; \
                     Msftedit.dll remains loaded because the HWND was not destroyed"
                ),
            )),
        },
        Ok(()) => match (result, unsafe { FreeLibrary(module) }) {
            (Ok(boundaries), Ok(())) => Ok(boundaries),
            (Err(error), Ok(())) => Err(error),
            (Err(error), Err(cleanup)) => Err(windows::core::Error::new(
                error.code(),
                format!("{error}; cleanup failed: FreeLibrary failed: {cleanup}"),
            )),
            (Ok(_), Err(error)) => Err(error),
        },
    }
}

fn native_line_boundaries(
    document: &str,
    runs: &[(usize, &IDWriteTextLayout, &TextSnapshot)],
) -> windows::core::Result<Vec<usize>> {
    if document.is_empty() {
        if !runs.is_empty() {
            return Err(invalid_text(
                "native line layouts were supplied for an empty document",
            ));
        }
        return Ok(vec![0]);
    }
    if runs.is_empty() {
        return Err(invalid_text(
            "native line layouts were not published for a non-empty document",
        ));
    }
    let mut boundaries = vec![0];
    for (start, layout, snapshot) in runs {
        let label = snapshot.text();
        let end = start
            .checked_add(label.len())
            .ok_or_else(|| invalid_text("native line layout offset overflowed"))?;
        if document.get(*start..end) != Some(label) {
            return Err(invalid_text(
                "native line layout text does not match its document range",
            ));
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: Metrics output is this stack struct for the caller's owned layout.
        unsafe { layout.GetMetrics(&mut metrics)? };
        let count = usize::try_from(metrics.lineCount)
            .map_err(|error| invalid_text(format!("invalid native layout line count: {error}")))?;
        if count == 0 {
            return Err(invalid_text(
                "native layout reported no lines for document text",
            ));
        }
        let mut lines = vec![DWRITE_LINE_METRICS::default(); count];
        let mut actual = 0u32;
        // SAFETY: The buffer length equals the measured line count.
        unsafe { layout.GetLineMetrics(Some(&mut lines), &mut actual)? };
        if actual as usize != count {
            return Err(invalid_text(
                "native line metric count did not match GetMetrics",
            ));
        }
        let mut utf16_end = 0usize;
        for (line_index, line) in lines.iter().enumerate() {
            utf16_end = utf16_end
                .checked_add(line.length as usize)
                .ok_or_else(|| invalid_text("native line length overflowed"))?;
            let label_end = snapshot
                .to_utf8(Utf16Offset(utf16_end))
                .map_err(|error| invalid_text(error.to_string()))?
                .0;
            let mut document_end = start
                .checked_add(label_end)
                .ok_or_else(|| invalid_text("native line document offset overflowed"))?;
            if line_index + 1 == count && document.as_bytes().get(document_end) == Some(&b'\n') {
                document_end += 1;
            }
            if boundaries.last().copied() != Some(document_end) {
                boundaries.push(document_end);
            }
        }
    }
    if boundaries.last().copied() != Some(document.len()) {
        return Err(invalid_text(
            "native line metrics did not cover the document",
        ));
    }
    Ok(boundaries)
}

#[cfg(test)]
fn moved_text_boundary(
    boundaries: &[usize],
    position: usize,
    count: i32,
) -> windows::core::Result<(usize, i32)> {
    if count == 0 || boundaries.len() == 1 {
        return Ok((position, 0));
    }
    let rank = if count > 0 {
        boundaries
            .partition_point(|boundary| *boundary <= position)
            .saturating_sub(1)
    } else {
        boundaries.partition_point(|boundary| *boundary < position)
    };
    let requested = usize::try_from(count.unsigned_abs())
        .map_err(|error| invalid_text(format!("invalid native text movement count: {error}")))?;
    let target = if count > 0 {
        rank.saturating_add(requested).min(boundaries.len() - 1)
    } else {
        rank.saturating_sub(requested)
    };
    let moved = i32::try_from(rank.abs_diff(target))
        .map_err(|error| invalid_text(format!("native text movement count overflow: {error}")))?;
    Ok((boundaries[target], if count < 0 { -moved } else { moved }))
}

unsafe extern "system" fn inline_edit_subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_KEYDOWN {
        let vk = wparam.0 as u16;
        let frame = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut c_void);
        if vk == windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0 {
            if !frame.is_invalid() {
                let _ = PostMessageW(Some(frame), INLINE_EDIT_CANCEL_MSG, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        if vk == windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN.0
            && GetKeyState(VK_CONTROL.0 as i32) < 0
        {
            if !frame.is_invalid() {
                let _ = PostMessageW(Some(frame), INLINE_EDIT_SUBMIT_MSG, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
    }
    if message == WM_CHAR && (wparam.0 == 0x1b || wparam.0 == 0x0a) {
        return LRESULT(0);
    }
    let parent = GetParent(hwnd).unwrap_or_default();
    let prev = if !parent.is_invalid() {
        let ptr = GetWindowLongPtrW(parent, GWLP_USERDATA) as *const State;
        if !ptr.is_null() {
            (*ptr).review.inline_edit_prev_proc.get()
        } else {
            0
        }
    } else {
        0
    };
    if prev != 0 {
        let orig: WNDPROC = std::mem::transmute(prev);
        CallWindowProcW(orig, hwnd, message, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

unsafe extern "system" fn find_edit_subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_MENU, VK_RETURN, VK_SHIFT};
    let frame = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut c_void);
    if message == WM_KEYDOWN {
        let vk = wparam.0 as u16;
        if vk == VK_ESCAPE.0 {
            if !frame.is_invalid() {
                SendMessageW(
                    frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::FIND_CLOSE)),
                    Some(LPARAM(0)),
                );
            }
            return LRESULT(0);
        }
        if vk == VK_RETURN.0 {
            if !frame.is_invalid() {
                let command = if GetKeyState(VK_SHIFT.0 as i32) < 0 {
                    shell::FIND_PREVIOUS
                } else {
                    shell::FIND_NEXT
                };
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(command)), Some(LPARAM(0)));
            }
            return LRESULT(0);
        }
    }
    if message == WM_SYSKEYDOWN
        && wparam.0 == 0x43
        && GetKeyState(VK_MENU.0 as i32) < 0
        && GetKeyState(VK_CONTROL.0 as i32) >= 0
    {
        if !frame.is_invalid() {
            SendMessageW(
                frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_CASE)),
                Some(LPARAM(0)),
            );
        }
        return LRESULT(0);
    }
    if message == WM_CHAR && matches!(wparam.0, 0x0d | 0x0a | 0x1b) {
        return LRESULT(0);
    }
    if message == WM_SYSCHAR && matches!(wparam.0, 0x43 | 0x63) {
        return LRESULT(0);
    }
    let prev = if !frame.is_invalid() {
        let ptr = GetWindowLongPtrW(frame, GWLP_USERDATA) as *const State;
        if !ptr.is_null() {
            (*ptr).chrome.find_input_prev_proc.get()
        } else {
            0
        }
    } else {
        0
    };
    if prev != 0 {
        let orig: WNDPROC = std::mem::transmute(prev);
        CallWindowProcW(orig, hwnd, message, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Userdata is installed after State initialization and cleared before frame destruction. All callbacks are on its STA.
        unsafe {
            use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODT_MENU};
            if message == WM_MEASUREITEM {
                let item = &mut *(lparam.0 as *mut MEASUREITEMSTRUCT);
                if item.CtlType == ODT_MENU {
                    if let Err(error) = shell::measure_menu(hwnd, item) {
                        eprintln!("native menu measurement failed: {error}");
                        PostQuitMessage(1);
                    }
                    return LRESULT(1);
                }
            }
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
            let theme = if pointer.is_null() {
                shell::Theme::Dark
            } else {
                (*pointer).theme.get()
            };
            if message == WM_MENUCHAR {
                match shell::menu_character(HMENU(lparam.0 as *mut c_void), wparam.0 as u16) {
                    Ok(result) => return result,
                    Err(error) => {
                        if !pointer.is_null() {
                            *(*pointer).error.borrow_mut() =
                                Some(format!("native menu mnemonic failed: {error}"));
                        }
                        eprintln!("native menu mnemonic failed: {error}");
                        PostQuitMessage(1);
                        return LRESULT(0);
                    }
                }
            }
            if message == WM_DRAWITEM {
                let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
                if item.CtlType == ODT_MENU {
                    if let Err(error) = shell::draw_menu(hwnd, item, theme.palette()) {
                        if !pointer.is_null() {
                            *(*pointer).error.borrow_mut() =
                                Some(format!("native menu drawing failed: {error}"));
                        }
                        eprintln!("native menu drawing failed: {error}");
                        PostQuitMessage(1);
                    }
                    return LRESULT(1);
                }
            }
            if !pointer.is_null()
                && hwnd == (*pointer).frame
                && matches!(message, WM_NCPAINT | WM_NCACTIVATE)
            {
                let result = DefWindowProcW(hwnd, message, wparam, lparam);
                if !GetMenu(hwnd).is_invalid() {
                    if let Err(error) = shell::draw_menu_border(hwnd, theme.palette()) {
                        *(*pointer).error.borrow_mut() =
                            Some(format!("native menu border paint failed: {error}"));
                        PostQuitMessage(1);
                    }
                }
                return result;
            }
            if message == WM_NCDESTROY {
                if !pointer.is_null() && hwnd == (*pointer).pane {
                    if let Err(error) = (*pointer).retire_visible() {
                        *(*pointer).error.borrow_mut() = Some(error.to_string());
                        PostQuitMessage(1);
                    }
                }
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            } else if !pointer.is_null() {
                let state = &*pointer;
                if message == WM_TIMER && wparam.0 == REFRESH_SPINNER_TIMER_ID {
                    if let Err(error) = state.advance_refresh_spinner() {
                        *(*pointer).error.borrow_mut() =
                            Some(format!("native refresh spinner failed: {error}"));
                        PostQuitMessage(1);
                    }
                    return LRESULT(0);
                }
                #[cfg(feature = "test-probe")]
                if message == WM_COPYDATA && hwnd == state.pane && lparam.0 != 0 {
                    let copy = &*(lparam.0 as *const NativeCopyData);
                    if copy.dw_data == 5 {
                        let _ = state.select_source_index(wparam.0);
                        return LRESULT(1);
                    }
                    if matches!(copy.dw_data, 1..=4) {
                        let reply_hwnd = HWND(wparam.0 as *mut c_void);
                        if reply_hwnd.is_invalid() || !IsWindow(Some(reply_hwnd)).as_bool() {
                            return LRESULT(0);
                        }
                        let text = if copy.dw_data == 1 {
                            state.visible_text()
                        } else if copy.dw_data == 2 {
                            let snapshot = match state.visible.lock() {
                                Ok(snapshot) => snapshot,
                                Err(_) => return LRESULT(0),
                            };
                            if let Some((start, end)) = snapshot.range {
                                let characters = snapshot.text.chars().collect::<Vec<_>>();
                                characters
                                    .get(start.min(characters.len())..end.min(characters.len()))
                                    .map(|slice| slice.iter().collect())
                                    .unwrap_or_else(|| snapshot.text.clone())
                            } else {
                                snapshot.text.clone()
                            }
                        } else if copy.dw_data == 3 {
                            state.source_labels.borrow().join("\n")
                        } else {
                            state
                                .source_labels
                                .borrow()
                                .get(state.source_selected_index.get())
                                .cloned()
                                .unwrap_or_default()
                        };
                        let bytes = text.as_bytes();
                        let cb_data = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
                        let reply = NativeCopyData {
                            dw_data: copy.dw_data,
                            cb_data,
                            lp_data: if cb_data == 0 {
                                std::ptr::null_mut()
                            } else {
                                bytes.as_ptr() as *mut c_void
                            },
                        };
                        let _ = SendMessageW(
                            reply_hwnd,
                            WM_COPYDATA,
                            Some(WPARAM(hwnd.0 as usize)),
                            Some(LPARAM((&reply as *const NativeCopyData) as isize)),
                        );
                        return LRESULT(1);
                    }
                }
                if message == WM_ERASEBKGND && hwnd == state.frame {
                    use windows::Win32::Graphics::Gdi::HDC;
                    let mut rect = RECT::default();
                    if GetClientRect(hwnd, &mut rect).is_ok() {
                        let dc = HDC(wparam.0 as *mut c_void);
                        let palette = state.theme.get().palette();
                        shell::fill(dc, &rect, palette.surface);
                        let mut sidebar = RECT::default();
                        let mut bar = RECT::default();
                        if GetWindowRect(state.tree, &mut sidebar).is_ok()
                            && GetWindowRect(state.toolbar, &mut bar).is_ok()
                        {
                            let mut bottom = windows::Win32::Foundation::POINT {
                                x: bar.left,
                                y: bar.bottom,
                            };
                            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(
                                state.frame,
                                &mut bottom,
                            );
                            let edge = sidebar.right - sidebar.left;
                            let separator = (5.0 * state.dpi_x.get() as f32 / 96.0).round() as i32;
                            shell::fill(
                                dc,
                                &RECT {
                                    left: edge,
                                    right: edge + separator,
                                    ..rect
                                },
                                if state.theme.get() == shell::Theme::Dark {
                                    shell::rgb(17, 19, 21)
                                } else {
                                    shell::rgb(232, 235, 238)
                                },
                            );
                            shell::fill(
                                dc,
                                &RECT {
                                    left: edge,
                                    top: 0,
                                    right: edge + 1,
                                    bottom: rect.bottom,
                                },
                                palette.border,
                            );
                            shell::fill(
                                dc,
                                &RECT {
                                    left: edge + separator - 1,
                                    top: bottom.y - 1,
                                    right: rect.right,
                                    bottom: bottom.y,
                                },
                                palette.border,
                            );
                            shell::fill(
                                dc,
                                &RECT {
                                    left: edge + separator - 1,
                                    right: edge + separator,
                                    ..rect
                                },
                                palette.border,
                            );
                            if state.find.borrow().open && !state.chrome.find_field.is_invalid() {
                                let mut pane_rect = RECT::default();
                                if GetWindowRect(state.pane, &mut pane_rect).is_ok() {
                                    let mut pane_origin = windows::Win32::Foundation::POINT {
                                        x: pane_rect.left,
                                        y: pane_rect.top,
                                    };
                                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(
                                        state.frame,
                                        &mut pane_origin,
                                    );
                                    if pane_origin.y > bottom.y {
                                        shell::fill(
                                            dc,
                                            &RECT {
                                                left: edge + separator - 1,
                                                top: pane_origin.y - 1,
                                                right: rect.right,
                                                bottom: pane_origin.y,
                                            },
                                            palette.border,
                                        );
                                    }
                                }
                            }
                            let mut status = RECT::default();
                            if GetWindowRect(state.action_label, &mut status).is_ok()
                                && state.action_draft.borrow().is_none()
                            {
                                let mut point = windows::Win32::Foundation::POINT {
                                    x: status.left,
                                    y: status.top,
                                };
                                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(
                                    state.frame,
                                    &mut point,
                                );
                                shell::fill(
                                    dc,
                                    &RECT {
                                        top: point.y,
                                        bottom: point.y + 1,
                                        ..rect
                                    },
                                    palette.border,
                                );
                            }
                        }
                        return LRESULT(1);
                    }
                }
                if matches!(
                    message,
                    WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN
                ) {
                    let dc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut c_void);
                    let control = HWND(lparam.0 as *mut _);
                    if message == WM_CTLCOLOREDIT
                        && (control == state.chrome.search
                            || (!state.chrome.find_input.is_invalid()
                                && control == state.chrome.find_input)
                            || (!state.review.inline_edit.is_invalid()
                                && control == state.review.inline_edit))
                    {
                        let palette = state.theme.get().palette();
                        windows::Win32::Graphics::Gdi::SetBkMode(
                            dc,
                            windows::Win32::Graphics::Gdi::OPAQUE,
                        );
                        return LRESULT(shell::control_color(
                            dc,
                            false,
                            shell::Palette {
                                surface: palette.background,
                                ..palette
                            },
                        ));
                    }
                    let brush = shell::control_color(
                        dc,
                        message != WM_CTLCOLOREDIT,
                        state.theme.get().palette(),
                    );
                    if [state.chrome.source, state.chrome.source_caption]
                        .contains(&HWND(lparam.0 as *mut _))
                    {
                        windows::Win32::Graphics::Gdi::SetTextColor(
                            dc,
                            state.theme.get().palette().muted,
                        );
                    } else if !state.chrome.find_status.is_invalid()
                        && control == state.chrome.find_status
                    {
                        let find = state.find.borrow();
                        let color = if !find.query.is_empty() && find.matches.is_empty() {
                            shell::rgb(220, 96, 96)
                        } else {
                            state.theme.get().palette().muted
                        };
                        windows::Win32::Graphics::Gdi::SetTextColor(dc, color);
                    }
                    return LRESULT(brush);
                }
                if message == WM_DRAWITEM {
                    let item = &*(lparam.0 as *const windows::Win32::UI::Controls::DRAWITEMSTRUCT);
                    if !state.source_combo.is_invalid() && item.hwndItem == state.source_combo {
                        let entries = state.source_entries.borrow();
                        let selected = state.source_selected_index.get();
                        let (title, badge) =
                            crate::picker::trigger_button_text(&entries, Some(selected));
                        let font = windows::Win32::Graphics::Gdi::HFONT(
                            SendMessageW(item.hwndItem, WM_GETFONT, None, None).0 as *mut _,
                        );
                        let hot =
                            (item.itemState.0 & 0x0040) != 0 || (item.itemState.0 & 0x0001) != 0;
                        let open = state
                            .source_picker_popup
                            .borrow()
                            .as_ref()
                            .is_some_and(|p| p.is_visible());
                        crate::picker::draw_trigger_button(
                            item.hDC,
                            &item.rcItem,
                            &crate::picker::TriggerButtonDraw {
                                title: &title,
                                badge: &badge,
                                hot,
                                open,
                                dark: state.theme.get() == shell::Theme::Dark,
                                font,
                                dpi: state.dpi_x.get(),
                            },
                        );
                        return LRESULT(1);
                    }
                    if item.hwndItem == state.chrome.search_field
                        || (!state.chrome.find_field.is_invalid()
                            && item.hwndItem == state.chrome.find_field)
                    {
                        use windows::Win32::Graphics::Gdi::*;
                        let palette = state.theme.get().palette();
                        let scale = state.dpi_x.get() as f32 / 96.0;
                        shell::fill(item.hDC, &item.rcItem, palette.surface);
                        let brush = SelectObject(item.hDC, GetStockObject(DC_BRUSH));
                        let pen = SelectObject(item.hDC, GetStockObject(DC_PEN));
                        SetDCBrushColor(item.hDC, palette.background);
                        let focused = item.hwndItem == state.chrome.find_field
                            && windows::Win32::UI::Input::KeyboardAndMouse::GetFocus()
                                == state.chrome.find_input;
                        SetDCPenColor(
                            item.hDC,
                            if focused {
                                palette.accent
                            } else {
                                palette.border
                            },
                        );
                        let radius = (6.0 * scale).round() as i32;
                        let _ = RoundRect(
                            item.hDC,
                            item.rcItem.left,
                            item.rcItem.top,
                            item.rcItem.right,
                            item.rcItem.bottom,
                            radius,
                            radius,
                        );
                        SelectObject(item.hDC, brush);
                        SelectObject(item.hDC, pen);
                        shell::draw_icon(
                            item.hDC,
                            &RECT {
                                left: (7.0 * scale).round() as i32,
                                right: (23.0 * scale).round() as i32,
                                ..item.rcItem
                            },
                            shell::SEARCH_ICON,
                            palette.muted,
                            state.theme.get(),
                            state.dpi_y.get(),
                        );
                        return LRESULT(1);
                    }
                    if !state.chrome.find_case.is_invalid()
                        && [
                            state.chrome.find_case,
                            state.chrome.find_prev,
                            state.chrome.find_next,
                            state.chrome.find_close,
                        ]
                        .contains(&item.hwndItem)
                    {
                        use windows::Win32::Graphics::Gdi::*;
                        let palette = state.theme.get().palette();
                        let scale = state.dpi_x.get() as f32 / 96.0;
                        let pressed =
                            (item.itemState.0 & windows::Win32::UI::Controls::ODS_SELECTED.0) != 0;
                        let disabled =
                            (item.itemState.0 & windows::Win32::UI::Controls::ODS_DISABLED.0) != 0;
                        let focused =
                            (item.itemState.0 & windows::Win32::UI::Controls::ODS_FOCUS.0) != 0;
                        let active_toggle = item.hwndItem == state.chrome.find_case
                            && state.find.borrow().case_sensitive;
                        let bg = if active_toggle || pressed {
                            palette.selected
                        } else {
                            palette.surface
                        };
                        let border_color = if active_toggle {
                            palette.accent
                        } else if focused || pressed {
                            palette.border
                        } else {
                            palette.surface
                        };
                        shell::fill(item.hDC, &item.rcItem, palette.surface);
                        let brush = SelectObject(item.hDC, GetStockObject(DC_BRUSH));
                        let pen = SelectObject(item.hDC, GetStockObject(DC_PEN));
                        SetDCBrushColor(item.hDC, bg);
                        SetDCPenColor(item.hDC, border_color);
                        let radius = (4.0 * scale).round() as i32;
                        let _ = RoundRect(
                            item.hDC,
                            item.rcItem.left,
                            item.rcItem.top,
                            item.rcItem.right,
                            item.rcItem.bottom,
                            radius,
                            radius,
                        );
                        SelectObject(item.hDC, brush);
                        SelectObject(item.hDC, pen);
                        let fg = if disabled {
                            palette.muted
                        } else if active_toggle {
                            palette.accent
                        } else {
                            palette.foreground
                        };
                        if item.hwndItem == state.chrome.find_case {
                            let font = HFONT(
                                SendMessageW(item.hwndItem, WM_GETFONT, None, None).0 as *mut _,
                            );
                            let previous = SelectObject(item.hDC, font.into());
                            SetBkMode(item.hDC, TRANSPARENT);
                            SetTextColor(item.hDC, fg);
                            let mut bounds = item.rcItem;
                            let mut label: Vec<u16> = "Aa".encode_utf16().collect();
                            DrawTextW(
                                item.hDC,
                                &mut label,
                                &mut bounds,
                                DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
                            );
                            SelectObject(item.hDC, previous);
                        } else {
                            let cx = (item.rcItem.left + item.rcItem.right) / 2;
                            let cy = (item.rcItem.top + item.rcItem.bottom) / 2;
                            let half = (4.0 * scale).round() as i32;
                            let stroke = (1.5 * scale).round().max(1.0) as i32;
                            let glyph_pen = CreatePen(PS_SOLID, stroke, fg);
                            let old_pen = SelectObject(item.hDC, glyph_pen.into());
                            if item.hwndItem == state.chrome.find_prev {
                                let _ = MoveToEx(item.hDC, cx - half, cy + half / 2, None);
                                let _ = LineTo(item.hDC, cx, cy - half / 2);
                                let _ = LineTo(item.hDC, cx + half, cy + half / 2);
                            } else if item.hwndItem == state.chrome.find_next {
                                let _ = MoveToEx(item.hDC, cx - half, cy - half / 2, None);
                                let _ = LineTo(item.hDC, cx, cy + half / 2);
                                let _ = LineTo(item.hDC, cx + half, cy - half / 2);
                            } else {
                                let _ = MoveToEx(item.hDC, cx - half, cy - half, None);
                                let _ = LineTo(item.hDC, cx + half + 1, cy + half + 1);
                                let _ = MoveToEx(item.hDC, cx + half, cy - half, None);
                                let _ = LineTo(item.hDC, cx - half - 1, cy + half + 1);
                            }
                            SelectObject(item.hDC, old_pen);
                            let _ = DeleteObject(glyph_pen.into());
                        }
                        if focused {
                            let _ = DrawFocusRect(item.hDC, &item.rcItem);
                        }
                        return LRESULT(1);
                    }
                    if item.hwndItem == state.chrome.clear_search {
                        use windows::Win32::Graphics::Gdi::*;
                        shell::fill(
                            item.hDC,
                            &item.rcItem,
                            state.theme.get().palette().background,
                        );
                        let font =
                            HFONT(SendMessageW(item.hwndItem, WM_GETFONT, None, None).0 as *mut _);
                        let previous = SelectObject(item.hDC, font.into());
                        SetBkMode(item.hDC, TRANSPARENT);
                        SetTextColor(item.hDC, shell::rgb(220, 53, 69));
                        let mut bounds = item.rcItem;
                        let mut metrics = TEXTMETRICW::default();
                        let mut glyph = GLYPHMETRICS::default();
                        let transform = MAT2 {
                            eM11: FIXED { value: 1, fract: 0 },
                            eM22: FIXED { value: 1, fract: 0 },
                            ..Default::default()
                        };
                        // Center the visible X, not the font cell and its descent.
                        let alignment = if GetTextMetricsW(item.hDC, &mut metrics).as_bool()
                            && GetGlyphOutlineW(
                                item.hDC,
                                'X' as u32,
                                GGO_METRICS,
                                &mut glyph,
                                0,
                                None,
                                &transform,
                            ) != GDI_ERROR as u32
                        {
                            bounds.top += (bounds.bottom - bounds.top - glyph.gmBlackBoxY as i32)
                                / 2
                                - (metrics.tmAscent - glyph.gmptGlyphOrigin.y);
                            DT_TOP
                        } else {
                            DT_VCENTER
                        };
                        DrawTextW(
                            item.hDC,
                            &mut [b'X' as u16],
                            &mut bounds,
                            DT_SINGLELINE | DT_CENTER | alignment | DT_NOPREFIX,
                        );
                        SelectObject(item.hDC, previous);
                        if item.itemState.0 & windows::Win32::UI::Controls::ODS_FOCUS.0 != 0 {
                            let _ = DrawFocusRect(item.hDC, &item.rcItem);
                        }
                        return LRESULT(1);
                    }
                    if item.hwndItem == state.action_label {
                        match state.action_edit_text(state.action_label) {
                            Ok(text) => {
                                let font = windows::Win32::Graphics::Gdi::HFONT(
                                    SendMessageW(state.action_label, WM_GETFONT, None, None).0
                                        as *mut _,
                                );
                                let footer = if state.action_draft.borrow().is_none() {
                                    match state.footer_presentation() {
                                        Ok(footer) => Some(footer),
                                        Err(error) => {
                                            *state.error.borrow_mut() =
                                                Some(format!("native footer paint: {error}"));
                                            PostQuitMessage(1);
                                            return LRESULT(1);
                                        }
                                    }
                                } else {
                                    None
                                };
                                let counts_font = state
                                    .chrome
                                    .mono_font
                                    .borrow()
                                    .as_ref()
                                    .map_or(font, |font| font.0);
                                shell::draw_status(
                                    item,
                                    &text,
                                    font,
                                    counts_font,
                                    state.theme.get(),
                                    footer.as_ref(),
                                );
                            }
                            Err(error) => {
                                *state.error.borrow_mut() =
                                    Some(format!("native status paint: {error}"));
                                PostQuitMessage(1);
                            }
                        }
                        return LRESULT(1);
                    }
                }
                if message == WM_NOTIFY {
                    use windows::Win32::UI::Controls::*;
                    let header = &*(lparam.0 as *const NMHDR);
                    if header.code == NM_CUSTOMDRAW {
                        if header.hwndFrom == state.toolbar {
                            let position = state.change_position();
                            return LRESULT(shell::toolbar_draw(
                                &*(lparam.0 as *const NMCUSTOMDRAW),
                                shell::ToolbarDrawState {
                                    all: state.all_lines.get(),
                                    split: state.split.get(),
                                    ignore_whitespace: state.ignore_whitespace.get(),
                                    show_whitespace: state.show_whitespace.get(),
                                    reviewed: state.selected_is_reviewed(),
                                    open_note_count: state.review.open_note_count.get(),
                                    position: &position,
                                    live: state.live.is_some(),
                                    refresh_loading: state.refresh_loading.get(),
                                    refresh_spinner_phase: state.refresh_spinner_phase.get(),
                                    theme: state.theme.get(),
                                },
                            ));
                        }
                        if header.hwndFrom == state.tree {
                            let draw = &mut *(lparam.0 as *mut NMTVCUSTOMDRAW);
                            if draw.nmcd.dwDrawStage == CDDS_PREPAINT {
                                return LRESULT(CDRF_NOTIFYITEMDRAW as isize);
                            }
                            if draw.nmcd.dwDrawStage == CDDS_ITEMPREPAINT {
                                let selected = draw.nmcd.uItemState.contains(CDIS_SELECTED);
                                let palette = state.theme.get().palette();
                                let root = state.repository.is_some()
                                    && draw.nmcd.dwItemSpec as isize
                                        == SendMessageW(
                                            state.tree,
                                            windows::Win32::UI::Controls::TVM_GETNEXTITEM,
                                            Some(WPARAM(
                                                windows::Win32::UI::Controls::TVGN_ROOT as usize,
                                            )),
                                            None,
                                        )
                                        .0;
                                let reviewed = draw.nmcd.lItemlParam.0 >= 0
                                    && state.file_is_reviewed(draw.nmcd.lItemlParam.0 as usize);
                                draw.clrText = if !selected && !root && draw.nmcd.lItemlParam.0 < 0
                                {
                                    palette.muted
                                } else {
                                    palette.foreground
                                };
                                draw.clrTextBk = match (reviewed, selected) {
                                    (true, true) => palette.reviewed_selected,
                                    (true, false) => palette.reviewed_bg,
                                    (false, true) => palette.selected,
                                    (false, false) => palette.surface,
                                };
                                if draw.nmcd.lItemlParam.0 >= 0 {
                                    return LRESULT(
                                        (CDRF_DODEFAULT | CDRF_NOTIFYPOSTPAINT) as isize,
                                    );
                                }
                                return LRESULT(CDRF_DODEFAULT as isize);
                            }
                            if draw.nmcd.dwDrawStage == CDDS_ITEMPOSTPAINT
                                && draw.nmcd.lItemlParam.0 >= 0
                            {
                                let index = draw.nmcd.lItemlParam.0 as usize;
                                let file = state.files.borrow().get(index).cloned();
                                let reviewed = state.file_is_reviewed(index);
                                if let Some(file) = file {
                                    let status_font = state
                                        .chrome
                                        .mono_font
                                        .borrow()
                                        .as_ref()
                                        .map(|font| font.0)
                                        .or_else(|| {
                                            state.control_font.borrow().as_ref().map(|font| font.0)
                                        })
                                        .unwrap_or_default();
                                    let open_comments = state
                                        .review
                                        .file_open_counts
                                        .borrow()
                                        .get(&file.path)
                                        .copied()
                                        .unwrap_or(0);
                                    if let Err(error) = shell::draw_tree_file(
                                        draw,
                                        &file,
                                        reviewed,
                                        open_comments,
                                        status_font,
                                        state.theme.get(),
                                    ) {
                                        *state.error.borrow_mut() = Some(error.to_string());
                                        PostQuitMessage(1);
                                        return LRESULT(0);
                                    }
                                }
                                return LRESULT(CDRF_DODEFAULT as isize);
                            }
                        }
                    }
                }
                if message == RANGE_SCROLL_MESSAGE && hwnd == state.pane {
                    return match state.set_scroll(wparam.0 as i32) {
                        Ok(()) => LRESULT(0),
                        Err(error) => {
                            *state.error.borrow_mut() = Some(error.to_string());
                            PostQuitMessage(1);
                            LRESULT(error.code().0 as isize)
                        }
                    };
                }
                let result = match message {
                    WM_PAINT if hwnd == state.pane => state
                        .paint()
                        .and_then(|()| state.complete_pending_navigation()),
                    WM_SIZE if hwnd == state.pane => {
                        let _ = InvalidateRect(Some(state.pane), None, false);
                        Ok(())
                    }
                    WM_SIZE if hwnd != state.pane => {
                        state.record_normal_rect();
                        state.resize(hwnd)
                    }
                    WM_MOVE | WM_EXITSIZEMOVE if hwnd == state.frame => {
                        state.record_normal_rect();
                        Ok(())
                    }
                    WM_VSCROLL if hwnd == state.pane => state.scroll_command(wparam.0 as u16),
                    WM_MOUSEWHEEL => state.wheel((wparam.0 >> 16) as u16 as i16 as i32),
                    WM_LBUTTONDOWN if hwnd == state.pane => {
                        // A null previous focus is valid. Verify the new focus, not the old HWND.
                        let previous = SetFocus(Some(state.pane));
                        if GetFocus() == state.pane {
                            state.pointer(message, wparam, lparam)
                        } else {
                            Err(previous.err().unwrap_or_else(|| {
                                windows::core::Error::new(
                                    windows::core::HRESULT(0x80004005u32 as i32),
                                    "native pane did not receive keyboard focus",
                                )
                            }))
                        }
                    }
                    WM_MOUSEMOVE | WM_LBUTTONUP if hwnd == state.pane => {
                        state.pointer(message, wparam, lparam)
                    }
                    m if m == windows::Win32::UI::Controls::WM_MOUSELEAVE && hwnd == state.pane => {
                        if state.review.hovered_gutter.replace(None).is_some() {
                            let _ = InvalidateRect(Some(state.pane), None, false);
                        }
                        state.update_pane_tooltip(None);
                        Ok(())
                    }
                    WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP if hwnd == state.frame => {
                        state.sidebar_pointer(message, lparam)
                    }
                    WM_CAPTURECHANGED if hwnd == state.frame => {
                        state.dragging_sidebar.set(None);
                        Ok(())
                    }
                    WM_CAPTURECHANGED if hwnd == state.pane => {
                        state.anchor.set(None);
                        Ok(())
                    }
                    WM_COPY if hwnd == state.pane => state.copy_selection(),
                    WM_CONTEXTMENU if hwnd == state.pane => state.context_menu(lparam),
                    WM_CONTEXTMENU if hwnd == state.tree => state.tree_context_menu(lparam),
                    m if m == crate::picker::PICKER_SELECT_MESSAGE && hwnd == state.frame => {
                        state.select_source_index(wparam.0)
                    }
                    m if m == crate::dialogs::BLAME_COPY_MESSAGE && hwnd == state.frame => {
                        let raw = state
                            .blame_popup
                            .borrow()
                            .as_ref()
                            .map(crate::dialogs::BlameDialogPopup::raw_text)
                            .unwrap_or_default();
                        if !raw.is_empty() {
                            put_clipboard(state.frame, &raw).and_then(|()| {
                                state.set_action_status("Copied blame output to clipboard.")
                            })
                        } else {
                            Ok(())
                        }
                    }
                    m if m == INLINE_EDIT_SUBMIT_MSG && hwnd == state.frame => {
                        state.submit_inline_composer()
                    }
                    m if m == INLINE_EDIT_CANCEL_MSG && hwnd == state.frame => {
                        state.close_inline_composer()
                    }
                    WM_CHAR if hwnd == state.pane && wparam.0 == 3 => state.copy_selection(),
                    WM_CHAR if hwnd == state.pane && wparam.0 == 1 => state.select_all(),
                    WM_DPICHANGED if hwnd == state.frame => {
                        // SAFETY: WM_DPICHANGED supplies a RECT that remains valid during this synchronous callback.
                        let suggested = &*(lparam.0 as *const RECT);
                        let dpi_x = (wparam.0 & 0xffff) as u32;
                        let dpi_y = ((wparam.0 >> 16) & 0xffff) as u32;
                        if dpi_x == 0 || dpi_y == 0 {
                            Err(windows::core::Error::new(
                                windows::core::HRESULT(0x80070057u32 as i32),
                                "native DPI change supplied a zero scale",
                            ))
                        } else {
                            state.dpi_x.set(dpi_x);
                            state.dpi_y.set(dpi_y);
                            let cleanup = state
                                .control_font
                                .borrow()
                                .as_ref()
                                .map(|font| font.1.clone())
                                .ok_or_else(unavailable);
                            if let Err(error) =
                                cleanup.and_then(|cleanup| state.update_control_font(cleanup))
                            {
                                *state.error.borrow_mut() = Some(error.to_string());
                                PostQuitMessage(1);
                                return LRESULT(0);
                            }
                            SetWindowPos(
                                hwnd,
                                None,
                                suggested.left,
                                suggested.top,
                                suggested.right - suggested.left,
                                suggested.bottom - suggested.top,
                                SWP_NOZORDER | SWP_NOACTIVATE,
                            )
                            .and_then(|()| state.resize(hwnd))
                            .and_then(|()| InvalidateRect(Some(state.pane), None, false).ok())
                        }
                    }
                    WM_KEYDOWN if hwnd == state.pane => {
                        if wparam.0 as u16
                            == windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0
                            && state.find.borrow().open
                        {
                            return match state.close_find_bar() {
                                Ok(()) => LRESULT(0),
                                Err(error) => {
                                    *state.error.borrow_mut() = Some(error.to_string());
                                    PostQuitMessage(1);
                                    LRESULT(0)
                                }
                            };
                        }
                        if matches!(wparam.0 as u16, 0x09 | 0x0d | 0x20) {
                            return match state.fold_key(wparam.0 as u16) {
                                Ok(()) => LRESULT(0),
                                Err(error) => {
                                    *state.error.borrow_mut() = Some(error.to_string());
                                    PostQuitMessage(1);
                                    LRESULT(0)
                                }
                            };
                        }
                        if wparam.0 == 0x41 && GetKeyState(VK_CONTROL.0 as i32) < 0 {
                            return match state.select_all() {
                                Ok(()) => LRESULT(0),
                                Err(error) => {
                                    *state.error.borrow_mut() = Some(error.to_string());
                                    PostQuitMessage(1);
                                    LRESULT(0)
                                }
                            };
                        }
                        if wparam.0 == 0x43 && GetKeyState(VK_CONTROL.0 as i32) < 0 {
                            return match state.copy_selection() {
                                Ok(()) => LRESULT(0),
                                Err(error) => {
                                    *state.error.borrow_mut() = Some(error.to_string());
                                    PostQuitMessage(1);
                                    LRESULT(0)
                                }
                            };
                        }
                        if wparam.0 == 0x43
                            && GetKeyState(VK_CONTROL.0 as i32) >= 0
                            && GetKeyState(
                                windows::Win32::UI::Input::KeyboardAndMouse::VK_MENU.0 as i32,
                            ) >= 0
                        {
                            return match state.open_inline_composer_for_selection() {
                                Ok(()) => LRESULT(0),
                                Err(error) => {
                                    *state.error.borrow_mut() = Some(error.to_string());
                                    PostQuitMessage(1);
                                    LRESULT(0)
                                }
                            };
                        }
                        let command = match VIRTUAL_KEY(wparam.0 as u16) {
                            VK_UP => SB_LINEUP,
                            VK_DOWN => SB_LINEDOWN,
                            VK_PRIOR => SB_PAGEUP,
                            VK_NEXT => SB_PAGEDOWN,
                            VK_HOME => SB_TOP,
                            VK_END => SB_BOTTOM,
                            _ => return DefWindowProcW(hwnd, message, wparam, lparam),
                        };
                        state.scroll_command(command.0 as u16)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::HELP => {
                        let result = MessageBoxW(Some(state.frame),
                            w!("Ctrl+F  Find in file\nF3 / Shift+F3  Find next / previous match\nCtrl+P  Find file\nCtrl+C  Copy source\nCtrl+A  Select all source\nCtrl+\\  Unified / Split\nF7 / Shift+F7  Next / previous change\nAlt+Down / Alt+Up  Next / previous file\nAlt+Right / Alt+Left  Next / previous history source\nF5  Refresh\nCtrl+Shift+L  Light / dark theme\nCtrl+Shift+R  Reset window position\nEnter  Expand focused context\nEsc  Cancel / close find"),
                            w!("sd vdiff - Keyboard shortcuts"), MB_OK | MB_ICONINFORMATION);
                        if result.0 == 0 {
                            Err(windows::core::Error::from_thread())
                        } else {
                            Ok(())
                        }
                    }
                    WM_COMMAND if !state.source_command_enabled(wparam.0 & 0xffff) => Ok(()),
                    WM_COMMAND if wparam.0 & 0xffff == SPLIT_COMMAND => {
                        state.split.set(!state.split.get());
                        state.replace_presentation()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::MORE_NAVIGATION => {
                        use windows::Win32::Foundation::{
                            GetLastError, SetLastError, POINT, WIN32_ERROR,
                        };
                        use windows::Win32::Graphics::Gdi::ClientToScreen;
                        use windows::Win32::UI::Controls::TB_GETRECT;
                        (|| {
                            let mut rect = RECT::default();
                            if SendMessageW(
                                state.toolbar,
                                TB_GETRECT,
                                Some(WPARAM(shell::MORE_NAVIGATION)),
                                Some(LPARAM(&mut rect as *mut _ as isize)),
                            )
                            .0 == 0
                            {
                                Err(invalid_text(
                                    "native navigation overflow position unavailable",
                                ))
                            } else {
                                let mut position = POINT {
                                    x: rect.left,
                                    y: rect.bottom,
                                };
                                ClientToScreen(state.toolbar, &mut position).ok()?;
                                let menu = GetSubMenu(GetMenu(state.frame), 3);
                                SetLastError(WIN32_ERROR(0));
                                let command = TrackPopupMenu(
                                    menu,
                                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                                    position.x,
                                    position.y,
                                    None,
                                    state.frame,
                                    None,
                                )
                                .0;
                                if command == 0 && GetLastError().0 != 0 {
                                    return Err(windows::core::Error::from_thread());
                                }
                                if command != 0 {
                                    SendMessageW(
                                        state.frame,
                                        WM_COMMAND,
                                        Some(WPARAM(command as usize)),
                                        None,
                                    );
                                }
                                Ok(())
                            }
                        })()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::THEME => {
                        state.theme.set(if state.theme.get() == shell::Theme::Dark {
                            shell::Theme::Light
                        } else {
                            shell::Theme::Dark
                        });
                        state.apply_theme()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::RESET_POSITION => {
                        state.reset_window_position()
                    }
                    WM_COMMAND
                        if matches!(
                            wparam.0 & 0xffff,
                            shell::PREVIOUS_SOURCE | shell::NEXT_SOURCE
                        ) =>
                    {
                        state.navigate_source(wparam.0 & 0xffff == shell::NEXT_SOURCE)
                    }
                    WM_COMMAND if matches!(wparam.0 & 0xffff, shell::CHANGES | shell::ALL) => {
                        state.all_lines.set(wparam.0 & 0xffff == shell::ALL);
                        {
                            state.scroll_y.set(0);
                        }
                        state
                            .replace_presentation()
                            .and_then(|()| state.rebuild_file_tree())
                    }
                    WM_COMMAND if matches!(wparam.0 & 0xffff, shell::UNIFIED | shell::SPLIT) => {
                        state.split.set(wparam.0 & 0xffff == shell::SPLIT);
                        state.replace_presentation()
                    }
                    WM_COMMAND
                        if matches!(wparam.0 & 0xffff, shell::FIND | shell::SEARCH_FIELD) =>
                    {
                        let _ = SetFocus(Some(state.chrome.search));
                        Ok(())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_IN_FILE => state.open_find_bar(),
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_FIELD => {
                        if !state.chrome.find_input.is_invalid() {
                            let _ = SetFocus(Some(state.chrome.find_input));
                        }
                        Ok(())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_CLOSE => state.close_find_bar(),
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_CASE => state.toggle_find_case(),
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_NEXT => {
                        state.navigate_find(true)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_PREVIOUS => {
                        state.navigate_find(false)
                    }
                    WM_COMMAND
                        if wparam.0 & 0xffff == shell::FIND_INPUT
                            && (wparam.0 >> 16) as u32 == EN_CHANGE =>
                    {
                        state.on_find_query_changed()
                    }
                    WM_COMMAND
                        if wparam.0 & 0xffff == shell::FIND_INPUT
                            && matches!((wparam.0 >> 16) as u32, EN_SETFOCUS | EN_KILLFOCUS) =>
                    {
                        if !state.chrome.find_field.is_invalid() {
                            let _ = InvalidateRect(Some(state.chrome.find_field), None, false);
                        }
                        Ok(())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::IGNORE_WHITESPACE => {
                        state.toggle_ignore_whitespace()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::CLEAR_SEARCH => {
                        SetWindowTextW(state.chrome.search, w!("")).map(|()| {
                            let _ = SetFocus(Some(state.chrome.search));
                        })
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::SHOW_WHITESPACE => {
                        state.show_whitespace.set(!state.show_whitespace.get());
                        InvalidateRect(Some(state.pane), None, false)
                            .ok()
                            .and_then(|()| state.rebuild_file_tree())
                            .and_then(|()| state.publish_command_state())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::REVIEWED => state.toggle_reviewed(),
                    WM_COMMAND if wparam.0 & 0xffff == shell::REFRESH => {
                        state.start_refresh_spinner().and_then(|()| {
                            let result = state.publish_command_state().and_then(|()| {
                                if let Some(LiveBridge::Sources(runtime)) = state.live.as_ref() {
                                    runtime
                                        .commands
                                        .send(SourceLiveCommand::Refresh)
                                        .map_err(|e| invalid_text(e.to_string()))
                                } else {
                                    Ok(())
                                }
                            });
                            if result.is_err() {
                                let _ = state.stop_refresh_spinner();
                            }
                            result
                        })
                    }
                    WM_COMMAND
                        if wparam.0 & 0xffff == shell::SEARCH
                            && (wparam.0 >> 16) as u32 == EN_CHANGE =>
                    {
                        state
                            .layout_search_actions()
                            .and_then(|()| state.rebuild_file_tree())
                            .and_then(|()| state.publish_command_state())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == PREVIOUS_FILE_COMMAND => {
                        state.navigate_file(false)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == NEXT_FILE_COMMAND => {
                        state.navigate_file(true)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == PREVIOUS_CHANGE_COMMAND => {
                        state.navigate_change(false)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == NEXT_CHANGE_COMMAND => {
                        state.navigate_change(true)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == COPY_COMMAND => state.copy_selection(),
                    WM_COMMAND if wparam.0 & 0xffff == SELECT_ALL_COMMAND => state.select_all(),
                    WM_COMMAND if wparam.0 & 0xffff == ADD_COMMENT_COMMAND => {
                        state.open_inline_composer_for_selection()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == REVERT_CHUNK_COMMAND => {
                        state.revert_chunk_at_context_row()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == BLAME_OLD_COMMAND => state
                        .open_blame_drawer(soda_ui_contract::NativeContextAction::Blame {
                            old: true,
                        }),
                    WM_COMMAND if wparam.0 & 0xffff == BLAME_NEW_COMMAND => state
                        .open_blame_drawer(soda_ui_contract::NativeContextAction::Blame {
                            old: false,
                        }),
                    WM_COMMAND if wparam.0 & 0xffff == COPY_ALL_NOTES_COMMAND => {
                        state.send_review(soda_ui_contract::NativeContextAction::CopyAllNotes)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == CLOSE_REVIEW_COMMAND => {
                        state.close_blame_drawer()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == HISTORY_SOURCE_CONTROL => {
                        state.open_source_picker()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == ASSIGN_FILE_COMMAND => {
                        state.open_file_action(NativeActionPrompt::Assign)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == REVERT_FILE_COMMAND => {
                        state.open_file_action(NativeActionPrompt::Revert)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == ASSIGN_LINE_COMMAND => {
                        state.open_file_action(NativeActionPrompt::AssignLine)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == REVERT_CL_COMMAND => {
                        state.open_file_action(NativeActionPrompt::RevertChangelist)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == SUBMIT_CL_COMMAND => {
                        state.open_file_action(NativeActionPrompt::SubmitChangelist)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == RESOLVE_FILE_COMMAND => {
                        state.open_file_action(NativeActionPrompt::ResolveFile)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == RESOLVE_CHUNK_COMMAND => {
                        state.open_file_action(NativeActionPrompt::ResolveChunk)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == CONTINUE_MERGE_COMMAND => {
                        state.run_merge_transaction_command(true)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == ABORT_MERGE_COMMAND => {
                        state.run_merge_transaction_command(false)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == STAGE_OURS_COMMAND => {
                        state.stage_merge_pick(soda_ui_contract::NativeStagedPick::Ours)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == STAGE_THEIRS_COMMAND => {
                        state.stage_merge_pick(soda_ui_contract::NativeStagedPick::Theirs)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == STAGE_BASE_COMMAND => {
                        state.stage_merge_pick(soda_ui_contract::NativeStagedPick::Base)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == STAGE_BOTH_OURS_FIRST_COMMAND => {
                        state.stage_merge_pick(soda_ui_contract::NativeStagedPick::BothOursFirst)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == STAGE_BOTH_THEIRS_FIRST_COMMAND => {
                        state.stage_merge_pick(soda_ui_contract::NativeStagedPick::BothTheirsFirst)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == EDIT_RESULT_COMMAND => {
                        state.toggle_manual_merge_edit()
                    }
                    WM_COMMAND
                        if wparam.0 & 0xffff == MERGE_PREVIEW_CONTROL
                            && (wparam.0 >> 16) as u32 == EN_CHANGE =>
                    {
                        if !state.suppress_merge_preview_change.get() {
                            if let Some(draft) = state.conflict_draft.borrow_mut().as_mut() {
                                draft.mark_editor_modified();
                            }
                            state.sync_stage_button_state();
                        }
                        Ok(())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == UNDO_STAGED_COMMAND => {
                        state.undo_merge_draft()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == DISCARD_STAGED_COMMAND => {
                        state.discard_merge_draft()
                    }
                    WM_COMMAND
                        if matches!(
                            wparam.0 & 0xffff,
                            MERGE_REFERENCE_CONTROL | MERGE_CHUNK_CONTROL
                        ) && (wparam.0 >> 16) as u32 == CBN_SELCHANGE =>
                    {
                        state.update_merge_preview()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == APPLY_ACTION_COMMAND => {
                        state.apply_file_action()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == CANCEL_ACTION_COMMAND => {
                        state.close_action_input().map(|_| ())
                    }
                    WM_NOTIFY => {
                        let header = &*(lparam.0 as *const NMHDR);
                        if header.hwndFrom == state.tree
                            && header.code == windows::Win32::UI::Controls::NM_RCLICK
                        {
                            let pos = GetMessagePos();
                            state.tree_context_menu(LPARAM(pos as isize))
                        } else if (header.hwndFrom == state.toolbar
                            && header.code == windows::Win32::UI::Controls::TBN_GETINFOTIPW)
                            || (header.code == windows::Win32::UI::Controls::TTN_GETDISPINFOW
                                && state
                                    .control_tooltips
                                    .borrow()
                                    .as_ref()
                                    .is_some_and(|tips| header.hwndFrom == tips.window.0))
                        {
                            state.describe_tooltip(lparam)
                        } else if header.hwndFrom == state.tree && header.code == TVN_SELCHANGEDW {
                            let notification = &*(lparam.0 as *const NMTREEVIEWW);
                            if notification.itemNew.lParam.0 < 0 {
                                return LRESULT(0);
                            }
                            let index = notification.itemNew.lParam.0 as usize;
                            let applying = state.applying_adopt.get();
                            let (active, incoming) = {
                                let identities = state.live_identities.borrow();
                                (
                                    live_identity_label(state.live_active.borrow().as_ref()),
                                    live_identity_at(&identities, index),
                                )
                            };
                            let same = state.live_same_presented_file(state.selected.get(), index);
                            let decision = if applying {
                                "suppressed"
                            } else if same {
                                "same"
                            } else {
                                "select"
                            };
                            let detail = format!(
                                " active={active} incoming={incoming} index={index} applying_adopt={applying} decision={decision}"
                            );
                            if let Err(error) = emit_live_observe(
                                &state.diagnostic,
                                LiveObserve {
                                    stage: "tvn-select",
                                    hwnd: state.pane,
                                    command_id: None,
                                    generation: state.live_generation.get(),
                                    presentation: state.presentation.get(),
                                    document_chars: 0,
                                    split: state.split.get(),
                                    scroll_y: state.scroll_y.get(),
                                    range: None,
                                    dest_start: None,
                                    detail: Some(&detail),
                                },
                            ) {
                                Err(error)
                            } else if applying {
                                Ok(())
                            } else if same {
                                state.selected.set(index);
                                Ok(())
                            } else if !state.confirm_discard_dirty_conflict_draft("Switch file") {
                                let current = state.selected.get();
                                if let Some(item) = state
                                    .tree_items
                                    .borrow()
                                    .get(current)
                                    .copied()
                                    .filter(|item| item.0 != 0)
                                {
                                    use windows::Win32::UI::Controls::{
                                        TVGN_CARET, TVM_SELECTITEM,
                                    };
                                    let prev_applying = state.applying_adopt.replace(true);
                                    SendMessageW(
                                        state.tree,
                                        TVM_SELECTITEM,
                                        Some(WPARAM(TVGN_CARET as usize)),
                                        Some(LPARAM(item.0)),
                                    );
                                    state.applying_adopt.set(prev_applying);
                                }
                                Ok(())
                            } else {
                                state.selected.set(index);
                                state.scroll_y.set(0);
                                state.request_live_select(index)
                            }
                        } else {
                            Ok(())
                        }
                    }
                    WM_CLOSE if hwnd != state.pane => {
                        if state.has_dirty_conflict_draft()
                            && !state.confirm_discard_dirty_conflict_draft("Close viewer")
                        {
                            return LRESULT(0);
                        }
                        if let Some(placement) =
                            capture_window_placement(state.frame, state.last_normal_rect.get())
                        {
                            state.persist_placement(placement);
                        }
                        if let Some(popup) = state.action_popup.borrow_mut().take() {
                            popup.destroy();
                        }
                        if let Some(popup) = state.blame_popup.borrow_mut().take() {
                            popup.destroy();
                        }
                        state.layouts.replace(Rc::default());
                        state.target.borrow_mut().take();
                        DestroyWindow(hwnd)
                    }
                    WM_DESTROY if hwnd != state.pane => {
                        PostQuitMessage(0);
                        Ok(())
                    }
                    _ => return DefWindowProcW(hwnd, message, wparam, lparam),
                };
                if let Err(error) = result {
                    *state.error.borrow_mut() =
                        Some(format!("native message {message:#x} on {hwnd:?}: {error}"));
                    PostQuitMessage(1);
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
    }));
    match outcome {
        Ok(result) => result,
        Err(_) => {
            // SAFETY: Callback runs on the viewer UI thread; quit cleanly on panic.
            unsafe {
                PostQuitMessage(1);
            }
            LRESULT(0)
        }
    }
}

pub fn run(
    files: Vec<TextFile>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
) -> Result<(), String> {
    run_configured(
        "sd vdiff — captured review",
        files,
        on_ready,
        diagnostic,
        None,
        None,
        None,
    )
}

pub fn run_with_placement(
    files: Vec<TextFile>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    placement: WindowPlacementPersistence,
) -> Result<(), String> {
    run_configured(
        "sd vdiff — captured review",
        files,
        on_ready,
        diagnostic,
        None,
        None,
        Some(placement),
    )
}

pub fn run_captured(
    files: Vec<TextFile>,
    identities: Vec<(String, String)>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
) -> Result<(), String> {
    run_captured_inner(files, identities, on_ready, diagnostic, None)
}

pub fn run_captured_with_placement(
    files: Vec<TextFile>,
    identities: Vec<(String, String)>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    placement: Option<WindowPlacementPersistence>,
) -> Result<(), String> {
    run_captured_inner(files, identities, on_ready, diagnostic, placement)
}

fn run_captured_inner(
    files: Vec<TextFile>,
    identities: Vec<(String, String)>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    placement: Option<WindowPlacementPersistence>,
) -> Result<(), String> {
    if files.len() != identities.len() {
        return Err("captured viewer identities do not match the file inventory".to_owned());
    }
    run_configured(
        "sd vdiff — captured review",
        shell::FileInventory {
            files,
            identities,
            repository: None,
        },
        on_ready,
        diagnostic,
        None,
        None,
        placement,
    )
}

pub fn run_live(
    files: Vec<TextFile>,
    generation: u64,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: LiveRuntime,
) -> Result<(), String> {
    if generation == 0 {
        return Err("live viewer requires a generation-bound snapshot".to_owned());
    }
    run_configured(
        "sd vdiff",
        files,
        on_ready,
        diagnostic,
        Some(LiveBridge::Legacy(live)),
        None,
        None,
    )
}

pub fn run_live_supervised(
    files: Vec<TextFile>,
    generation: u64,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: LiveRuntime,
    worker: &JoinHandle<Result<(), String>>,
) -> Result<(), String> {
    if generation == 0 {
        return Err("live viewer requires a generation-bound snapshot".to_owned());
    }
    run_configured(
        "sd vdiff",
        files,
        on_ready,
        diagnostic,
        Some(LiveBridge::Legacy(live)),
        Some(worker),
        None,
    )
}

pub fn run_live_sources(
    files: Vec<TextFile>,
    generation: u64,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: SourceRuntime,
) -> Result<(), String> {
    if generation == 0 {
        return Err("live viewer requires a generation-bound snapshot".to_owned());
    }
    run_configured(
        "sd vdiff",
        files,
        on_ready,
        diagnostic,
        Some(LiveBridge::Sources(live)),
        None,
        None,
    )
}

#[derive(Default)]
pub struct LiveWindowOptions {
    pub repository: Option<std::path::PathBuf>,
    pub placement: Option<WindowPlacementPersistence>,
}

/// Run a live view with the provider's verified repository path.
pub fn run_live_sources_with_repository(
    files: Vec<TextFile>,
    generation: u64,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: SourceRuntime,
    worker: Option<&JoinHandle<Result<(), String>>>,
    repository: Option<std::path::PathBuf>,
) -> Result<(), String> {
    run_live_sources_with_options(
        files,
        generation,
        on_ready,
        diagnostic,
        live,
        worker,
        LiveWindowOptions {
            repository,
            placement: None,
        },
    )
}

/// Run a live view with verified repository metadata and optional window placement persistence.
pub fn run_live_sources_with_options(
    files: Vec<TextFile>,
    generation: u64,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: SourceRuntime,
    worker: Option<&JoinHandle<Result<(), String>>>,
    options: LiveWindowOptions,
) -> Result<(), String> {
    if generation == 0 {
        return Err("live viewer requires a generation-bound snapshot".to_owned());
    }
    let title = options.repository.as_ref().map_or_else(
        || "sd vdiff".to_owned(),
        |path| format!("sd vdiff  |  {}", path.display()),
    );
    run_configured(
        &title,
        shell::FileInventory {
            files,
            identities: Vec::new(),
            repository: options.repository,
        },
        on_ready,
        diagnostic,
        Some(LiveBridge::Sources(live)),
        worker,
        options.placement,
    )
}

pub fn run_live_sources_supervised(
    files: Vec<TextFile>,
    generation: u64,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: SourceRuntime,
    worker: &JoinHandle<Result<(), String>>,
) -> Result<(), String> {
    if generation == 0 {
        return Err("live viewer requires a generation-bound snapshot".to_owned());
    }
    run_configured(
        "sd vdiff",
        files,
        on_ready,
        diagnostic,
        Some(LiveBridge::Sources(live)),
        Some(worker),
        None,
    )
}

struct RunSession<'a> {
    title: &'a str,
    live: Option<LiveBridge>,
    worker: Option<&'a JoinHandle<Result<(), String>>>,
    placement: Option<WindowPlacementPersistence>,
}

fn run_configured(
    title: &str,
    files: impl Into<shell::FileInventory>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: Option<LiveBridge>,
    worker: Option<&JoinHandle<Result<(), String>>>,
    placement: Option<WindowPlacementPersistence>,
) -> Result<(), String> {
    let cleanup = Rc::new(RefCell::new(None));
    let session = RunSession {
        title,
        live,
        worker,
        placement,
    };
    let result = run_inner(session, files.into(), on_ready, diagnostic, cleanup.clone())
        .map_err(|error| error.to_string());
    let cleanup_error = cleanup.borrow_mut().take();
    match (result, cleanup_error) {
        (result, None) => result,
        (Ok(()), Some(error)) => Err(error),
        (Err(error), Some(cleanup)) => Err(format!("{error}; {cleanup}")),
    }
}

fn run_inner(
    session: RunSession<'_>,
    inventory: shell::FileInventory,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    cleanup: Rc<RefCell<Option<String>>>,
) -> windows::core::Result<()> {
    let RunSession {
        title,
        live,
        worker,
        placement,
    } = session;
    // SAFETY: This scope owns the STA, class definitions, frame, child handles and boxed State. Their destruction order keeps callback userdata valid.
    unsafe {
        let shell::FileInventory {
            files,
            identities: captured_identities,
            repository,
        } = inventory;
        let (initial_placement, placement_saver) = match placement {
            Some(persistence) => (persistence.initial, Some(persistence.on_save)),
            None => (None, None),
        };
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TREEVIEW_CLASSES | ICC_BAR_CLASSES,
        })
        .ok()?;
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let application_icon = ApplicationIcon(shell::application_icon()?, cleanup.clone());
        let mut classes = Classes(instance, Vec::new(), cleanup.clone());
        for name in [w!("SodaNativeReview"), w!("SodaNativeDiffPane")] {
            if RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hIcon: application_icon.0,
                hInstance: instance,
                lpszClassName: name,
                ..Default::default()
            }) == 0
            {
                return Err(windows::core::Error::from_thread());
            }
            classes.1.push(name);
        }
        let title_wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        let resolved_saved = initial_placement.map(|saved| match nearest_work_area(saved) {
            Some(work_area) => resolve_saved_placement(saved, work_area),
            None => saved,
        });
        // Fit the initial frame inside the primary work area so displays narrower than 1361x944
        // (for example 1024x768 headless CI runners) do not clip the right edge off-screen.
        let (
            initial_x,
            initial_y,
            initial_width,
            initial_height,
            initial_show,
            initial_normal_rect,
        ) = if let Some(saved) = resolved_saved {
            (
                saved.x,
                saved.y,
                saved.width,
                saved.height,
                if saved.maximized {
                    SW_SHOWMAXIMIZED
                } else {
                    SW_SHOW
                },
                Some(RECT {
                    left: saved.x,
                    top: saved.y,
                    right: saved.x.saturating_add(saved.width),
                    bottom: saved.y.saturating_add(saved.height),
                }),
            )
        } else if let Some(work_area) = primary_work_area() {
            let max_width = work_area.width().max(1);
            let max_height = work_area.height().max(1);
            let width = DEFAULT_FRAME_WIDTH.min(max_width);
            let height = DEFAULT_FRAME_HEIGHT.min(max_height);
            if width < DEFAULT_FRAME_WIDTH || height < DEFAULT_FRAME_HEIGHT {
                (work_area.left, work_area.top, width, height, SW_SHOW, None)
            } else {
                (CW_USEDEFAULT, CW_USEDEFAULT, width, height, SW_SHOW, None)
            }
        } else {
            (
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                DEFAULT_FRAME_WIDTH,
                DEFAULT_FRAME_HEIGHT,
                SW_SHOW,
                None,
            )
        };
        let frame = Frame(
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("SodaNativeReview"),
                PCWSTR(title_wide.as_ptr()),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                initial_x,
                initial_y,
                initial_width,
                initial_height,
                None,
                None,
                Some(instance),
                None,
            )?,
            cleanup.clone(),
        );
        let tree = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            WC_TREEVIEWW,
            w!("Files"),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | WINDOW_STYLE(
                    windows::Win32::UI::Controls::TVS_HASBUTTONS
                        | windows::Win32::UI::Controls::TVS_LINESATROOT
                        | windows::Win32::UI::Controls::TVS_SHOWSELALWAYS
                        | windows::Win32::UI::Controls::TVS_FULLROWSELECT,
                ),
            0,
            0,
            0,
            0,
            Some(frame.0),
            None,
            Some(instance),
            None,
        )?;
        let toolbar = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            TOOLBARCLASSNAMEW,
            w!("Review"),
            WS_CHILD
                | WS_VISIBLE
                | WINDOW_STYLE(
                    (windows::Win32::UI::Controls::CCS_NORESIZE
                        | windows::Win32::UI::Controls::CCS_NOPARENTALIGN
                        | windows::Win32::UI::Controls::CCS_NODIVIDER) as u32
                        | windows::Win32::UI::Controls::TBSTYLE_FLAT
                        | windows::Win32::UI::Controls::TBSTYLE_TOOLTIPS
                        | windows::Win32::UI::Controls::TBSTYLE_LIST,
                ),
            0,
            0,
            0,
            0,
            Some(frame.0),
            None,
            Some(instance),
            None,
        )?;
        let source_combo = if matches!(&live, Some(LiveBridge::Sources(_))) {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("BUTTON"),
                w!("Working set"),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
                    | WINDOW_STYLE(windows::Win32::UI::WindowsAndMessaging::BS_OWNERDRAW as u32),
                0,
                0,
                0,
                0,
                Some(frame.0),
                Some(HMENU(HISTORY_SOURCE_CONTROL as *mut c_void)),
                Some(instance),
                None,
            )?
        } else {
            HWND::default()
        };
        let source_picker_popup = if matches!(&live, Some(LiveBridge::Sources(_))) {
            Some(crate::picker::SourcePickerPopup::create(frame.0)?)
        } else {
            None
        };
        let action_popup = Some(crate::dialogs::ActionDialogPopup::create(frame.0)?);
        let blame_popup = Some(crate::dialogs::BlameDialogPopup::create(frame.0)?);
        let pane = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("SodaNativeDiffPane"),
            w!("Diff"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL,
            0,
            0,
            0,
            0,
            Some(frame.0),
            None,
            Some(instance),
            None,
        )?;
        let menu = CreateMenu()?;
        let mut chrome = shell::Chrome::create(frame.0, instance, live.is_some())?;
        let action_label = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("Loading..."),
            // Paint one native row. The accessible control and tooltip retain the full text.
            WS_CHILD | STATUS_STYLE,
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(ACTION_STATUS_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let action_input = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(ACTION_INPUT_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let action_line = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(ACTION_LINE_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let merge_combo = |control| {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("ComboBox"),
                PCWSTR::null(),
                WS_CHILD | WS_TABSTOP | WINDOW_STYLE((CBS_DROPDOWNLIST | CBS_HASSTRINGS) as u32),
                0,
                0,
                0,
                0,
                Some(frame.0),
                Some(HMENU(control as *mut c_void)),
                Some(instance),
                None,
            )
        };
        let merge_reference = merge_combo(MERGE_REFERENCE_CONTROL)?;
        let merge_chunk = merge_combo(MERGE_CHUNK_CONTROL)?;
        let create_merge_readonly_edit = |control: usize| {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("EDIT"),
                PCWSTR::null(),
                WS_CHILD
                    | WS_TABSTOP
                    | WS_BORDER
                    | WS_VSCROLL
                    | WS_HSCROLL
                    | WINDOW_STYLE(
                        (ES_MULTILINE | ES_READONLY | ES_AUTOHSCROLL | ES_AUTOVSCROLL) as u32,
                    ),
                0,
                0,
                0,
                0,
                Some(frame.0),
                Some(HMENU(control as *mut c_void)),
                Some(instance),
                None,
            )
        };
        let create_stage_button = |label: PCWSTR, command: usize| {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("BUTTON"),
                label,
                WS_CHILD | WS_TABSTOP,
                0,
                0,
                0,
                0,
                Some(frame.0),
                Some(HMENU(command as *mut c_void)),
                Some(instance),
                None,
            )
        };
        let merge_stage_buttons = [
            create_stage_button(w!("Stage Ours"), STAGE_OURS_COMMAND)?,
            create_stage_button(w!("Stage Theirs"), STAGE_THEIRS_COMMAND)?,
            create_stage_button(w!("Stage Base"), STAGE_BASE_COMMAND)?,
            create_stage_button(w!("Both: Ours+Theirs"), STAGE_BOTH_OURS_FIRST_COMMAND)?,
            create_stage_button(w!("Both: Theirs+Ours"), STAGE_BOTH_THEIRS_FIRST_COMMAND)?,
            create_stage_button(w!("Edit Result"), EDIT_RESULT_COMMAND)?,
            create_stage_button(w!("Undo Draft"), UNDO_STAGED_COMMAND)?,
            create_stage_button(w!("Discard Draft"), DISCARD_STAGED_COMMAND)?,
        ];
        let merge_panes = [
            create_merge_readonly_edit(MERGE_PANE_OURS_CONTROL)?,
            create_merge_readonly_edit(MERGE_PANE_BASE_CONTROL)?,
            create_merge_readonly_edit(MERGE_PANE_THEIRS_CONTROL)?,
        ];
        let merge_preview = create_merge_readonly_edit(MERGE_PREVIEW_CONTROL)?;
        let action_apply = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("BUTTON"),
            w!("Apply action"),
            WS_CHILD | WS_TABSTOP,
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(APPLY_ACTION_COMMAND as *mut c_void)),
            Some(instance),
            None,
        )?;
        let action_cancel = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("BUTTON"),
            w!("Cancel action"),
            WS_CHILD | WS_TABSTOP,
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(CANCEL_ACTION_COMMAND as *mut c_void)),
            Some(instance),
            None,
        )?;
        let blame_text = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | WS_TABSTOP
                | WS_BORDER
                | WS_VSCROLL
                | WS_HSCROLL
                | WINDOW_STYLE(
                    (ES_MULTILINE | ES_READONLY | ES_AUTOHSCROLL | ES_AUTOVSCROLL) as u32,
                ),
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(REVIEW_TEXT_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let blame_close = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("BUTTON"),
            w!("Close"),
            WS_CHILD | WS_TABSTOP,
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(CLOSE_REVIEW_COMMAND as *mut c_void)),
            Some(instance),
            None,
        )?;
        let inline_edit = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | WS_TABSTOP
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32),
            0,
            0,
            0,
            0,
            Some(pane),
            Some(HMENU(INLINE_EDIT_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let inline_edit_prev_proc = SetWindowLongPtrW(
            inline_edit,
            GWLP_WNDPROC,
            inline_edit_subclass_proc as *const () as isize,
        );
        SetWindowLongPtrW(inline_edit, GWLP_USERDATA, frame.0 .0 as isize);
        let (review_reply, review_results) = mpsc::channel();
        let review = ReviewPanel {
            blame_open: Cell::new(false),
            owner: RefCell::new(None),
            in_flight: Cell::new(false),
            reply: review_reply,
            results: RefCell::new(review_results),
            blame_text,
            blame_close,
            inline_threads: RefCell::new(Vec::new()),
            open_note_count: Cell::new(0),
            file_open_counts: RefCell::new(std::collections::HashMap::new()),
            inline_revision: Cell::new(0),
            composer: RefCell::new(None),
            inline_edit,
            inline_edit_prev_proc: Cell::new(inline_edit_prev_proc),
            inline_edit_rect_doc: Cell::new(None),
            inline_hits: RefCell::new(Vec::new()),
            hovered_gutter: Cell::new(None),
        };
        let mut detached_menu = Menu(Some(menu), cleanup.clone());
        shell::menus(menu, &mut chrome, cleanup.clone())?;
        SetMenu(frame.0, Some(menu))?;
        detached_menu.0.take();
        shell::populate_toolbar(toolbar, live.is_none())?;
        let tree_items = Vec::new();
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let format = write.CreateTextFormat(
            w!("Consolas"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            // Reference .dtbl uses a 12px monospace source font.
            12.0,
            w!("en-US"),
        )?;
        let dpi = GetDpiForWindow(pane);
        if dpi == 0 {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                "native pane DPI query returned zero",
            ));
        }
        let live_generation = live.as_ref().map(LiveBridge::generation).unwrap_or(0);
        let (live_active, live_identities) = match live.as_ref() {
            Some(runtime) => {
                let file_identities = runtime.file_identities();
                if file_identities.len() != files.len() {
                    return Err(invalid_text(format!(
                        "soda: live native vdiff adopt file identities ({}) do not match files ({}).",
                        file_identities.len(),
                        files.len(),
                    )));
                }
                (runtime.active_file_identity(), file_identities)
            }
            None => (None, Vec::new()),
        };
        let (live_source_identity, live_binding_revision, live_inventory_revision) =
            match live.as_ref() {
                Some(LiveBridge::Sources(runtime)) => (
                    runtime.source_identity.clone(),
                    runtime.binding_revision,
                    runtime.inventory_revision,
                ),
                _ => (SourceIdentity::Unspecified, 0, 0),
            };
        let (action_reply, action_results) = mpsc::channel();

        let state = Box::new(State {
            frame: frame.0,
            repository,
            files: RefCell::new(files),
            selected: Cell::new(0),
            selected_change: Cell::new(None),
            split: Cell::new(false),
            tree,
            tree_items: RefCell::new(tree_items),
            tree_rows: RefCell::new(Vec::new()),
            file_navigation: RefCell::new(Vec::new()),
            toolbar,
            control_tooltips: RefCell::new(None),
            pane_tooltip_text: RefCell::new(None),
            chrome,
            all_lines: Cell::new(false),
            ignore_whitespace: Cell::new(false),
            show_whitespace: Cell::new(false),
            find: RefCell::new(crate::find_in_file::FindState::default()),
            suppress_find_input_change: Cell::new(false),
            reviewed: RefCell::new(crate::reviewed::ReviewedTracker::default()),
            original_rows: RefCell::new(Vec::new()),

            pending_focus: RefCell::new(None),
            status_footprint: RefCell::new(None),

            theme: Cell::new(shell::Theme::Dark),
            control_font: RefCell::new(None),
            pane,
            write,
            format,
            draw: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
            target: RefCell::new(None),
            #[cfg(test)]
            test_render_target: RefCell::new(None),
            reported_live_presentation: Cell::new(None),
            recreating: Cell::new(false),
            diagnostic: Rc::new(diagnostic),
            #[cfg(test)]
            resize_fault: Cell::new(None),
            #[cfg(test)]
            end_draw_fault: Cell::new(None),
            error: RefCell::new(None),
            presentation: Cell::new(1),
            layouts: RefCell::new(Rc::default()),
            measured_paint: RefCell::new(None),
            render_work: Cell::new(RenderWork::default()),
            folds: RefCell::new(FoldState::default()),
            fold_bounds: RefCell::new(Vec::new()),
            focused_fold: Cell::new(None),
            overview: RefCell::new(Overview::default()),
            anchor: Cell::new(None),
            active_side: Cell::new(true),
            sidebar_dips: Cell::new(None),
            autofit_sidebar_dips: Cell::new(None),
            last_change_position: RefCell::new("0 of 0".to_owned()),
            dragging_sidebar: Cell::new(None),
            visible: Arc::new(Mutex::new(VisibleSnapshot::default())),
            scroll_y: Cell::new(0),
            content_height: Cell::new(0),
            page_height: Cell::new(0),
            line_height: Cell::new(0),
            wheel_delta: Cell::new(0),
            dpi_x: Cell::new(dpi),
            dpi_y: Cell::new(dpi),
            live,
            source_combo,
            source_bindings: RefCell::new(Vec::new()),
            source_entries: RefCell::new(Vec::new()),
            source_labels: RefCell::new(Vec::new()),
            source_selected_index: Cell::new(0),
            source_picker_popup: RefCell::new(source_picker_popup),
            action_popup: RefCell::new(action_popup),
            blame_popup: RefCell::new(blame_popup),
            context_menu_row: Cell::new(None),
            live_source_identity: RefCell::new(live_source_identity),
            live_binding_revision: Cell::new(live_binding_revision),
            live_inventory_revision: Cell::new(live_inventory_revision),
            live_generation: Cell::new(live_generation),
            live_active: RefCell::new(live_active),
            live_identities: RefCell::new(if live_identities.is_empty() {
                captured_identities
            } else {
                live_identities
            }),
            live_loading: Cell::new(false),
            refresh_loading: Cell::new(false),
            refresh_spinner_phase: Cell::new(0),
            live_confirmed: RefCell::new(None),
            applying_adopt: Cell::new(false),
            pending_navigation: RefCell::new(None),
            pending_first_change: Cell::new(true),
            pending_change_edge: RefCell::new(None),
            frame_title: title.to_owned(),
            action_reply,
            action_results: RefCell::new(action_results),
            action_context: RefCell::new(None),
            action_open_owner: RefCell::new(None),
            action_in_flight: Cell::new(false),
            action_prompt: Cell::new(NativeActionPrompt::Assign),
            action_draft: RefCell::new(None),
            action_input,
            action_line,
            action_label,
            action_status_message: RefCell::new(None),
            live_source_error: RefCell::new(None),
            action_apply,
            action_cancel,
            live_merge_files: RefCell::new(None),
            live_merge_transaction: RefCell::new(None),
            live_actions_enabled: Cell::new(false),
            merge_reference,
            merge_chunk,
            merge_stage_buttons,
            merge_panes,
            merge_preview,
            suppress_merge_preview_change: Cell::new(false),
            conflict_draft: RefCell::new(None),
            review,
            last_normal_rect: Cell::new(initial_normal_rect),
            placement_saver,
        });
        let pointer = &*state as *const State as isize;
        SetWindowLongPtrW(frame.0, GWLP_USERDATA, pointer);
        SetWindowLongPtrW(pane, GWLP_USERDATA, pointer);
        state.install_find_input_subclass();
        let outcome = (|| -> Result<(), String> {
            state
                .install_tooltips(cleanup.clone())
                .map_err(|error| error.to_string())?;
            state
                .update_control_font(cleanup.clone())
                .map_err(|error| error.to_string())?;
            state
                .rebuild_file_tree()
                .map_err(|error| error.to_string())?;
            state.apply_theme().map_err(|error| error.to_string())?;
            if let Some(LiveBridge::Sources(runtime)) = state.live.as_ref() {
                state.applying_adopt.set(true);
                let synced = state.sync_source_combo(&SourceViewerAdopt {
                    actions_enabled: false,
                    navigation_row: None,
                    merge_files: Vec::new(),
                    merge_transaction: None,
                    inline_notes: Default::default(),
                    adopt: ViewerAdopt {
                        generation: runtime.generation,
                        loading: false,
                        error: None,
                        files: Vec::new(),
                        selected: 0,
                        destination_line: None,
                        navigation_command_id: None,
                        active_file_identity: None,
                        file_identities: Vec::new(),
                    },
                    sources: runtime.sources.clone(),
                    source_identity: runtime.source_identity.clone(),
                    bound_oid: runtime.bound_oid.clone(),
                    pending_oid: None,
                    binding_revision: runtime.binding_revision,
                    inventory_revision: runtime.inventory_revision,
                });
                state.applying_adopt.set(false);
                synced.map_err(|error| error.to_string())?;
            }
            state
                .publish_command_state()
                .map_err(|error| error.to_string())?;
            state.resize(frame.0).map_err(|error| error.to_string())?;
            let _ = ShowWindow(frame.0, initial_show);
            state.record_normal_rect();
            let _ = UpdateWindow(pane);
            if let Some(error) = state.error.borrow_mut().take() {
                return Err(error);
            }
            let worker_handle = worker.map(|join| HANDLE(join.as_raw_handle()));
            let ui_thread = GetCurrentThreadId();
            let _worker_guard = match worker_handle {
                Some(handle) => Some(start_worker_exit_guard(handle, ui_thread, frame.0)?),
                None => None,
            };
            on_ready()?;
            loop {
                if let Some(handle) = worker_handle {
                    let handles = [handle];
                    // SAFETY: The JoinHandle owner keeps this thread handle open until this STA returns.
                    let wait =
                        MsgWaitForMultipleObjects(Some(handles.as_slice()), false, 50, QS_ALLINPUT);
                    if wait == WAIT_FAILED {
                        return Err(windows::core::Error::from_thread().to_string());
                    }
                    if wait == WAIT_OBJECT_0 {
                        return Ok(());
                    }
                    loop {
                        let mut message = MSG::default();
                        if !PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                            break;
                        }
                        if message.message == WM_QUIT {
                            return if message.wParam.0 == 0 {
                                Ok(())
                            } else {
                                Err("native callback failed".to_owned())
                            };
                        }
                        if message.message == LIVE_ADOPT_MESSAGE {
                            state
                                .apply_live_adopt()
                                .map_err(|error| error.to_string())?;
                            if let Some(error) = state.error.borrow_mut().take() {
                                return Err(error);
                            }
                            continue;
                        }
                        if state.handle_find_escape(&message)
                            || shell::shortcut(&message, state.frame)
                        {
                            continue;
                        }
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                        if let Some(error) = state.error.borrow_mut().take() {
                            return Err(error);
                        }
                    }
                    state
                        .apply_live_adopt()
                        .map_err(|error| error.to_string())?;
                    if let Some(error) = state.error.borrow_mut().take() {
                        return Err(error);
                    }
                    continue;
                }
                let mut message = MSG::default();
                let status = GetMessageW(&mut message, None, 0, 0).0;
                if status == -1 {
                    return Err(windows::core::Error::from_thread().to_string());
                }
                if status == 0 {
                    return if message.wParam.0 == 0 {
                        Ok(())
                    } else {
                        Err("native callback failed".to_owned())
                    };
                }
                if message.message == LIVE_ADOPT_MESSAGE {
                    state
                        .apply_live_adopt()
                        .map_err(|error| error.to_string())?;
                    if let Some(error) = state.error.borrow_mut().take() {
                        return Err(error);
                    }
                    continue;
                }
                if state.handle_find_escape(&message) || shell::shortcut(&message, state.frame) {
                    continue;
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
                if let Some(error) = state.error.borrow_mut().take() {
                    return Err(error);
                }
            }
        })();
        let tooltips = state.control_tooltips.borrow_mut().take();
        drop(tooltips);
        drop(state);
        drop(frame);
        outcome.map_err(|error| {
            windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), error)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static CLIPBOARD_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn clipboard_test_guard() -> std::sync::MutexGuard<'static, ()> {
        CLIPBOARD_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn whitespace_file(old: &str, new: &str) -> TextFile {
        use soda_ui_contract::{DisplayRow, SourceLine};
        let source_rows = |text: &str, old: bool| {
            let mut offset = 0;
            text.split_inclusive('\n')
                .enumerate()
                .map(|(index, text)| {
                    let line = SourceLine {
                        number: index + 1,
                        start: Utf8Offset(offset),
                        end: Utf8Offset(offset + text.len()),
                    };
                    offset += text.len();
                    DisplayRow {
                        kind: if old {
                            RowKind::Delete
                        } else {
                            RowKind::Insert
                        },
                        old: old.then_some(line),
                        new: (!old).then_some(line),
                    }
                })
                .collect::<Vec<_>>()
        };
        TextFile {
            path: "unicode.rs".into(),
            status: None,
            notice: None,
            old: TextSnapshot::new(old.into()),
            new: TextSnapshot::new(new.into()),
            rows: source_rows(old, true)
                .into_iter()
                .chain(source_rows(new, false))
                .collect(),
        }
    }

    #[test]
    fn hwnd_render_target_properties_force_gdi_compatible_software_rendering(
    ) -> windows::core::Result<()> {
        let properties = native_hwnd_render_target_properties();
        assert_eq!(properties.r#type, D2D1_RENDER_TARGET_TYPE_SOFTWARE);
        assert_eq!(properties.usage, D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE);
        Ok(())
    }

    #[test]
    fn hwnd_render_target_properties_force_software_rendering() -> windows::core::Result<()> {
        let properties = native_hwnd_render_target_properties();
        assert_eq!(
            properties.r#type,
            windows::Win32::Graphics::Direct2D::D2D1_RENDER_TARGET_TYPE_SOFTWARE
        );
        Ok(())
    }

    #[test]
    fn whitespace_toggle_keeps_real_changes_and_restores_original_rows() -> windows::core::Result<()>
    {
        let fixture = status_closure_fixture(w!("SodaWhitespaceComparison"))?;
        let state = &fixture.state;
        let old = "let café = 1;\r\n\tkeep();\r\nold();\r\n";
        let new = "let café=1;\n    keep();\nnew();\n";
        let file = whitespace_file(old, new);
        *state.files.borrow_mut() = vec![file.clone()];
        state.selected.set(0);
        state.resize(state.frame)?;
        // SAFETY: Dispatch only to this fixture's owned frame on its UI thread.
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::IGNORE_WHITESPACE)),
                None,
            );
        }
        state.draw_rows()?;
        assert_eq!(
            state.files.borrow()[0]
                .rows
                .iter()
                .map(|row| row.kind)
                .collect::<Vec<_>>(),
            [
                RowKind::Context,
                RowKind::Context,
                RowKind::Delete,
                RowKind::Insert
            ],
            "spacing-only lines become context while the real replacement remains"
        );
        assert_eq!(
            state.files.borrow()[0].change_rows().collect::<Vec<_>>(),
            [2]
        );
        assert_eq!(state.files.borrow()[0].old.text(), old);
        assert_eq!(state.files.borrow()[0].new.text(), new);
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::IGNORE_WHITESPACE)),
                None,
            );
        }
        assert_eq!(state.files.borrow()[0], file);
        Ok(())
    }

    #[test]
    fn whitespace_live_adoption_maps_original_navigation_rows() -> windows::core::Result<()> {
        for (class, display, row, line) in [
            (w!("SodaWhitespaceSplitNew"), shell::SPLIT, 5, 3),
            (w!("SodaWhitespaceSplitOld"), shell::SPLIT, 1, 2),
            (w!("SodaWhitespaceUnifiedContext"), shell::UNIFIED, 1, 2),
            (w!("SodaWhitespaceUnifiedDelete"), shell::UNIFIED, 2, 3),
        ] {
            let mut fixture = status_closure_fixture(class)?;
            let state = &mut fixture.state;
            *state.files.borrow_mut() = vec![whitespace_file("start ();\n", "start();\n")];
            let requests = source_runtime_for_state(state);
            state.resize(state.frame)?;
            unsafe {
                for command in [display, shell::IGNORE_WHITESPACE] {
                    SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(command)), None);
                }
            }
            let incoming = whitespace_file(
                "alpha();\n\tkeep();\nold();\n",
                "prefix();\nalpha ();\n keep( );\nnew();\n",
            );
            let mut adopt = scroll_reset_rca_adopt(
                state,
                SourceLiveCommand::Select {
                    index: 0,
                    generation: 2,
                    file_identity: state.live_active.borrow().clone(),
                    source_identity: state.live_source_identity.borrow().clone(),
                    binding_revision: 1,
                    inventory_revision: 1,
                },
                std::slice::from_ref(&incoming),
            );
            adopt.navigation_row = Some(row);
            adopt.adopt.destination_line = Some(line);
            adopt.adopt.navigation_command_id = Some("whitespace-navigation".into());
            scroll_reset_rca_queue(state, adopt);
            state.apply_live_adopt()?;
            state.draw_rows()?;
            state.complete_pending_navigation()?;
            assert_eq!(
                state.files.borrow()[0]
                    .rows
                    .iter()
                    .map(|row| row.kind)
                    .collect::<Vec<_>>(),
                [
                    RowKind::Insert,
                    RowKind::Context,
                    RowKind::Context,
                    RowKind::Delete,
                    RowKind::Insert
                ]
            );
            assert!(requests.try_iter().any(|command| matches!(
            command,
            SourceLiveCommand::AcknowledgeNavigation { applied: true, error: None, command_id, .. }
                if command_id == "whitespace-navigation"
        )), "destination row {row} must apply in display mode {display}");
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::IGNORE_WHITESPACE)),
                    None,
                );
            }
            assert_eq!(state.files.borrow()[0], incoming);
        }
        Ok(())
    }

    #[test]
    fn idle_source_ticks_preserve_rendered_chrome() {
        thread_local! {
            static PAINTS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
        }

        // SAFETY: This replaces only the real viewer frame's procedure on its
        // owning STA. All messages still reach the original procedure.
        unsafe extern "system" fn count_paints(
            hwnd: HWND,
            message: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            PAINTS.with(|paints| {
                let (menu, status) = paints.get();
                paints.set((
                    menu + usize::from(message == WM_NCPAINT),
                    status
                        + usize::from(message == WM_DRAWITEM && wparam.0 == ACTION_STATUS_CONTROL),
                ));
            });
            unsafe { procedure(hwnd, message, wparam, lparam) }
        }

        // SAFETY: EnumThreadWindows supplies live windows on this test's STA.
        // Only the viewer's registered frame class is returned to the caller.
        unsafe extern "system" fn own_frame(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
            unsafe {
                let mut name = [0; 64];
                let length = GetClassNameW(hwnd, &mut name);
                if String::from_utf16_lossy(&name[..length as usize]) == "SodaNativeReview" {
                    *(data.0 as *mut HWND) = hwnd;
                }
            }
            true.into()
        }

        let _desktop = renderer_test_resource::ActiveDesktop::reserve().unwrap();
        let (commands, _received) = mpsc::channel();
        // The marked column label in the user's screenshot is above this file.
        let source = "### Layout and themes\n";
        let file = TextFile {
            path: "docs/NATIVE-VDIFF.md".into(),
            status: None,
            notice: None,
            old: TextSnapshot::new(String::new()),
            new: TextSnapshot::new(source.into()),
            rows: vec![soda_ui_contract::DisplayRow {
                kind: RowKind::Insert,
                old: None,
                new: Some(soda_ui_contract::SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(source.len()),
                }),
            }],
        };
        let identity = (file.path.clone(), "native-vdiff-layout".into());
        let runtime = SourceRuntime {
            generation: 1,
            commands,
            pending: Arc::new(Mutex::new(VecDeque::new())),
            active_file_identity: Some(identity.clone()),
            file_identities: vec![identity],
            sources: Vec::new(),
            source_identity: SourceIdentity::WorkingSet,
            bound_oid: None,
            binding_revision: 1,
            inventory_revision: 1,
        };
        let mut observed = Vec::new();
        let mut expected = Vec::new();
        run_live_sources(
            vec![file],
            1,
            || {
                // SAFETY: Discovery and state access stay on the viewer's STA.
                // RedrawWindow completes pending paints without inventing input
                // or depending on a timer or desktop scheduling delay.
                unsafe {
                    let mut frame = HWND::default();
                    EnumThreadWindows(
                        GetCurrentThreadId(),
                        Some(own_frame),
                        LPARAM(&mut frame as *mut _ as isize),
                    )
                    .ok()
                    .map_err(|error| error.to_string())?;
                    if frame.is_invalid() {
                        return Err("native flicker fixture frame is missing".into());
                    }
                    let state = &*(GetWindowLongPtrW(frame, GWLP_USERDATA) as *const State);
                    SetWindowLongPtrW(frame, GWLP_WNDPROC, count_paints as *const () as isize);
                    use windows::Win32::Graphics::Gdi::*;
                    for theme in [shell::Theme::Dark, shell::Theme::Light] {
                        if state.theme.get() != theme {
                            SendMessageW(frame, WM_COMMAND, Some(WPARAM(shell::THEME)), None);
                        }
                        for mode in [shell::UNIFIED, shell::SPLIT] {
                            SendMessageW(frame, WM_COMMAND, Some(WPARAM(mode)), None);
                            RedrawWindow(
                                Some(frame),
                                None,
                                None,
                                RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
                            )
                            .ok()
                            .map_err(|error| error.to_string())?;
                            let settled = PAINTS.with(Cell::get);
                            // Exercise the first, second and third empty poll.
                            for _ in 0..3 {
                                state
                                    .apply_live_adopt()
                                    .map_err(|error| error.to_string())?;
                                RedrawWindow(
                                    Some(frame),
                                    None,
                                    None,
                                    RDW_ALLCHILDREN | RDW_UPDATENOW,
                                )
                                .ok()
                                .map_err(|error| error.to_string())?;
                                observed.push(PAINTS.with(Cell::get));
                                expected.push(settled);
                            }
                        }
                    }
                    SetWindowLongPtrW(frame, GWLP_WNDPROC, procedure as *const () as isize);
                    PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))
                        .map_err(|error| error.to_string())
                }
            },
            |_| Ok(()),
            runtime,
        )
        .unwrap();
        assert!(
            expected
                .iter()
                .all(|(menu, columns)| *menu > 0 && *columns > 0),
            "the probe must observe real menu and column paints: {expected:?}"
        );
        assert_eq!(
            observed, expected,
            "empty live-source polls must preserve settled menu and column paint counts"
        );
    }

    #[test]
    fn file_switch_preserves_menu_bar_without_redraw() {
        const WM_UAHDRAWMENU: u32 = 0x0091;
        thread_local! {
            static MENU_PAINTS: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };
        }

        // SAFETY: Replaces only this test frame's WndProc on its owning STA and forwards all messages.
        unsafe extern "system" fn count_menu_paints(
            hwnd: HWND,
            message: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            MENU_PAINTS.with(|counts| {
                let (ncpaint, uah, draw_item) = counts.get();
                let is_menu_draw = message == WM_DRAWITEM
                    && lparam.0 != 0
                    && unsafe {
                        (*(lparam.0 as *const windows::Win32::UI::Controls::DRAWITEMSTRUCT)).CtlType
                            == windows::Win32::UI::Controls::ODT_MENU
                    };
                counts.set((
                    ncpaint + usize::from(message == WM_NCPAINT),
                    uah + usize::from(message == WM_UAHDRAWMENU),
                    draw_item + usize::from(is_menu_draw),
                ));
            });
            unsafe { procedure(hwnd, message, wparam, lparam) }
        }

        // SAFETY: EnumThreadWindows supplies live HWNDs on this test's STA.
        unsafe extern "system" fn own_frame(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
            unsafe {
                let mut name = [0; 64];
                let length = GetClassNameW(hwnd, &mut name);
                if String::from_utf16_lossy(&name[..length as usize]) == "SodaNativeReview" {
                    *(data.0 as *mut HWND) = hwnd;
                }
            }
            true.into()
        }

        let _desktop = renderer_test_resource::ActiveDesktop::reserve().unwrap();
        let make_file = |path: &str, line: &str| TextFile {
            path: path.into(),
            status: None,
            notice: None,
            old: TextSnapshot::new("before\n".into()),
            new: TextSnapshot::new(format!("{line}\n")),
            rows: vec![
                soda_ui_contract::DisplayRow {
                    kind: RowKind::Delete,
                    old: Some(soda_ui_contract::SourceLine {
                        number: 1,
                        start: Utf8Offset(0),
                        end: Utf8Offset(6),
                    }),
                    new: None,
                },
                soda_ui_contract::DisplayRow {
                    kind: RowKind::Insert,
                    old: None,
                    new: Some(soda_ui_contract::SourceLine {
                        number: 1,
                        start: Utf8Offset(0),
                        end: Utf8Offset(line.len()),
                    }),
                },
            ],
        };
        let mut settled = (0, 0, 0);
        let mut after_switch = (0, 0, 0);
        let mut selected_after_next = 0;
        let mut selected_after_prev = 1;
        run(
            vec![
                make_file("src/alpha.rs", "alpha_after"),
                make_file("src/beta.rs", "beta_after"),
            ],
            || unsafe {
                use windows::Win32::Graphics::Gdi::*;
                let mut frame = HWND::default();
                EnumThreadWindows(
                    GetCurrentThreadId(),
                    Some(own_frame),
                    LPARAM(&mut frame as *mut _ as isize),
                )
                .ok()
                .map_err(|error| error.to_string())?;
                let state = &*(GetWindowLongPtrW(frame, GWLP_USERDATA) as *const State);
                MENU_PAINTS.with(|counts| counts.set((0, 0, 0)));
                SetWindowLongPtrW(frame, GWLP_WNDPROC, count_menu_paints as *const () as isize);
                RedrawWindow(
                    Some(frame),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
                )
                .ok()
                .map_err(|error| error.to_string())?;
                settled = MENU_PAINTS.with(Cell::get);
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(NEXT_FILE_COMMAND)), None);
                selected_after_next = state.selected.get();
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(PREVIOUS_FILE_COMMAND)), None);
                selected_after_prev = state.selected.get();
                RedrawWindow(Some(frame), None, None, RDW_ALLCHILDREN | RDW_UPDATENOW)
                    .ok()
                    .map_err(|error| error.to_string())?;
                after_switch = MENU_PAINTS.with(Cell::get);
                SetWindowLongPtrW(frame, GWLP_WNDPROC, procedure as *const () as isize);
                PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))
                    .map_err(|error| error.to_string())
            },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(selected_after_next, 1);
        assert_eq!(selected_after_prev, 0);
        assert!(
            settled.0 > 0 && settled.2 > 0,
            "the probe must observe real initial menu bar painting: settled={settled:?}"
        );
        assert_eq!(
            after_switch, settled,
            "switching files must not redraw the top-level menu bar"
        );
    }

    #[test]
    fn file_status_badge_respects_explicit_status_for_empty_and_notice_files() {
        let added_stub = TextFile {
            path: "Added.txt".into(),
            status: Some(soda_ui_contract::FileStatus::Added),
            notice: Some("Source unavailable".into()),
            old: TextSnapshot::new(String::new()),
            new: TextSnapshot::new(String::new()),
            rows: Vec::new(),
        };
        let deleted_stub = TextFile {
            path: "Deleted.txt".into(),
            status: Some(soda_ui_contract::FileStatus::Deleted),
            notice: Some("Source unavailable".into()),
            old: TextSnapshot::new(String::new()),
            new: TextSnapshot::new(String::new()),
            rows: Vec::new(),
        };
        let modified = TextFile {
            path: "Edited.txt".into(),
            status: Some(soda_ui_contract::FileStatus::Modified),
            notice: None,
            old: TextSnapshot::new("old\n".into()),
            new: TextSnapshot::new("new\n".into()),
            rows: Vec::new(),
        };
        assert_eq!(file_status_badge(&added_stub), ('A', RowKind::Insert));
        assert_eq!(file_status_badge(&deleted_stub), ('D', RowKind::Delete));
        assert_eq!(file_status_badge(&modified), ('M', RowKind::Insert));

        for (label, theme) in [("dark", shell::Theme::Dark), ("light", shell::Theme::Light)] {
            let added_color = file_status_color(theme, soda_ui_contract::FileStatus::Added);
            let modified_color = file_status_color(theme, soda_ui_contract::FileStatus::Modified);
            let deleted_color = file_status_color(theme, soda_ui_contract::FileStatus::Deleted);
            let r = added_color.0 & 0xff;
            let g = (added_color.0 >> 8) & 0xff;
            let b = (added_color.0 >> 16) & 0xff;
            assert!(g > r && g > b, "Added badge must be green in {label} theme");
            assert_ne!(added_color, modified_color);
            assert_ne!(added_color, deleted_color);
        }
    }

    #[test]
    fn file_header_exposes_line_ending_conversion_without_source_noise() {
        let files = vec![TextFile {
            path: "SKILL.md".into(),
            status: None,
            notice: None,
            old: TextSnapshot::new("same\n".into()),
            new: TextSnapshot::new("same\r\n".into()),
            rows: Vec::new(),
        }];
        let header = FileHeaderPresentation {
            files: &files,
            identities: &[],
            selected: &Cell::new(0),
        };
        assert_eq!(
            (header.title(), header.text()),
            (
                "SKILL.md [LF -> CRLF]".into(),
                "SKILL.md [LF -> CRLF]\nRead-only diff".into(),
            )
        );
    }

    #[test]
    fn shell_status_keeps_action_diagnostics_with_a_source_error() {
        let mut fixture = recovery_fixture(w!("SodaStatusPublicationFixture")).unwrap();
        // SAFETY: The fixture owns this STATIC child until its frame is destroyed.
        fixture.state.action_label = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WS_CHILD,
                0,
                0,
                0,
                0,
                Some(fixture.state.frame),
                None,
                None,
                None,
            )
            .unwrap()
        };
        fixture
            .state
            .live_source_error
            .replace(Some("source read failure".into()));
        for message in [
            "Action refused: target changed.",
            "Action result: completed for preserved.txt.",
            "Confirm the current file action.",
        ] {
            fixture
                .state
                .action_status_message
                .replace(Some(message.into()));
            fixture.state.publish_shell_status().unwrap();
            let caption = fixture
                .state
                .action_edit_text(fixture.state.action_label)
                .unwrap();
            let (original, _) = caption
                .rsplit_once('\n')
                .expect("status includes footer metadata");
            assert_eq!(
                original,
                format!("Source error: source read failure\n{message}"),
                "source errors must not hide action results, refusals or prompts",
            );
        }
    }

    // Substitute only the HRESULT returned by a completed real Direct2D call.
    // This is not a physical GPU-loss reproduction or a production fault hook.
    struct RecoveryFixture {
        state: Box<State>,
        diagnostics: Rc<RefCell<Vec<String>>>,
        _frame: Frame,
        _classes: Classes,
        _apartment: Apartment,
        _desktop: renderer_test_resource::ActiveDesktop,
    }

    fn recovery_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
        recovery_fixture_visibility(name, true)
    }

    fn recovery_fixture_visibility(
        name: PCWSTR,
        show: bool,
    ) -> windows::core::Result<RecoveryFixture> {
        use soda_ui_contract::{DisplayRow, SourceLine};
        // SAFETY: Fixture owns STA/classes/windows/State in callback-safe drop order; no desktop input.
        unsafe {
            let desktop = renderer_test_resource::ActiveDesktop::reserve()?;
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let apartment = Apartment;
            let cleanup = Rc::new(RefCell::new(None));
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let mut classes = Classes(instance, Vec::new(), cleanup.clone());
            if RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: name,
                ..Default::default()
            }) == 0
            {
                return Err(windows::core::Error::from_thread());
            }
            classes.1.push(name);
            let frame = Frame(
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("Recovery fixture"),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    640,
                    200,
                    None,
                    None,
                    Some(instance),
                    None,
                )?,
                cleanup,
            );
            let pane = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                name,
                w!("Diff"),
                WS_CHILD | WS_VISIBLE | WS_VSCROLL,
                0,
                0,
                640,
                200,
                Some(frame.0),
                None,
                Some(instance),
                None,
            )?;
            let source = TextSnapshot::new("line\n".repeat(80));
            let rows = (0..80)
                .map(|index| {
                    let line = SourceLine {
                        number: index + 1,
                        start: Utf8Offset(index * 5),
                        end: Utf8Offset((index + 1) * 5),
                    };
                    DisplayRow {
                        kind: RowKind::Context,
                        old: Some(line),
                        new: Some(line),
                    }
                })
                .collect();
            let file = TextFile {
                path: "preserved.txt".to_owned(),
                status: None,
                notice: None,
                old: source.clone(),
                new: source,
                rows,
            };
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = write.CreateTextFormat(
                w!("Consolas"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                16.0,
                w!("en-US"),
            )?;
            let diagnostics = Rc::new(RefCell::new(Vec::new()));
            let messages = diagnostics.clone();
            let (action_reply, action_results) = mpsc::channel();

            let state = Box::new(State {
                frame: frame.0,
                repository: None,
                files: RefCell::new(vec![file.clone(), file]),
                selected: Cell::new(1),
                selected_change: Cell::new(None),
                split: Cell::new(true),
                tree: HWND::default(),
                tree_items: RefCell::new(Vec::new()),
                tree_rows: RefCell::new(Vec::new()),
                file_navigation: RefCell::new(Vec::new()),
                toolbar: HWND::default(),
                control_tooltips: RefCell::new(None),
                pane_tooltip_text: RefCell::new(None),
                chrome: shell::Chrome::default(),
                all_lines: Cell::new(true),
                ignore_whitespace: Cell::new(false),
                show_whitespace: Cell::new(false),
                find: RefCell::new(crate::find_in_file::FindState::default()),
                suppress_find_input_change: Cell::new(false),
                reviewed: RefCell::new(crate::reviewed::ReviewedTracker::default()),
                original_rows: RefCell::new(Vec::new()),

                pending_focus: RefCell::new(None),
                status_footprint: RefCell::new(None),

                theme: Cell::new(shell::Theme::Dark),
                control_font: RefCell::new(None),
                pane,
                write,
                format,
                draw: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                target: RefCell::new(None),
                test_render_target: RefCell::new(None),
                reported_live_presentation: Cell::new(None),
                recreating: Cell::new(false),
                diagnostic: Rc::new(move |message| {
                    messages.borrow_mut().push(message.to_owned());
                    Ok(())
                }),
                resize_fault: Cell::new(None),
                end_draw_fault: Cell::new(None),
                error: RefCell::new(None),
                presentation: Cell::new(7),
                layouts: RefCell::new(Rc::default()),
                measured_paint: RefCell::new(None),
                render_work: Cell::new(RenderWork::default()),
                folds: RefCell::new(FoldState::default()),
                fold_bounds: RefCell::new(Vec::new()),
                focused_fold: Cell::new(None),
                overview: RefCell::new(Overview::default()),
                anchor: Cell::new(Some((8, true))),
                active_side: Cell::new(true),
                sidebar_dips: Cell::new(Some(250.0)),
                autofit_sidebar_dips: Cell::new(None),
                last_change_position: RefCell::new("0 of 0".to_owned()),
                dragging_sidebar: Cell::new(None),
                visible: Arc::new(Mutex::new(VisibleSnapshot::default())),
                scroll_y: Cell::new(100),
                content_height: Cell::new(0),
                page_height: Cell::new(0),
                line_height: Cell::new(0),
                wheel_delta: Cell::new(30),
                dpi_x: Cell::new(96),
                dpi_y: Cell::new(96),
                live: None,
                source_combo: HWND::default(),
                source_bindings: RefCell::new(Vec::new()),
                source_entries: RefCell::new(Vec::new()),
                source_labels: RefCell::new(Vec::new()),
                source_selected_index: Cell::new(0),
                source_picker_popup: RefCell::new(None),
                action_popup: RefCell::new(None),
                blame_popup: RefCell::new(None),
                context_menu_row: Cell::new(None),
                live_source_identity: RefCell::new(SourceIdentity::Unspecified),
                live_binding_revision: Cell::new(0),
                live_inventory_revision: Cell::new(0),
                live_generation: Cell::new(0),
                live_active: RefCell::new(None),
                live_identities: RefCell::new(Vec::new()),
                live_loading: Cell::new(false),
                refresh_loading: Cell::new(false),
                refresh_spinner_phase: Cell::new(0),
                live_confirmed: RefCell::new(None),
                applying_adopt: Cell::new(false),
                pending_navigation: RefCell::new(None),
                pending_first_change: Cell::new(true),
                pending_change_edge: RefCell::new(None),
                frame_title: "sd vdiff".to_owned(),
                action_reply,
                action_results: RefCell::new(action_results),
                action_context: RefCell::new(None),
                action_open_owner: RefCell::new(None),
                action_in_flight: Cell::new(false),
                action_prompt: Cell::new(NativeActionPrompt::Assign),
                action_draft: RefCell::new(None),
                action_input: HWND::default(),
                action_line: HWND::default(),
                action_label: HWND::default(),
                action_status_message: RefCell::new(None),
                live_source_error: RefCell::new(None),
                action_apply: HWND::default(),
                action_cancel: HWND::default(),
                live_merge_files: RefCell::new(None),
                live_merge_transaction: RefCell::new(None),
                live_actions_enabled: Cell::new(false),
                merge_reference: HWND::default(),
                merge_chunk: HWND::default(),
                merge_stage_buttons: [HWND::default(); 8],
                merge_panes: [HWND::default(); 3],
                merge_preview: HWND::default(),
                suppress_merge_preview_change: Cell::new(false),
                conflict_draft: RefCell::new(None),
                review: {
                    let (reply, results) = mpsc::channel();
                    ReviewPanel {
                        blame_open: Cell::new(false),
                        owner: RefCell::new(None),
                        in_flight: Cell::new(false),
                        reply,
                        results: RefCell::new(results),
                        blame_text: HWND::default(),
                        blame_close: HWND::default(),
                        inline_threads: RefCell::new(Vec::new()),
                        open_note_count: Cell::new(0),
                        file_open_counts: RefCell::new(std::collections::HashMap::new()),
                        inline_revision: Cell::new(0),
                        composer: RefCell::new(None),
                        inline_edit: HWND::default(),
                        inline_edit_prev_proc: Cell::new(0),
                        inline_edit_rect_doc: Cell::new(None),
                        inline_hits: RefCell::new(Vec::new()),
                        hovered_gutter: Cell::new(None),
                    }
                },
                last_normal_rect: Cell::new(None),
                placement_saver: None,
            });
            SetWindowLongPtrW(pane, GWLP_USERDATA, &*state as *const State as isize);
            if show {
                let _ = ShowWindow(frame.0, SW_SHOWNOACTIVATE);
            }
            state.draw_rows()?;
            state
                .visible
                .lock()
                .map_err(|e| invalid_text(e.to_string()))?
                .selection = Some(Selection {
                start: 8,
                end: 12,
                side: true,
                whole_source: false,
            });
            diagnostics.borrow_mut().clear();
            Ok(RecoveryFixture {
                state,
                diagnostics,
                _frame: frame,
                _classes: classes,
                _apartment: apartment,
                _desktop: desktop,
            })
        }
    }

    #[test]
    fn scroll_stability_status_reservation_remeasures_geometry_and_fits_source_errors(
    ) -> windows::core::Result<()> {
        let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenStatusReservationInvalidation"))?;
        let state = &mut fixture.state;
        let _requests = source_runtime_for_state(state);

        state.resize(state.frame)?;
        let baseline = status_closure_geometry(state)?;
        let reasons = state
            .files
            .borrow()
            .iter()
            .filter_map(|file| file.notice.as_deref())
            .map(shell_status_message)
            .collect::<Vec<_>>()
            .join("\n");
        state.live_source_error.replace(Some(reasons.clone()));
        state.publish_command_state()?;
        let error = status_closure_geometry(state)?;
        assert_eq!(
            error, baseline,
            "full errors remain in details without changing native geometry"
        );
        assert!(state
            .action_edit_text(state.action_label)?
            .contains(&format!("Source error: {reasons}")));
        state.live_source_error.replace(None);
        state.publish_command_state()?;
        let ready = status_closure_geometry(state)?;
        assert_eq!((ready.0, ready.2, ready.3), (error.0, error.2, error.3));
        for (width, dpi) in [(900, 120), (1343, 144)] {
            let before = state.render_work.get().status_layouts;
            state.dpi_x.set(dpi);
            state.dpi_y.set(dpi);
            state.update_control_font(fixture._frame.1.clone())?;
            unsafe {
                MoveWindow(state.frame, 0, 0, width, 872, false)?;
            }
            state.resize(state.frame)?;
            let geometry = status_closure_geometry(state)?;
            let mut native = RECT::default();
            unsafe {
                GetClientRect(state.action_label, &mut native)?;
            }
            let cache = state.status_footprint.borrow();
            let cache = cache.as_ref().unwrap();
            let font = unsafe { SendMessageW(state.action_label, WM_GETFONT, None, None).0 };
            println!("scroll-stability-status-invalidation frame_width={width} dpi={dpi} status_width={} font={font} geometry={geometry:?} native_status_measures={before}->{}",
                native.right, state.render_work.get().status_layouts);
            assert_eq!(
                (cache.key.width, cache.key.dpi, cache.key.font),
                (native.right, (dpi, dpi), font)
            );
            assert!(geometry.0 >= geometry.1 && geometry.2 > 0 && geometry.3 > 0);
            assert!(state.render_work.get().status_layouts > before);
        }
        state.draw_rows()?;
        let mut outer = RECT::default();
        unsafe {
            GetWindowRect(state.frame, &mut outer)?;
        }
        let page = state.page_height.get();
        let line = state.line_height.get();
        state.set_scroll(line)?;
        for reduction in [line, 0] {
            unsafe {
                MoveWindow(
                    state.frame,
                    0,
                    0,
                    outer.right - outer.left,
                    outer.bottom - outer.top - reduction,
                    false,
                )?;
            }
            state.draw_rows()?;
            let mut info = SCROLLINFO {
                cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
                ..Default::default()
            };
            unsafe {
                GetScrollInfo(state.pane, SB_VERT, &mut info)?;
            }
            let snapshot = state.visible.lock().unwrap();
            let (content, position, current_page) = (
                snapshot.content_height,
                snapshot.scroll_y,
                snapshot.page_height,
            );
            drop(snapshot);
            println!("scroll-stability-native-scroll reduction={reduction} native_page={} snapshot_page={current_page} native_max={} native_position={}",
                info.nPage, info.nMax, info.nPos);
            assert_eq!(
                (info.nPage, current_page),
                ((page - reduction) as u32, page - reduction)
            );
            assert_eq!((info.nMax, info.nPos), (content - 1, position));
        }
        let before_body_change = status_closure_geometry(state)?;
        let before_body_work = state.render_work.get().status_layouts;
        let changed = status_closure_descriptor(&state.files.borrow()[3], 1);
        state.files.borrow_mut()[3] = changed;
        state.publish_command_state()?;
        state.resize(state.frame)?;
        let cache = state.status_footprint.borrow();
        let cache = cache.as_ref().unwrap();
        assert_eq!(
            cache.height, before_body_change.1,
            "body versions cannot change the measured status row"
        );
        assert_eq!(state.render_work.get().status_layouts, before_body_work);
        let geometry = status_closure_geometry(state)?;
        assert!(geometry.0 >= geometry.1 && geometry.2 > 0 && geometry.3 > 0);
        Ok(())
    }

    #[test]
    fn scroll_stability_height_only_resize_retains_source_layouts_and_updates_viewport(
    ) -> windows::core::Result<()> {
        let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenHeightResizeStability"))?;
        let state = &mut fixture.state;
        let _requests = source_runtime_for_state(state);

        state.resize(state.frame)?;
        state.draw_rows()?;
        assert!(
            state.render_work.get().painted_rows > 0,
            "first native paint must draw the measured viewport"
        );
        // Re-run resize after the initial draw populates change_position so narrow displays
        // (for example 1024x768) settle toolbar/sidebar width before height-only resizes begin.
        state.resize(state.frame)?;
        state.draw_rows()?;
        let mut outer = RECT::default();
        let mut client = RECT::default();
        unsafe {
            GetWindowRect(state.frame, &mut outer)?;
            GetClientRect(state.frame, &mut client)?;
        }
        let shrink = state.line_height.get();
        let mut stable = Vec::new();
        for (split, theme) in [(false, shell::Theme::Dark), (true, shell::Theme::Light)] {
            state.split.set(split);
            state.theme.set(theme);
            state.draw_rows()?;
            let before = state.render_work.get();
            let layouts = state.layouts.borrow().clone();
            let text = state.visible.lock().unwrap().text.clone();
            for reduction in [shrink, 0, shrink, 0] {
                unsafe {
                    MoveWindow(
                        state.frame,
                        0,
                        0,
                        outer.right - outer.left,
                        outer.bottom - outer.top - reduction,
                        false,
                    )?;
                }
                state.draw_rows()?;
                let mut pane = RECT::default();
                unsafe {
                    GetClientRect(state.pane, &mut pane)?;
                }
                let snapshot = state.visible.lock().unwrap();
                let overview = state.overview.borrow();
                let paint = state.measured_paint.borrow().clone().unwrap();
                let work = state.render_work.get();
                let same = state
                    .layouts
                    .borrow()
                    .iter()
                    .zip(layouts.iter())
                    .all(|(a, b)| a.layout.as_raw() == b.layout.as_raw())
                    && state.layouts.borrow().len() == layouts.len();
                println!("scroll-stability-resize split={split} reduction={reduction} frame_client={} pane={} page={} overview_bottom={} paint_height={} paint_width={} layouts_same={same} before={before:?} after={work:?}",
                    client.bottom - reduction, pane.bottom, snapshot.page_height,
                    overview.bottom, paint.key.height, paint.key.width);
                assert_eq!(
                    (
                        snapshot.page_height,
                        state.page_height.get(),
                        paint.key.height
                    ),
                    (pane.bottom, pane.bottom, pane.bottom as u32),
                    "native, accessible and measured viewport geometry must follow the real height"
                );
                assert!(
                    (overview.bottom + diff_layout::OVERVIEW_BOTTOM
                        - pane.bottom as f32 * 96.0 / state.dpi_y.get() as f32)
                        .abs()
                        < f32::EPSILON * pane.bottom as f32
                );
                assert_eq!(snapshot.text, text);
                stable.push((
                    same,
                    work.layouts == before.layouts,
                    work.tokenizations == before.tokenizations,
                    work.line_queries == before.line_queries,
                ));
            }
        }
        assert!(stable.iter().all(|entry| *entry == (true, true, true, true)),
            "height-only native resizes must retain source layouts, tokenization and native line boundaries: {stable:?}");
        Ok(())
    }

    fn scroll_reset_rca_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
        let fixture = status_closure_fixture(name)?;
        let state = &fixture.state;
        cached_scroll_source_workload(state);
        let plain = state.files.borrow().clone();
        let mut captured = plain[0].clone();
        captured.path = "docs/NATIVE-VDIFF.md".into();
        let captured = status_closure_descriptor(&captured, 0);
        let mut unavailable = plain[0].clone();
        unavailable.path = "windows/assets/refresh-muted-light.ico".into();
        let unavailable = status_closure_descriptor(&unavailable, 1);
        *state.files.borrow_mut() = vec![plain[0].clone(), captured, unavailable, plain[1].clone()];
        state.split.set(false);
        state.all_lines.set(true);
        state.wheel_delta.set(0);
        Ok(fixture)
    }

    fn scroll_reset_rca_adopt(
        state: &State,
        command: SourceLiveCommand,
        bodies: &[TextFile],
    ) -> SourceViewerAdopt {
        let SourceLiveCommand::Select {
            index,
            generation,
            file_identity,
            source_identity,
            binding_revision,
            inventory_revision,
        } = command
        else {
            panic!("expected the UI's actual source Select");
        };
        // Match live_select_source_adopt/live_presentation_files: only the
        // selected record is hydrated. Other descriptors are unavailable.
        let files = bodies
            .iter()
            .enumerate()
            .map(|(slot, file)| {
                if slot == index {
                    file.clone()
                } else {
                    status_closure_descriptor(file, 1)
                }
            })
            .collect();
        SourceViewerAdopt {
            actions_enabled: true,
            navigation_row: None,
            merge_files: Vec::new(),
            merge_transaction: None,
            inline_notes: Default::default(),
            adopt: ViewerAdopt {
                generation,
                loading: false,
                error: None,
                files,
                selected: index,
                destination_line: None,
                navigation_command_id: None,
                active_file_identity: file_identity,
                file_identities: state.live_identities.borrow().clone(),
            },
            sources: Vec::new(),
            source_identity,
            bound_oid: None,
            pending_oid: None,
            binding_revision,
            inventory_revision,
        }
    }

    fn scroll_reset_rca_queue(state: &State, adopt: SourceViewerAdopt) {
        let Some(LiveBridge::Sources(runtime)) = state.live.as_ref() else {
            panic!("source runtime");
        };
        runtime.pending.lock().unwrap().push_back(adopt);
    }

    #[test]
    fn status_closure_one_native_row_keeps_notice_independent_geometry() -> windows::core::Result<()>
    {
        use windows::Win32::Graphics::Gdi::*;
        let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenCompactRowRed"))?;
        let state = &mut fixture.state;
        let _requests = source_runtime_for_state(state);

        state.dpi_x.set(120);
        state.dpi_y.set(120);
        state.update_control_font(fixture._frame.1.clone())?;
        state.resize(state.frame)?;
        let geometry = status_closure_geometry(state)?;
        let row = unsafe {
            let dc = GetDC(Some(state.action_label));
            let font = HFONT(SendMessageW(state.action_label, WM_GETFONT, None, None).0 as *mut _);
            let previous = SelectObject(dc, font.into());
            let mut metrics = TEXTMETRICW::default();
            let result = GetTextMetricsW(dc, &mut metrics).ok();
            SelectObject(dc, previous);
            ReleaseDC(Some(state.action_label), dc);
            result?;
            metrics.tmHeight
        };
        println!(
            "compact-row-red status={} native_font_row={row} pane={} tree={}",
            geometry.0, geometry.2, geometry.3
        );
        assert_eq!(
            geometry.0,
            (((25 * state.dpi_y.get() + 48) / 96) as i32).max(row),
            "the reference band fits one native font row, not the longest notice"
        );
        Ok(())
    }

    fn status_closure_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
        let mut fixture = source_fixture(name)?;
        let state = &mut fixture.state;
        // These are the same native child classes, never a shown frame.
        unsafe {
            use windows::Win32::UI::Controls::*;
            let count = SendMessageW(state.toolbar, TB_BUTTONCOUNT, None, None).0;
            for index in (0..count).rev() {
                assert_ne!(
                    SendMessageW(
                        state.toolbar,
                        TB_DELETEBUTTON,
                        Some(WPARAM(index as usize)),
                        None
                    )
                    .0,
                    0
                );
            }
            shell::populate_toolbar(state.toolbar, false)?;
            let mut client = RECT::default();
            let mut outer = RECT::default();
            GetClientRect(state.frame, &mut client)?;
            GetWindowRect(state.frame, &mut outer)?;
            // The admitted runtime failure was measured at a 1343 x 872 client.
            MoveWindow(
                state.frame,
                0,
                0,
                1343 + outer.right - outer.left - client.right,
                872 + outer.bottom - outer.top - client.bottom,
                false,
            )?;
        }
        state.files.borrow_mut()[0].path = "a.txt".into();
        state.files.borrow_mut()[1].path = "docs/NATIVE-VDIFF.md".into();
        Ok(fixture)
    }

    fn status_closure_descriptor(file: &TextFile, kind: usize) -> TextFile {
        // Actor descriptor provenance: review_display::project_captured_file,
        // shared-core captured record and the current repository documentation.
        // Read fixture files at test runtime so changes outside `windows/` do not
        // invalidate Cargo's fingerprint for `soda-windows`.
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let capture_text = std::fs::read_to_string(
            manifest_dir.join("../tests/fixtures/shared-core/diff-one.capture.json"),
        )
        .unwrap();
        let capture: serde_json::Value = serde_json::from_str(&capture_text).unwrap();
        let mut record = capture["data"][1].clone();
        let object = record.as_object_mut().unwrap();
        for key in ["oldContent", "newContent", "orig", "changed"] {
            object.remove(key);
        }
        object.insert("path".into(), file.path.clone().into());
        let source = std::fs::read_to_string(manifest_dir.join("../docs/NATIVE-VDIFF.md")).unwrap();
        let patch = format!(
            "@@ -0,0 +1,{} @@\n{}",
            source.lines().count(),
            source
                .lines()
                .map(|line| format!("+{line}\n"))
                .collect::<String>()
        );
        object.insert("diff".into(), patch.into());
        let path = record["path"].as_str().unwrap();
        let notice = match kind {
            0 => format!("Captured patch only — {path}\nFull source text is unavailable. No source reconstruction or mutation."),
            1 => format!("Source unavailable — {path}\nCaptured input is read-only. old full text is unavailable."),
            2 => format!("Binary content — {path}\nCaptured input is read-only. Source text is unavailable."),
            _ => format!("Source error: provider refused {path}"),
        };
        TextFile {
            path: path.into(),
            status: None,
            notice: Some(notice),
            old: TextSnapshot::new(String::new()),
            new: TextSnapshot::new(String::new()),
            rows: Vec::new(),
        }
    }

    fn status_closure_geometry(state: &State) -> windows::core::Result<(i32, i32, i32, i32)> {
        // Native STATIC paint uses this DC/font/wrapping contract.
        unsafe {
            let mut status = RECT::default();
            let mut pane = RECT::default();
            let mut tree = RECT::default();
            GetClientRect(state.action_label, &mut status)?;
            GetClientRect(state.pane, &mut pane)?;
            GetClientRect(state.tree, &mut tree)?;
            let required = shell::status_message_height(state.action_label, status.right, "")?;
            Ok((status.bottom, required, pane.bottom, tree.bottom))
        }
    }

    #[test]
    fn status_closure_compact_status_restores_and_fits_native_geometry() -> windows::core::Result<()>
    {
        let mut fixture = status_closure_fixture(w!("SodaHiddenStatusGeometryClosure"))?;
        let state = &mut fixture.state;
        let _requests = source_runtime_for_state(state);

        state.resize(state.frame)?;
        let body = state.files.borrow()[0].clone();
        state.files.borrow_mut()[0] = status_closure_descriptor(&body, 0);
        state.publish_command_state()?;
        state.resize(state.frame)?;
        let patch_geometry = status_closure_geometry(state)?;
        state.files.borrow_mut()[0] = body;
        state.publish_command_state()?;
        let short = status_closure_geometry(state)?;
        println!("status-closure-retained patch={patch_geometry:?} ready={short:?}");
        assert!(
            short.0 >= short.1,
            "complete Ready text fits the measured reservation"
        );
        assert_eq!(
            (short.0, short.2, short.3),
            (patch_geometry.0, patch_geometry.2, patch_geometry.3),
            "returning to Ready preserves status, pane and tree geometry"
        );
        assert!(
            short.2 > 0 && short.3 > 0,
            "native diff and tree have usable client areas"
        );
        for (width, dpi) in [(1343, 96), (900, 120), (1343, 144)] {
            state.dpi_x.set(dpi);
            state.dpi_y.set(dpi);
            unsafe {
                MoveWindow(state.frame, 0, 0, width, 872, false)?;
            }
            state.pending_focus.replace(state.document_identity(0));
            let query: Vec<_> = "docs/".encode_utf16().chain([0]).collect();
            unsafe {
                SetWindowTextW(state.chrome.search, PCWSTR(query.as_ptr()))?;
            }
            state.rebuild_file_tree()?;
            state.publish_command_state()?;
            let text = state.action_edit_text(state.action_label)?;
            assert!(
                text.starts_with("Ready\n1 / 2 files | Working changes | a.txt +0 -0 |")
                    && text.ends_with("UTF-8")
            );
            let geometry = status_closure_geometry(state)?;
            println!("status-closure-visible width={width} dpi={dpi} geometry={geometry:?} text={text:?}");
            assert_eq!(
                geometry.0,
                (((25 * dpi + 48) / 96) as i32).max(geometry.1),
                "counts, pending and filtered-owner text fit native paint geometry"
            );
            assert!(geometry.2 > 0 && geometry.3 > 0);
            state.pending_focus.replace(None);
        }

        let descriptor = status_closure_descriptor(&state.files.borrow()[0], 0);
        state.files.borrow_mut()[0] = descriptor;
        state.replace_presentation()?;
        state.draw_rows()?;
        state.resize(state.frame)?;
        let snapshot = state.visible.lock().unwrap();
        assert!(snapshot.text.contains("Captured patch only — a.txt"));
        assert!(snapshot.text.contains("Full source text is unavailable."));
        drop(snapshot);
        let geometry = status_closure_geometry(state)?;
        assert_eq!(
            geometry.0,
            (((25 * state.dpi_y.get() + 48) / 96) as i32).max(geometry.1)
        );
        assert!(
            geometry.2 > 0 && geometry.3 > 0,
            "Single keeps raw fallback in its body, not status"
        );
        Ok(())
    }

    #[test]
    fn status_closure_native_static_paints_selected_file_status() -> windows::core::Result<()> {
        use windows::Win32::Graphics::Gdi::*;
        let mut fixture = status_closure_fixture(w!("SodaHiddenStatusNativePaintClosure"))?;
        let state = &mut fixture.state;
        let _requests = source_runtime_for_state(state);

        state.resize(state.frame)?;
        state.pending_focus.replace(state.document_identity(0));
        let query: Vec<_> = "docs/".encode_utf16().chain([0]).collect();
        unsafe {
            SetWindowTextW(state.chrome.search, PCWSTR(query.as_ptr()))?;
        }
        state.rebuild_file_tree()?;
        state.publish_command_state()?;
        let text = state.action_edit_text(state.action_label)?;
        let ink = unsafe {
            let mut client = RECT::default();
            GetClientRect(state.action_label, &mut client)?;
            let dc = GetDC(Some(state.action_label));
            let font = HFONT(SendMessageW(state.action_label, WM_GETFONT, None, None).0 as *mut _);
            let previous = SelectObject(dc, font.into());
            let mut metrics = TEXTMETRICW::default();
            GetTextMetricsW(dc, &mut metrics).ok()?;
            let mut wide: Vec<_> = text.encode_utf16().collect();
            let mut paint = RECT {
                right: client.right,
                ..Default::default()
            };
            DrawTextW(
                dc,
                &mut wide,
                &mut paint,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, previous);
            println!(
                "status-closure-native-paint client={} required={} font={} text={text:?}",
                client.bottom, paint.bottom, metrics.tmHeight
            );
            assert_eq!(
                client.bottom,
                (((25 * state.dpi_y.get() + 48) / 96) as i32).max(paint.bottom),
                "independent native paint measurement fits the real STATIC client"
            );
            let memory = CreateCompatibleDC(Some(dc));
            let bitmap = CreateCompatibleBitmap(dc, client.right, client.bottom);
            let previous = SelectObject(memory, bitmap.into());
            SendMessageW(
                state.action_label,
                WM_PRINTCLIENT,
                Some(WPARAM(memory.0 as usize)),
                Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as isize)),
            );
            SelectObject(memory, previous);
            let mut pixels = vec![0u32; (client.right * client.bottom) as usize];
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: client.right,
                    biHeight: -client.bottom,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let rows = GetDIBits(
                dc,
                bitmap,
                0,
                client.bottom as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            DeleteObject(bitmap.into()).ok()?;
            DeleteDC(memory).ok()?;
            ReleaseDC(Some(state.action_label), dc);
            assert_eq!(rows, client.bottom);
            let background = pixels[0] & 0x00ff_ffff;
            pixels
                .chunks((client.right * metrics.tmHeight) as usize)
                .map(|band| {
                    band.iter()
                        .filter(|pixel| (**pixel & 0x00ff_ffff) != background)
                        .count()
                })
                .collect::<Vec<_>>()
        };
        println!("status-closure-native-paint glyph_pixels_per_text_row={ink:?}");
        assert!(
            ink.iter().all(|count| *count > 0),
            "every measured text row has actual STATIC glyph paint"
        );
        assert!(
            text.starts_with("Ready\n1 / 2 files | Working changes | a.txt +0 -0 |")
                && text.ends_with("UTF-8")
        );
        Ok(())
    }

    fn source_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
        let mut fixture = cached_scroll_hidden_fixture(name)?;
        let state = &mut fixture.state;
        // SAFETY: These controls and callbacks belong only to the invisible fixture.
        unsafe {
            use windows::Win32::UI::Controls::*;
            InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_TREEVIEW_CLASSES,
            })
            .ok()?;
            SetWindowLongPtrW(
                state.frame,
                GWLP_USERDATA,
                &**state as *const State as isize,
            );
            SetWindowLongPtrW(state.frame, GWLP_WNDPROC, procedure as *const () as isize);
            state.tree = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                WC_TREEVIEWW,
                None,
                WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_HSCROLL,
                0,
                0,
                200,
                100,
                Some(state.frame),
                None,
                None,
                None,
            )?;
            state.action_label = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                None,
                WS_CHILD | STATUS_STYLE,
                0,
                0,
                1,
                1,
                Some(state.frame),
                Some(HMENU(ACTION_STATUS_CONTROL as *mut c_void)),
                None,
                None,
            )?;
            for control in [
                &mut state.chrome.search_field,
                &mut state.chrome.clear_search,
                &mut state.chrome.source,
                &mut state.chrome.source_caption,
            ] {
                *control = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    None,
                    WS_CHILD,
                    0,
                    0,
                    1,
                    1,
                    Some(state.frame),
                    None,
                    None,
                    None,
                )?;
            }
            SetWindowTextW(state.chrome.source, w!("Working changes"))?;
            state.chrome.search = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("EDIT"),
                None,
                WS_CHILD,
                0,
                0,
                1,
                1,
                Some(state.frame),
                None,
                None,
                None,
            )?;
        }
        state.anchor.set(None);
        state.selected.set(0);
        state.scroll_y.set(0);
        state.files.borrow_mut()[1].path = "other.txt".into();
        Ok(fixture)
    }

    #[test]
    fn refresh_spinner_starts_advances_and_stops() -> windows::core::Result<()> {
        let fixture = status_closure_fixture(w!("SodaRefreshSpinner"))?;
        let state = &fixture.state;
        state.start_refresh_spinner()?;
        assert!(state.refresh_loading.get());
        assert_eq!(state.refresh_spinner_phase.get(), 0);
        state.advance_refresh_spinner()?;
        assert_eq!(state.refresh_spinner_phase.get(), 1);
        state.stop_refresh_spinner()?;
        assert!(!state.refresh_loading.get());
        Ok(())
    }

    #[test]
    fn refresh_pulse_colors_oscillate_inside_button() {
        for theme in [shell::Theme::Dark, shell::Theme::Light] {
            let palette = theme.palette();
            let (bg0, border0, icon0) = shell::refresh_pulse_colors(theme, 0);
            let (bg4, border4, icon4) = shell::refresh_pulse_colors(theme, 4);
            let (bg7, border7, icon7) = shell::refresh_pulse_colors(theme, 7);
            assert_ne!(bg0, palette.surface, "phase 0 must already show a pulse");
            assert_ne!(bg0, bg4, "pulse peak must differ from phase 0");
            assert_ne!(border0, border4, "border must pulse with fill");
            assert_eq!(icon0, palette.muted);
            assert_eq!(icon4, palette.foreground);
            assert_eq!(
                (bg7, border7, icon7),
                shell::refresh_pulse_colors(theme, 1),
                "pulse wave must be symmetric across the 8-phase cycle"
            );
        }
    }

    fn source_runtime_for_state(state: &mut State) -> Receiver<SourceLiveCommand> {
        let (commands, receive) = mpsc::channel();
        let identities: Vec<_> = state
            .files
            .borrow()
            .iter()
            .map(|file| (file.path.clone(), "default".to_owned()))
            .collect();
        let active = identities[0].clone();
        state.live_generation.set(1);
        state
            .live_source_identity
            .replace(SourceIdentity::WorkingSet);
        state.live_binding_revision.set(1);
        state.live_inventory_revision.set(1);
        state.live_identities.replace(identities.clone());
        state.live_active.replace(Some(active.clone()));
        state.live_confirmed.replace(Some(active.clone()));
        state.live = Some(LiveBridge::Sources(SourceRuntime {
            generation: 1,
            commands,
            pending: Arc::new(Mutex::new(VecDeque::new())),
            active_file_identity: Some(active),
            file_identities: identities,
            sources: Vec::new(),
            source_identity: SourceIdentity::WorkingSet,
            bound_oid: None,
            binding_revision: 1,
            inventory_revision: 1,
        }));
        receive
    }

    #[derive(Default)]
    #[repr(C)]
    struct ProcessMemory {
        size: u32,
        faults: u32,
        peak_working: usize,
        working: usize,
        peak_paged: usize,
        paged: usize,
        peak_nonpaged: usize,
        nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
        private: usize,
    }

    fn process_memory() -> windows::core::Result<ProcessMemory> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(
                process: windows::Win32::Foundation::HANDLE,
                counters: *mut ProcessMemory,
                size: u32,
            ) -> windows::core::BOOL;
        }
        let mut memory = ProcessMemory {
            size: std::mem::size_of::<ProcessMemory>() as u32,
            ..Default::default()
        };
        // SAFETY: PROCESS_MEMORY_COUNTERS_EX has its documented ABI and exact cb size.
        unsafe {
            K32GetProcessMemoryInfo(
                windows::Win32::System::Threading::GetCurrentProcess(),
                &mut memory,
                std::mem::size_of::<ProcessMemory>() as u32,
            )
            .ok()?;
        }
        Ok(memory)
    }

    #[test]
    fn retained_native_layouts_share_one_current_cache() -> windows::core::Result<()> {
        let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenRetainedNativeOwners"))?;
        let state = &fixture.state;
        cached_scroll_source_workload(state);
        let before_work = state.render_work.get();
        let before = process_memory()?;
        state.draw_rows()?;
        let full = process_memory()?;
        let mut paint =
            Rc::try_unwrap(state.measured_paint.replace(None).unwrap()).map_err(|_| {
                invalid_text("retained native measurement cache has an unexpected owner")
            })?;
        assert!(Rc::ptr_eq(&state.layouts.borrow(), &paint.layouts));
        let source_layouts = paint.layouts.len();
        let text_pointer = state.visible.lock().unwrap().text.as_ptr();
        state.layouts.replace(Rc::default());
        paint.layouts = Rc::default();
        let after_sources = process_memory()?;
        let mut gutters = 0;
        for row in &mut paint.rows {
            if let RowPaintKind::Source {
                gutters: layouts, ..
            } = &mut row.kind
            {
                gutters += layouts.len();
                layouts.clear();
            }
        }
        let after_gutters = process_memory()?;
        let created = state.render_work.get().layouts - before_work.layouts;
        assert!(source_layouts > 0 && gutters > 0 && source_layouts + gutters <= created);
        assert_eq!(state.visible.lock().unwrap().text.as_ptr(), text_pointer);
        println!("native-cache-retained source_layouts={source_layouts} gutter_layouts={gutters} created_layouts={created} private_before={} private_full={} private_after_source_layout_release={} private_after_gutter_release={} document_bytes={}",
            before.private, full.private, after_sources.private, after_gutters.private,
            state.visible.lock().unwrap().text.len());
        Ok(())
    }

    #[test]
    fn refresh_shortcut_dispatches_without_rebuilding_confirmed_source() -> windows::core::Result<()>
    {
        let mut fixture = status_closure_fixture(w!("SodaHiddenRefreshDispatch"))?;
        let state = &mut fixture.state;
        let requests = source_runtime_for_state(state);

        state.resize(state.frame)?;
        state.draw_rows()?;
        let text = state.visible.lock().unwrap().text.clone();
        let work = state.render_work.get();
        let key = MSG {
            hwnd: state.pane,
            message: WM_KEYDOWN,
            wParam: WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_F5.0 as usize),
            ..Default::default()
        };
        let dispatched = unsafe { shell::shortcut(&key, state.frame) };
        let command = matches!(requests.try_recv(), Ok(SourceLiveCommand::Refresh));
        let pending_status = state.action_edit_text(state.action_label)?;
        println!("refresh-dispatch pending_status={pending_status:?}");
        assert!(
            dispatched
                && command
                && pending_status.starts_with("Ready\n2 files | Working changes | a.txt +0 -0 |")
                && state.visible.lock().unwrap().text == text
                && state.render_work.get().layouts == work.layouts
                && state.render_work.get().documents == work.documents,
            "F5 must dispatch refresh without rebuilding the confirmed selected-file document"
        );
        Ok(())
    }

    #[test]
    fn ctrl_shift_r_maps_to_reset_window_position_shortcut() {
        assert_eq!(
            shell::shortcut_command(WM_KEYDOWN, 0x52, true, false, true),
            Some(shell::RESET_POSITION)
        );
        assert_eq!(
            shell::shortcut_command(WM_KEYDOWN, 0x52, true, true, true),
            None
        );
        assert_eq!(
            shell::shortcut_command(WM_KEYDOWN, 0x52, true, false, false),
            None
        );
    }

    #[test]
    fn ctrl_f_and_f3_map_to_in_file_find_shortcuts() {
        let f3 = windows::Win32::UI::Input::KeyboardAndMouse::VK_F3.0 as usize;
        assert_eq!(
            shell::shortcut_command(WM_KEYDOWN, 0x46, true, false, false),
            Some(shell::FIND_IN_FILE)
        );
        assert_eq!(
            shell::shortcut_command(WM_KEYDOWN, 0x46, true, false, true),
            None
        );
        assert_eq!(
            shell::shortcut_command(WM_KEYDOWN, 0x46, true, true, false),
            None
        );
        assert_eq!(
            shell::shortcut_command(WM_KEYDOWN, f3, false, false, false),
            Some(shell::FIND_NEXT)
        );
        assert_eq!(
            shell::shortcut_command(WM_KEYDOWN, f3, false, false, true),
            Some(shell::FIND_PREVIOUS)
        );
        assert_eq!(
            shell::shortcut_command(WM_KEYDOWN, f3, true, false, false),
            None
        );
        assert_eq!(
            shell::shortcut_command(WM_KEYDOWN, f3, false, true, false),
            None
        );
    }

    fn attach_find_bar_controls(fixture: &mut RecoveryFixture) -> windows::core::Result<()> {
        let frame = fixture.state.frame;
        // SAFETY: Temporarily detach GWLP_USERDATA while mutating `fixture.state` so no
        // Win32 callback can alias `&mut State`, then restore the pointer before subclassing.
        unsafe {
            let saved_userdata = GetWindowLongPtrW(frame, GWLP_USERDATA);
            SetWindowLongPtrW(frame, GWLP_USERDATA, 0);
            let instance = GetModuleHandleW(None)?.into();
            let hidden_child = |class, title, id: usize, style| {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class,
                    title,
                    WS_CHILD | style,
                    0,
                    0,
                    0,
                    0,
                    Some(frame),
                    Some(HMENU(id as *mut c_void)),
                    Some(instance),
                    None,
                )
            };
            let result = (|| -> windows::core::Result<()> {
                let state = &mut fixture.state;
                state.chrome.find_field = hidden_child(
                    w!("STATIC"),
                    w!(""),
                    shell::FIND_FIELD,
                    WINDOW_STYLE(0x010d) | WS_CLIPSIBLINGS,
                )?;
                state.chrome.find_input = hidden_child(
                    w!("EDIT"),
                    w!(""),
                    shell::FIND_INPUT,
                    WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                )?;
                state.chrome.find_status = hidden_child(
                    w!("STATIC"),
                    w!(""),
                    shell::FIND_STATUS,
                    WINDOW_STYLE(0x0202),
                )?;
                state.chrome.find_case = hidden_child(
                    w!("BUTTON"),
                    w!("Match case"),
                    shell::FIND_CASE,
                    WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                )?;
                state.chrome.find_prev = hidden_child(
                    w!("BUTTON"),
                    w!("Previous match"),
                    shell::FIND_PREVIOUS,
                    WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                )?;
                state.chrome.find_next = hidden_child(
                    w!("BUTTON"),
                    w!("Next match"),
                    shell::FIND_NEXT,
                    WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                )?;
                state.chrome.find_close = hidden_child(
                    w!("BUTTON"),
                    w!("Close find bar"),
                    shell::FIND_CLOSE,
                    WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                )?;
                Ok(())
            })();
            SetWindowLongPtrW(frame, GWLP_USERDATA, saved_userdata);
            result?;
        }
        fixture.state.install_find_input_subclass();
        Ok(())
    }

    #[test]
    fn find_in_file_opens_searches_navigates_expands_folds_and_closes() -> windows::core::Result<()>
    {
        let mut fixture = status_closure_fixture(w!("SodaHiddenFindInFile"))?;
        attach_find_bar_controls(&mut fixture)?;
        let state = &fixture.state;

        let mut old_text = String::new();
        let mut new_text = String::new();
        let mut rows = Vec::new();
        let mut old_off = 0usize;
        let mut new_off = 0usize;
        for i in 0..40usize {
            let line = if i == 10 {
                "hidden NEEDLE inside fold\n".to_owned()
            } else {
                format!("context line {i}\n")
            };
            let o_span = soda_ui_contract::SourceLine {
                number: i + 1,
                start: soda_ui_contract::Utf8Offset(old_off),
                end: soda_ui_contract::Utf8Offset(old_off + line.len()),
            };
            let n_span = soda_ui_contract::SourceLine {
                number: i + 1,
                start: soda_ui_contract::Utf8Offset(new_off),
                end: soda_ui_contract::Utf8Offset(new_off + line.len()),
            };
            old_text.push_str(&line);
            new_text.push_str(&line);
            old_off += line.len();
            new_off += line.len();
            rows.push(soda_ui_contract::DisplayRow {
                kind: RowKind::Context,
                old: Some(o_span),
                new: Some(n_span),
            });
        }
        let del_line = "old needle line\n";
        let ins_line = "new needle line\n";
        let del_span = soda_ui_contract::SourceLine {
            number: 41,
            start: soda_ui_contract::Utf8Offset(old_off),
            end: soda_ui_contract::Utf8Offset(old_off + del_line.len()),
        };
        old_text.push_str(del_line);
        let ins_span = soda_ui_contract::SourceLine {
            number: 41,
            start: soda_ui_contract::Utf8Offset(new_off),
            end: soda_ui_contract::Utf8Offset(new_off + ins_line.len()),
        };
        new_text.push_str(ins_line);
        new_off += ins_line.len();
        rows.push(soda_ui_contract::DisplayRow {
            kind: RowKind::Delete,
            old: Some(del_span),
            new: None,
        });
        rows.push(soda_ui_contract::DisplayRow {
            kind: RowKind::Insert,
            old: None,
            new: Some(ins_span),
        });
        // Add enough trailing inserted lines so the vertical scrollbar is already present
        // before opening the find bar; opening it is then a pure height-only resize.
        for extra in 0..30usize {
            let line = format!("trailing line {extra}\n");
            let span = soda_ui_contract::SourceLine {
                number: 42 + extra,
                start: soda_ui_contract::Utf8Offset(new_off),
                end: soda_ui_contract::Utf8Offset(new_off + line.len()),
            };
            new_off += line.len();
            new_text.push_str(&line);
            rows.push(soda_ui_contract::DisplayRow {
                kind: RowKind::Insert,
                old: None,
                new: Some(span),
            });
        }

        *state.files.borrow_mut() = vec![TextFile {
            path: "src/search.rs".to_owned(),
            status: Some(soda_ui_contract::FileStatus::Modified),
            notice: None,
            old: TextSnapshot::new(old_text),
            new: TextSnapshot::new(new_text),
            rows,
        }];
        state.selected.set(0);
        state.all_lines.set(false);
        state.split.set(true);
        state.resize(state.frame)?;
        state.draw_rows()?;
        state.draw_rows()?;

        let mut closed_pane = RECT::default();
        unsafe { GetWindowRect(state.pane, &mut closed_pane)? };
        let projections_before_open = state.render_work.get().source_projections;
        let tokens_before_open = state.render_work.get().tokenizations;

        // Open find bar via WM_COMMAND (Ctrl+F).
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_IN_FILE)),
                None,
            );
        }
        assert!(state.find.borrow().open);
        let mut open_pane = RECT::default();
        unsafe { GetWindowRect(state.pane, &mut open_pane)? };
        assert!(
            open_pane.top > closed_pane.top,
            "docked find bar must shift the diff pane down without overlapping line 1"
        );
        // Height-only resize on open must hit the MeasuredPaint cache (no document re-measurement or re-tokenization).
        state.draw_rows()?;
        assert_eq!(
            state.render_work.get().source_projections,
            projections_before_open
        );
        assert_eq!(state.render_work.get().tokenizations, tokens_before_open);

        // Type query into find_input; EN_CHANGE picks the first match at/after the visible viewport (row 40 -> "2 of 3").
        let needle: Vec<u16> = "needle".encode_utf16().chain([0]).collect();
        unsafe {
            SetWindowTextW(state.chrome.find_input, PCWSTR(needle.as_ptr()))?;
        }
        assert_eq!(state.find.borrow().matches.len(), 3);
        assert_eq!(state.action_edit_text(state.chrome.find_status)?, "2 of 3");

        // Next steps to row 41 ("3 of 3"), then wraps to folded row 10 ("1 of 3") and expands its fold.
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_NEXT)),
                None,
            );
        }
        assert_eq!(state.action_edit_text(state.chrome.find_status)?, "3 of 3");
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_NEXT)),
                None,
            );
        }
        assert_eq!(state.action_edit_text(state.chrome.find_status)?, "1 of 3");
        // Row 10 was folded; navigating to it must expand its fold so it is presented in visible.rows.
        assert!(
            state
                .visible
                .lock()
                .unwrap()
                .rows
                .iter()
                .any(|row| row.row_index == 10),
            "jumping to a match inside a collapsed context fold must expand that fold"
        );
        // Previous wraps back to "3 of 3".
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_PREVIOUS)),
                None,
            );
        }
        assert_eq!(state.action_edit_text(state.chrome.find_status)?, "3 of 3");

        // Toggle Match Case: excludes uppercase "NEEDLE" on row 20, leaving 2 matches.
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_CASE)),
                None,
            );
        }
        assert!(state.find.borrow().case_sensitive);
        assert_eq!(state.find.borrow().matches.len(), 2);

        // Close find bar via FIND_CLOSE (Esc) and verify pane restores its original top.
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_CLOSE)),
                None,
            );
        }
        assert!(!state.find.borrow().open);
        let mut reopened_closed_pane = RECT::default();
        unsafe { GetWindowRect(state.pane, &mut reopened_closed_pane)? };
        assert_eq!(reopened_closed_pane.top, closed_pane.top);
        Ok(())
    }

    #[test]
    fn find_in_file_seeds_from_single_line_selection_and_updates_on_file_switch(
    ) -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenFindSeed"))?;
        attach_find_bar_controls(&mut fixture)?;
        let state = &fixture.state;

        let first = whitespace_file("", "alpha beta\n");
        let second = whitespace_file("", "gamma beta beta\n");
        *state.files.borrow_mut() = vec![first, second];
        state.selected.set(0);
        state.all_lines.set(true);
        state.split.set(false);
        state.resize(state.frame)?;
        state.draw_rows()?;

        let (start, end, side) = {
            let runs = state.layouts.borrow();
            let run = runs.iter().find(|r| r.selectable).unwrap();
            let body = run.body_bounds();
            // Select "beta" inside "alpha beta".
            (body.start + 6, body.start + 10, run.side)
        };
        state.visible.lock().unwrap().selection = Some(Selection {
            start,
            end,
            side,
            whole_source: false,
        });

        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_IN_FILE)),
                None,
            );
        }
        assert_eq!(state.action_edit_text(state.chrome.find_input)?, "beta");
        assert_eq!(state.action_edit_text(state.chrome.find_status)?, "1 of 1");

        // Switch to the second file and re-present; find matches must recompute for file 2.
        state.selected.set(1);
        state.replace_presentation()?;
        assert_eq!(state.find.borrow().matches.len(), 2);
        assert_eq!(state.action_edit_text(state.chrome.find_status)?, "1 of 2");
        Ok(())
    }

    #[test]
    fn find_in_file_paints_match_and_active_highlights_to_d2d_dib() -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaFindPixels"))?;
        attach_find_bar_controls(&mut fixture)?;
        let state = &fixture.state;
        *state.files.borrow_mut() = vec![whitespace_file(
            "first token\nsecond token\n",
            "first token\nsecond token\n",
        )];
        state.selected.set(0);
        state.all_lines.set(true);
        state.split.set(false);
        state.visible.lock().unwrap().selection = None;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let plain = software_pixels(state)?;

        // Open find without resizing frame height differences into the pixel buffer check:
        // compare after setting find open with empty query vs non-empty query.
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_IN_FILE)),
                None,
            );
        }
        let empty_open = software_pixels(state)?;
        let query: Vec<u16> = "token".encode_utf16().chain([0]).collect();
        unsafe {
            SetWindowTextW(state.chrome.find_input, PCWSTR(query.as_ptr()))?;
        }
        let first_active = software_pixels(state)?;
        assert_ne!(
            first_active, empty_open,
            "active and inactive find highlights must paint visible highlight pixels"
        );
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_NEXT)),
                None,
            );
        }
        let second_active = software_pixels(state)?;
        assert_ne!(
            second_active, first_active,
            "stepping to the next match must move the active highlight"
        );
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_CLOSE)),
                None,
            );
        }
        assert_eq!(
            software_pixels(state)?,
            plain,
            "closing find bar must restore original unhighlighted pixels"
        );
        Ok(())
    }

    #[test]
    fn cached_scroll_work_counts_and_full_document_stay_stable() -> windows::core::Result<()> {
        let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenCacheWorkCounts"))?;
        let state = &fixture.state;
        cached_scroll_source_workload(state);
        state.render_work.set(RenderWork::default());
        state.draw_rows()?;
        let cold = state.render_work.get();
        let source_bytes = {
            let files = state.files.borrow();
            let file = &files[state.selected.get()];
            file.old.text().len() + file.new.text().len()
        };
        assert!(cold.layouts >= state.layouts.borrow().len());
        assert_eq!(cold.tokenizations, 2);
        assert_eq!(cold.token_bytes, source_bytes);
        assert_eq!(cold.source_projections, 1);
        assert_eq!(cold.documents, 1);
        let snapshot = state.visible.lock().unwrap();
        let text = snapshot.text.as_ptr();
        let rows = snapshot.rows.as_ptr();
        let bodies = snapshot.bodies.as_ptr();
        let lines = snapshot.lines.as_ptr();
        drop(snapshot);
        for position in [state.max_scroll(), 0] {
            let before = state.render_work.get();
            state.set_scroll(position)?;
            state.draw_rows()?;
            let after = state.render_work.get();
            assert_eq!(
                RenderWork {
                    painted_rows: before.painted_rows,
                    ..after
                },
                before
            );
            let snapshot = state.visible.lock().unwrap();
            assert_eq!(snapshot.text.as_ptr(), text);
            assert_eq!(snapshot.rows.as_ptr(), rows);
            assert_eq!(snapshot.bodies.as_ptr(), bodies);
            assert_eq!(snapshot.lines.as_ptr(), lines);
            drop(snapshot);
            assert_eq!(state.painted_file_title(), "src/main.rs");
            println!("cached-scroll-counters cold={cold:?} before={before:?} after={after:?}");
        }
        Ok(())
    }

    #[test]
    fn cached_scroll_remeasures_content_geometry_theme_and_recovery_epochs(
    ) -> windows::core::Result<()> {
        let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenCacheInvalidations"))?;
        let state = &fixture.state;
        state.files.borrow_mut()[0].path = "first.rs".into();
        state.files.borrow_mut()[1].path = "second.rs".into();
        state.files.borrow_mut()[0].rows[39].kind = RowKind::Insert;
        state.files.borrow_mut()[1].rows[39].kind = RowKind::Insert;

        state.draw_rows()?;
        assert_eq!(
            state.selected.get(),
            0,
            "initial measurement keeps the first file selected"
        );
        for epoch in 0..8 {
            let old = state.layouts.borrow()[0].layout.clone();
            let before = state.render_work.get();
            match epoch {
                0 => state.split.set(false),
                1 => state.all_lines.set(false),
                2 => state.theme.set(shell::Theme::Light),
                3 => {
                    state.dpi_x.set(120);
                    state.dpi_y.set(120);
                }
                4 => {
                    // SAFETY: Resize only this test's invisible pane.
                    unsafe { MoveWindow(state.pane, 0, 0, 360, 200, false)? };
                }
                5 => {
                    let mut files = state.files.borrow_mut();
                    let file = &mut files[0];
                    file.new = TextSnapshot::new(file.new.text().replacen("line", "text", 1));
                    drop(files);
                    state.replace_presentation()?;
                }
                6 => {
                    state.live_generation.set(state.live_generation.get() + 1);
                    state.replace_presentation()?;
                }
                7 => {
                    state.live_source_identity.replace(SourceIdentity::History {
                        oid: "cache-owner-epoch".into(),
                    });
                    state
                        .live_binding_revision
                        .set(state.live_binding_revision.get() + 1);
                    state
                        .live_inventory_revision
                        .set(state.live_inventory_revision.get() + 1);
                    state.live_generation.set(state.live_generation.get() + 1);
                }
                _ => unreachable!(),
            }
            state.draw_rows()?;
            assert_ne!(state.layouts.borrow()[0].layout.as_raw(), old.as_raw());
            assert_eq!(state.render_work.get().documents, before.documents + 1);
            assert_eq!(
                state.selected.get(),
                0,
                "selection changed at cache epoch {epoch}"
            );
            assert_eq!(state.painted_file_title(), "first.rs");
            let rebuilt = state.layouts.borrow()[0].layout.clone();
            let work = state.render_work.get();
            state.draw_rows()?;
            assert_eq!(state.layouts.borrow()[0].layout.as_raw(), rebuilt.as_raw());
            assert_eq!(
                RenderWork {
                    painted_rows: work.painted_rows,
                    ..state.render_work.get()
                },
                work
            );
        }
        let folded_rows = state.visible.lock().unwrap().rows.len();
        assert_eq!(state.fold_bounds.borrow()[0].range, 0..29);
        state.expand_fold(0)?;
        state.draw_rows()?;
        assert!(state.visible.lock().unwrap().rows.len() > folded_rows);
        assert!(state.visible.lock().unwrap().text.contains("line"));
        state
            .end_draw_fault
            .set(Some(windows::Win32::Foundation::D2DERR_RECREATE_TARGET));
        assert!(state.draw_rows()?);
        state.draw_rows()?;
        let recovered = state.layouts.borrow()[0].layout.clone();
        state.draw_rows()?;
        assert_eq!(
            state.layouts.borrow()[0].layout.as_raw(),
            recovered.as_raw()
        );
        assert!(fixture
            .diagnostics
            .borrow()
            .iter()
            .any(|line| line.contains("recreated frame presented successfully")));
        Ok(())
    }

    fn cached_scroll_source_workload(state: &State) {
        use soda_ui_contract::{DisplayRow, SourceLine};
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let sources = [
            (
                "src/main.rs",
                std::fs::read_to_string(manifest_dir.join("../src/main.rs")).unwrap(),
            ),
            (
                "Cargo.lock",
                std::fs::read_to_string(manifest_dir.join("../Cargo.lock")).unwrap(),
            ),
        ];
        *state.files.borrow_mut() = sources
            .into_iter()
            .map(|(path, source)| {
                let mut offset = 0;
                let rows = source
                    .split_inclusive('\n')
                    .enumerate()
                    .map(|(index, line)| {
                        let span = SourceLine {
                            number: index + 1,
                            start: Utf8Offset(offset),
                            end: Utf8Offset(offset + line.len()),
                        };
                        offset += line.len();
                        DisplayRow {
                            kind: RowKind::Context,
                            old: Some(span),
                            new: Some(span),
                        }
                    })
                    .collect();
                TextFile {
                    path: path.to_owned(),
                    status: None,
                    old: TextSnapshot::new(source.to_owned()),
                    new: TextSnapshot::new(source.to_owned()),
                    notice: None,
                    rows,
                }
            })
            .collect();

        state.scroll_y.set(0);
        state.dpi_x.set(120);
        state.dpi_y.set(120);
        state.presentation.set(state.presentation.get() + 1);
    }

    fn cached_scroll_hidden_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
        let mut fixture = recovery_fixture_visibility(name, false)?;
        let state = &mut fixture.state;
        state.selected.set(0);
        // SAFETY: Only an invisible child toolbar of this hidden fixture is created.
        unsafe {
            use windows::Win32::UI::Controls::*;
            InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_BAR_CLASSES,
            })
            .ok()?;
            state.toolbar = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                TOOLBARCLASSNAMEW,
                None,
                WS_CHILD,
                0,
                0,
                1,
                1,
                Some(state.frame),
                None,
                None,
                None,
            )?;
            shell::populate_toolbar(state.toolbar, false)?;
        }
        Ok(fixture)
    }

    #[test]
    fn cached_scroll_reuses_real_measured_source_layouts_both_directions(
    ) -> windows::core::Result<()> {
        let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenCachedScrollGuard"))?;
        let state = &fixture.state;
        cached_scroll_source_workload(state);
        let cold = std::time::Instant::now();
        state.draw_rows()?;
        let cold_elapsed = cold.elapsed();
        let retained: Vec<_> = state
            .layouts
            .borrow()
            .iter()
            .map(|run| run.layout.clone())
            .collect();
        let document_size = state.visible.lock().unwrap().text.len();
        let logical_rows = state.files.borrow()[state.selected.get()].rows.len();
        let positions = [state.max_scroll(), 0];
        let mut reused = Vec::new();
        for position in positions {
            let warm = std::time::Instant::now();
            state.set_scroll(position)?;
            state.draw_rows()?;
            let current = state.layouts.borrow();
            let same = current.len() == retained.len()
                && current
                    .iter()
                    .zip(&retained)
                    .all(|(run, layout)| run.layout.as_raw() == layout.as_raw());
            reused.push(same);
            println!(
                "cached-scroll-workload files=1 logical_rows={logical_rows} measured_runs={} document_bytes={document_size} viewport_px=640x200 dpi=120 mode=split/all-lines cold_us={} scroll_us={} position={} range={:?} reused={same}",
                retained.len(), cold_elapsed.as_micros(), warm.elapsed().as_micros(),
                state.scroll_y.get(), state.visible.lock().unwrap().range,
            );
        }
        assert_eq!(
            reused,
            vec![true, true],
            "scroll must reuse the actual measured DirectWrite layouts in both directions"
        );
        Ok(())
    }

    #[test]
    fn renderer_context_exposes_a_counted_expansion_target() -> windows::core::Result<()> {
        let fixture = recovery_fixture(w!("SodaRendererContextGuard"))?;
        let state = &fixture.state;
        state.files.borrow_mut()[1].rows[39].kind = RowKind::Insert;
        state.all_lines.set(false);
        assert!(
            state.visible_text().contains("29 unchanged lines"),
            "Changes must expose the actual omitted-context count, not silently drop source rows"
        );
        Ok(())
    }

    #[test]
    fn cached_scroll_hidden_fixture_populates_canonical_toolbar_string_pool(
    ) -> windows::core::Result<()> {
        let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenToolbarPool"))?;
        let toolbar = fixture.state.toolbar;
        // SAFETY: The test STA owns the child toolbar for the duration of these synchronous queries.
        unsafe {
            use windows::Win32::UI::Controls::{
                TBBUTTONINFOW, TBIF_TEXT, TB_BUTTONCOUNT, TB_GETBUTTONTEXTW, TB_SETBUTTONINFOW,
            };
            let count = SendMessageW(toolbar, TB_BUTTONCOUNT, None, None).0 as usize;
            assert_eq!(count, shell::TOOLBAR.len());
            for &(command, expected) in shell::TOOLBAR {
                if command == 0 || command == shell::FLEX_SPACE {
                    continue;
                }
                let len = SendMessageW(toolbar, TB_GETBUTTONTEXTW, Some(WPARAM(command)), None).0;
                assert!(
                    len >= 0,
                    "toolbar button {command} must have an allocated comctl32 string-pool entry"
                );
                let mut buffer = vec![0u16; len as usize + 1];
                let copied = SendMessageW(
                    toolbar,
                    TB_GETBUTTONTEXTW,
                    Some(WPARAM(command)),
                    Some(LPARAM(buffer.as_mut_ptr() as isize)),
                )
                .0;
                assert_eq!(copied, len);
                assert_eq!(String::from_utf16_lossy(&buffer[..len as usize]), expected);
            }
            for text in ["1 / 1", "2 / 14", "12 / 120"] {
                let mut wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
                let info = TBBUTTONINFOW {
                    cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
                    dwMask: TBIF_TEXT,
                    pszText: windows::core::PWSTR(wide.as_mut_ptr()),
                    ..Default::default()
                };
                assert_ne!(
                    SendMessageW(
                        toolbar,
                        TB_SETBUTTONINFOW,
                        Some(WPARAM(shell::CHANGE_POSITION)),
                        Some(LPARAM(&info as *const _ as isize)),
                    )
                    .0,
                    0
                );
            }
        }
        Ok(())
    }

    fn software_pixels(state: &State) -> windows::core::Result<Vec<u32>> {
        let mut rect = RECT::default();
        unsafe {
            GetClientRect(state.pane, &mut rect)?;
        }
        let width = rect.right as u32;
        let height = rect.bottom as u32;
        let info = windows::Win32::Graphics::Gdi::BITMAPINFO {
            bmiHeader: windows::Win32::Graphics::Gdi::BITMAPINFOHEADER {
                biSize: std::mem::size_of::<windows::Win32::Graphics::Gdi::BITMAPINFOHEADER>()
                    as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: windows::Win32::Graphics::Gdi::BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let (memory, bitmap, previous, dib_pixels) = unsafe {
            use windows::Win32::Graphics::Gdi::{
                CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject,
                DIB_RGB_COLORS,
            };
            let memory = CreateCompatibleDC(None);
            if memory.0.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            let mut pixels = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0) {
                Ok(bitmap) => bitmap,
                Err(error) => {
                    DeleteDC(memory).ok()?;
                    return Err(error);
                }
            };
            if pixels.is_null() {
                DeleteObject(bitmap.into()).ok()?;
                DeleteDC(memory).ok()?;
                return Err(windows::core::Error::from_thread());
            }
            let previous = SelectObject(memory, windows::Win32::Graphics::Gdi::HGDIOBJ(bitmap.0));
            if previous.0.is_null() {
                DeleteObject(bitmap.into()).ok()?;
                DeleteDC(memory).ok()?;
                return Err(windows::core::Error::from_thread());
            }
            (memory, bitmap, previous, pixels)
        };
        let render_result = (|| -> windows::core::Result<Vec<u32>> {
            let properties = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: windows::Win32::Graphics::Direct2D::D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: windows::Win32::Graphics::Direct2D::Common::D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode:
                        windows::Win32::Graphics::Direct2D::Common::D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: windows::Win32::Graphics::Direct2D::D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: windows::Win32::Graphics::Direct2D::D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let target = unsafe { state.draw.CreateDCRenderTarget(&properties)? };
            unsafe {
                target.BindDC(memory, &rect)?;
            }
            state
                .test_render_target
                .replace(Some(target.cast::<ID2D1RenderTarget>()?));
            state.measured_paint.replace(None);
            state.draw_rows()?;
            // SAFETY: The DIB section owns this width*height*32 buffer until bitmap deletion.
            Ok(unsafe {
                std::slice::from_raw_parts(
                    dib_pixels.cast::<u32>(),
                    width as usize * height as usize,
                )
                .to_vec()
            })
        })();
        drop(state.test_render_target.borrow_mut().take());
        let cleanup: windows::core::Result<()> = unsafe {
            use windows::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, SelectObject};
            let restore_failed = SelectObject(memory, previous).0.is_null();
            let delete_bitmap = DeleteObject(bitmap.into()).ok();
            let delete_memory = DeleteDC(memory).ok();
            if restore_failed {
                return Err(windows::core::Error::from_thread());
            }
            delete_bitmap?;
            delete_memory?;
            Ok(())
        };
        let pixels = render_result?;
        cleanup?;
        Ok(pixels)
    }

    #[test]
    fn show_whitespace_paints_source_markers_to_a_d2d_dib() -> windows::core::Result<()> {
        let fixture = status_closure_fixture(w!("SodaWhitespacePixels"))?;
        let state = &fixture.state;
        *state.files.borrow_mut() = vec![whitespace_file("α😀\tb c\r\n\n", "α😀\tb c\r\n\n")];
        state.visible.lock().unwrap().selection = None;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let plain = software_pixels(state)?;
        assert!(
            plain == software_pixels(state)?,
            "unchanged software source paint is deterministic"
        );
        // SAFETY: Only this fixture's owned frame receives the command.
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::SHOW_WHITESPACE)),
                None,
            );
        }
        let marked = software_pixels(state)?;
        let layouts = state.layouts.borrow();
        let run = layouts
            .iter()
            .find(|run| run.side && run.terminator == "\r\n")
            .unwrap();
        let scale_x = state.dpi_x.get() as f32 / 96.0;
        let scale_y = state.dpi_y.get() as f32 / 96.0;
        let mut pane = RECT::default();
        unsafe { GetClientRect(state.pane, &mut pane)? };
        // The fixture's tab and space follow three and five original UTF-16 units.
        let mut regions = Vec::new();
        for position in [3, 5] {
            let (mut x, mut y) = (0.0, 0.0);
            let mut hit = DWRITE_HIT_TEST_METRICS::default();
            unsafe {
                run.layout
                    .HitTestTextPosition(position, false, &mut x, &mut y, &mut hit)?;
            }
            regions.push((run.x + x, run.y + y, hit.width, hit.height));
        }
        for run in layouts.iter().filter(|run| run.side) {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe { run.layout.GetMetrics(&mut metrics)? };
            regions.push((
                run.x + metrics.widthIncludingTrailingWhitespace,
                run.y,
                run.height,
                run.height,
            ));
        }
        for (x, y, width, height) in regions {
            let left = (x * scale_x).floor() as usize;
            let right = ((x + width) * scale_x).ceil() as usize;
            let top = (y * scale_y).floor() as usize;
            let bottom = ((y + height) * scale_y).ceil() as usize;
            assert!(
                (top..bottom).any(|y| (left..right).any(|x| {
                    let offset = y * pane.right as usize + x;
                    plain[offset] != marked[offset]
                })),
                "each tab, space and line ending, including the empty line, has visible marker ink"
            );
        }
        drop(layouts);
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::SHOW_WHITESPACE)),
                None,
            );
        }
        assert!(
            software_pixels(state)? == plain,
            "turning Show whitespace off restores the original paint"
        );
        Ok(())
    }

    #[test]
    fn whitespace_controls_copy_exact_original_sources() -> Result<(), String> {
        let _clipboard = clipboard_test_guard();
        with_renderer(|state| {
            let old = "let café = \"😀\";\r\n\tkeep();\r\n";
            let new = "let café=\"😀\";\n    keep();\n";
            *state.files.borrow_mut() = vec![whitespace_file(old, new)];
            state.selected.set(0);
            unsafe {
                for command in [
                    shell::IGNORE_WHITESPACE,
                    shell::SHOW_WHITESPACE,
                    shell::SPLIT,
                ] {
                    SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(command)), None);
                }
            }
            state.draw_rows()?;
            for (side, expected) in [(false, old), (true, new)] {
                state.active_side.set(side);
                state.select_all()?;
                state.copy_selection()?;
                assert_eq!(native_clipboard_text(state.pane)?, expected);
                let selection = state.visible.lock().unwrap().selection.map(|selection| {
                    (
                        selection.start,
                        selection.end,
                        selection.side,
                        selection.whole_source,
                    )
                });
                unsafe {
                    SendMessageW(
                        state.frame,
                        WM_COMMAND,
                        Some(WPARAM(shell::SHOW_WHITESPACE)),
                        None,
                    );
                }
                state.draw_rows()?;
                state.copy_selection()?;
                assert_eq!(
                    (
                        native_clipboard_text(state.pane)?,
                        state.visible.lock().unwrap().selection.map(|selection| {
                            (
                                selection.start,
                                selection.end,
                                selection.side,
                                selection.whole_source,
                            )
                        })
                    ),
                    (expected.to_owned(), selection),
                    "marker repaint preserves selection and exact source copy"
                );
            }
            Ok(())
        })
    }

    #[test]
    fn renderer_paints_reference_insert_fill_and_text_to_a_d2d_dib() -> windows::core::Result<()> {
        use soda_ui_contract::{DisplayRow, SourceLine};

        let fixture = recovery_fixture(w!("SodaRendererPixelOutput"))?;
        let state = &fixture.state;
        {
            let mut files = state.files.borrow_mut();
            let file = &mut files[1];
            file.old = TextSnapshot::new("version = \"1.0.17\"\n".into());
            file.new = TextSnapshot::new("version = \"1.0.12\"\n".into());
            file.rows = vec![
                DisplayRow {
                    kind: RowKind::Delete,
                    old: Some(SourceLine {
                        number: 1,
                        start: Utf8Offset(0),
                        end: Utf8Offset(file.old.text().len()),
                    }),
                    new: None,
                },
                DisplayRow {
                    kind: RowKind::Insert,
                    old: None,
                    new: Some(SourceLine {
                        number: 1,
                        start: Utf8Offset(0),
                        end: Utf8Offset(file.new.text().len()),
                    }),
                },
            ];
        }
        state.scroll_y.set(0);
        state.presentation.set(state.presentation.get() + 1);
        let mut rect = RECT::default();
        unsafe { GetClientRect(state.pane, &mut rect)? };
        let width = rect.right as u32;
        let height = rect.bottom as u32;
        let pixels = software_pixels(state)?;
        let paint = state
            .measured_paint
            .borrow()
            .clone()
            .ok_or_else(|| invalid_text("native test paint is absent"))?;
        let (column_x, column_width, top, bottom) = paint
            .rows
            .iter()
            .find_map(|row| match &row.kind {
                RowPaintKind::Source {
                    kind: RowKind::Insert,
                    column_x,
                    column_width,
                    ..
                } => Some((*column_x, *column_width, row.top, row.bottom)),
                _ => None,
            })
            .ok_or_else(|| invalid_text("native inserted source row is absent"))?;
        let scale_x = state.dpi_x.get() as f32 / 96.0;
        let scale_y = state.dpi_y.get() as f32 / 96.0;
        let offset = state.scroll_y.get() as f32 * 96.0 / state.dpi_y.get() as f32;
        let fill_x = ((column_x + column_width / 2.0) * scale_x).floor() as usize;
        let fill_y = (((top + bottom) / 2.0 - offset) * scale_y).floor() as usize;
        assert!(fill_x < width as usize && fill_y < height as usize);
        // The approved sketch specifies CSS #34311c for inserted rows.
        let expected_fill = 0x0034_311c;
        assert_eq!(
            pixels[fill_y * width as usize + fill_x] & 0x00ff_ffff,
            expected_fill,
            "the inserted source row must paint its reference fill"
        );
        let text_left = ((column_x + 8.0) * scale_x).floor() as usize;
        let text_right = ((column_x + column_width) * scale_x).ceil() as usize;
        let text_top = ((top - offset) * scale_y).floor() as usize;
        let text_bottom = ((bottom - offset) * scale_y).ceil() as usize;
        let text_pixels = (text_top..text_bottom)
            .map(|y| {
                pixels[y * width as usize + text_left..y * width as usize + text_right]
                    .iter()
                    .filter(|pixel| **pixel & 0x00ff_ffff != expected_fill)
                    .count()
            })
            .sum::<usize>();
        assert!(
            text_pixels > 0,
            "the inserted source row must paint text over the reference fill"
        );
        let layouts = state.layouts.borrow();
        let mut word_pixels = Vec::new();
        for (side, text, fill) in [(false, "17", 0x0062_3039), (true, "12", 0x0057_5025)] {
            let run = layouts
                .iter()
                .find(|run| run.side == side && run.selectable)
                .expect("the replacement source side is painted");
            let start = run.start + run.body + run.text.text()[run.body..].find(text).unwrap();
            let hit = run.rectangles(start, start + text.len())?[0];
            let left = (hit.left * scale_x).ceil() as usize;
            let right = ((hit.left + hit.width) * scale_x).floor() as usize;
            let top = ((hit.top - offset) * scale_y).ceil() as usize;
            let bottom = ((hit.top + hit.height - offset) * scale_y).floor() as usize;
            word_pixels.push((top..bottom).any(|y| {
                pixels[y * width as usize + left..y * width as usize + right]
                    .iter()
                    .any(|pixel| pixel & 0x00ff_ffff == fill)
            }));
        }
        // Changed words use stronger red/amber fills than their source rows.
        assert_eq!(word_pixels, [true, true]);
        Ok(())
    }

    fn with_renderer(
        check: impl FnOnce(&State) -> windows::core::Result<()>,
    ) -> Result<(), String> {
        with_source_renderer(None, check)
    }

    fn with_source_renderer(
        live: Option<SourceRuntime>,
        check: impl FnOnce(&State) -> windows::core::Result<()>,
    ) -> Result<(), String> {
        use soda_ui_contract::{DisplayRow, SourceLine};
        let mut text = String::new();
        let mut rows = Vec::new();
        for number in 1..=80 {
            let start = text.len();
            text.push_str(&format!(
                "\tlet value_{number} = \"世界 e\u{301}😀\"; // source {number}\r\n"
            ));
            let span = SourceLine {
                number,
                start: Utf8Offset(start),
                end: Utf8Offset(text.len()),
            };
            rows.push(DisplayRow {
                kind: if number == 40 {
                    RowKind::Insert
                } else {
                    RowKind::Context
                },
                old: Some(span),
                new: Some(span),
            });
        }
        let file = TextFile {
            path: "src/demo.rs".into(),
            status: None,
            notice: None,
            old: TextSnapshot::new(text.clone()),
            new: TextSnapshot::new(text),
            rows,
        };
        let mut other = file.clone();
        other.path = "src/other.rs".into();
        with_files_renderer(vec![file, other], live, check)
    }

    fn with_files_renderer(
        files: Vec<TextFile>,
        live: Option<SourceRuntime>,
        check: impl FnOnce(&State) -> windows::core::Result<()>,
    ) -> Result<(), String> {
        unsafe extern "system" fn owned(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
            // SAFETY: EnumWindows lends the callback the caller-owned HWND output slot.
            unsafe {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let mut class = [0; 64];
                let length = GetClassNameW(hwnd, &mut class);
                if pid == std::process::id()
                    && String::from_utf16_lossy(&class[..length as usize]) == "SodaNativeReview"
                {
                    *(data.0 as *mut HWND) = hwnd;
                }
            }
            true.into()
        }
        let _desktop =
            renderer_test_resource::ActiveDesktop::reserve().map_err(|e| e.to_string())?;
        run_configured(
            "sd vdiff — captured review",
            files,
            // SAFETY: The callback locates only this process's frame and borrows its live STA State.
            || unsafe {
                let mut frame = HWND::default();
                EnumWindows(Some(owned), LPARAM(&mut frame as *mut _ as isize))
                    .map_err(|e| e.to_string())?;
                let pane = FindWindowExW(Some(frame), None, w!("SodaNativeDiffPane"), None)
                    .map_err(|e| e.to_string())?;
                let state = GetWindowLongPtrW(pane, GWLP_USERDATA) as *const State;
                if state.is_null() {
                    return Err("owned renderer state missing".into());
                }
                let result = check(&*state).map_err(|e| e.to_string());
                PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))
                    .map_err(|e| e.to_string())?;
                result
            },
            |_| Ok(()),
            live.map(LiveBridge::Sources),
            None,
            None,
        )
    }

    #[test]
    fn initial_presentation_lands_on_the_first_measured_change() -> Result<(), String> {
        use soda_ui_contract::{DisplayRow, SourceLine};
        let mut text = String::new();
        let rows = (1..=80)
            .map(|number| {
                let start = text.len();
                text.push_str(&format!(
                    "{number}: {}\n",
                    "wide wrapped source context ".repeat(60)
                ));
                let span = SourceLine {
                    number,
                    start: Utf8Offset(start),
                    end: Utf8Offset(text.len()),
                };
                DisplayRow {
                    kind: if number == 40 {
                        RowKind::Insert
                    } else {
                        RowKind::Context
                    },
                    old: Some(span),
                    new: Some(span),
                }
            })
            .collect();
        let file = TextFile {
            path: "wrapped.txt".into(),
            status: None,
            notice: None,
            old: TextSnapshot::new(text.clone()),
            new: TextSnapshot::new(text),
            rows,
        };
        with_files_renderer(vec![file], None, |state| {
            let snapshot = state.visible.lock().unwrap();
            let first = snapshot
                .rows
                .iter()
                .find(|row| row.row_index == 39)
                .unwrap();
            let expected =
                ((first.top * snapshot.pixels_per_dip).floor() as i32).clamp(0, state.max_scroll());
            assert_eq!(snapshot.scroll_y, expected);
            Ok(())
        })
    }

    #[test]
    fn change_buttons_cross_files_without_wrapping() -> Result<(), String> {
        with_renderer(|state| {
            state.files.borrow_mut()[1].rows[59].kind = RowKind::Insert;
            state.all_lines.set(true);

            state.draw_rows()?;
            let enabled = |command| unsafe {
                SendMessageW(
                    state.toolbar,
                    windows::Win32::UI::Controls::TB_ISBUTTONENABLED,
                    Some(WPARAM(command)),
                    None,
                )
                .0 != 0
            };
            let caption = |command| {
                let mut text =
                    vec![0; "Next file: src/other.rs (Shift+F7)".encode_utf16().count() + 1];
                let mut info = windows::Win32::UI::Controls::TBBUTTONINFOW {
                    cbSize: std::mem::size_of::<windows::Win32::UI::Controls::TBBUTTONINFOW>()
                        as u32,
                    dwMask: windows::Win32::UI::Controls::TBIF_TEXT,
                    pszText: windows::core::PWSTR(text.as_mut_ptr()),
                    cchText: text.len() as i32,
                    ..Default::default()
                };
                // SAFETY: The fixture owns the toolbar and the output buffer for this synchronous query.
                unsafe {
                    assert!(
                        SendMessageW(
                            state.toolbar,
                            windows::Win32::UI::Controls::TB_GETBUTTONINFOW,
                            Some(WPARAM(command)),
                            Some(LPARAM(&mut info as *mut _ as isize)),
                        )
                        .0 >= 0
                    );
                }
                String::from_utf16_lossy(&text[..text.iter().position(|unit| *unit == 0).unwrap()])
            };
            state.selected_change.set(Some(39));
            state.publish_command_state()?;
            assert!(enabled(NEXT_CHANGE_COMMAND));
            assert_eq!(caption(NEXT_CHANGE_COMMAND), "Next file: src/other.rs (F7)");
            // SAFETY: All commands target the fixture's owned frame and toolbar.
            let command = |forward| unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(if forward {
                        NEXT_CHANGE_COMMAND
                    } else {
                        PREVIOUS_CHANGE_COMMAND
                    })),
                    Some(LPARAM(state.toolbar.0 as isize)),
                );
            };
            command(true);
            assert_eq!(
                (state.selected.get(), state.selected_change.get()),
                (1, Some(39)),
                "the last change must continue at the next file's first change"
            );
            // SAFETY: The caret query borrows no native item or Rust state.
            let caret = unsafe {
                SendMessageW(
                    state.tree,
                    windows::Win32::UI::Controls::TVM_GETNEXTITEM,
                    Some(WPARAM(windows::Win32::UI::Controls::TVGN_CARET as usize)),
                    None,
                )
            };
            assert_eq!(caret.0, state.tree_items.borrow()[1].0);
            assert!(state
                .action_edit_text(state.action_label)?
                .contains("src/other.rs"));
            assert_eq!(caption(NEXT_CHANGE_COMMAND), "Next change (F7)");
            assert!(enabled(PREVIOUS_CHANGE_COMMAND));
            command(true);
            assert_eq!(state.selected_change.get(), Some(59));
            assert!(enabled(PREVIOUS_CHANGE_COMMAND));
            command(true);
            assert_eq!(
                (state.selected.get(), state.selected_change.get()),
                (1, Some(59))
            );
            command(false);
            command(false);
            assert_eq!(
                (state.selected.get(), state.selected_change.get()),
                (0, Some(39)),
                "underflow must land at the previous file's last change"
            );
            command(false);
            assert_eq!(
                (state.selected.get(), state.selected_change.get()),
                (0, Some(39))
            );
            assert_eq!(state.error.borrow().as_ref(), None);
            Ok(())
        })?;

        Ok(())
    }

    #[test]
    fn change_buttons_land_backward_after_live_adoption_and_yield_to_explicit_navigation(
    ) -> Result<(), String> {
        for line in [None, Some(70)] {
            let (runtime, requests) = source_runtime(0);
            with_source_renderer(Some(runtime), |state| {
                state.files.borrow_mut()[0].rows[59].kind = RowKind::Insert;
                let bodies = state.files.borrow().clone();
                state.rebuild_file_tree()?;
                state.all_lines.set(true);
                state.focus_file(1)?;
                let mut adopt =
                    scroll_reset_rca_adopt(state, requests.try_recv().unwrap(), &bodies);
                // The current native source actor hydrates the complete inventory.
                adopt.adopt.files = bodies.clone();
                scroll_reset_rca_queue(state, adopt);
                state.apply_live_adopt()?;
                state.draw_rows()?;
                state.navigate_change(false)?;
                assert_eq!(state.selected.get(), 0);
                let mut adopt =
                    scroll_reset_rca_adopt(state, requests.try_recv().unwrap(), &bodies);
                adopt.adopt.files = bodies.clone();
                if let Some(line) = line {
                    adopt.adopt.destination_line = Some(line);
                    adopt.adopt.navigation_command_id = Some("explicit-cross-file-override".into());
                    adopt.navigation_row = Some(line as usize - 1);
                }
                scroll_reset_rca_queue(state, adopt);
                state.apply_live_adopt()?;
                state.draw_rows()?;
                state.complete_pending_navigation()?;
                state.draw_rows()?;
                let snapshot = state.visible.lock().unwrap();
                let row = snapshot
                    .rows
                    .iter()
                    .find(|row| {
                        row.file == 0 && row.row_index == line.map_or(59, |line| line as usize - 1)
                    })
                    .unwrap();
                let expected = ((row.top * snapshot.pixels_per_dip).floor() as i32)
                    .clamp(0, state.max_scroll());
                assert_eq!(snapshot.scroll_y, expected, "explicit line {line:?}");
                if line.is_none() {
                    assert_eq!(state.selected_change.get(), Some(59));
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn change_buttons_follow_filtered_hierarchy_and_skip_unchanged_files() -> Result<(), String> {
        with_renderer(|state| {
            let template = state.files.borrow()[0].clone();
            *state.files.borrow_mut() = [
                "src/first.rs",
                "other/changed.rs",
                "src/unchanged.rs",
                "src/last.rs",
            ]
            .into_iter()
            .map(|path| {
                let mut file = template.clone();
                file.path = path.into();
                if path == "src/unchanged.rs" {
                    file.rows[39].kind = RowKind::Context;
                }
                file
            })
            .collect();
            state.rebuild_file_tree()?;
            state.replace_presentation()?;
            state.draw_rows()?;
            state.selected_change.set(Some(39));
            state.navigate_change(true)?;
            assert_eq!(
                (state.selected.get(), state.selected_change.get()),
                (3, Some(39)),
                "the next changed leaf is in the current folder, not the next inventory index"
            );
            state.navigate_file(false)?;
            assert_eq!(state.selected.get(), 2);
            state.navigate_change(true)?;
            assert_eq!(
                (state.selected.get(), state.selected_change.get()),
                (3, Some(39))
            );
            state.navigate_change(true)?;
            assert_eq!(
                (state.selected.get(), state.selected_change.get()),
                (1, Some(39))
            );
            // SAFETY: Only the fixture's owned search control receives this filter.
            unsafe { SetWindowTextW(state.chrome.search, w!("src"))? };
            state.rebuild_file_tree()?;
            state.focus_file(0)?;
            state.draw_rows()?;
            state.navigate_change(true)?;
            assert_eq!(
                (state.selected.get(), state.selected_change.get()),
                (3, Some(39))
            );
            state.navigate_change(true)?;
            assert_eq!(
                (state.selected.get(), state.selected_change.get()),
                (3, Some(39))
            );
            Ok(())
        })
    }

    #[test]
    fn new_file_lands_on_first_change_before_next_and_previous_change() -> Result<(), String> {
        with_renderer(|state| {
            state.files.borrow_mut()[1].rows[59].kind = RowKind::Insert;
            state.all_lines.set(true);
            // SAFETY: Resize only the fixture's owned frame on its UI thread.
            unsafe {
                MoveWindow(state.frame, 0, 0, 1200, 400, false)?;
            }
            state.focus_file(1)?;
            state.draw_rows()?;
            let destination = |index| {
                let snapshot = state.visible.lock().unwrap();
                let row = snapshot
                    .rows
                    .iter()
                    .find(|row| row.file == 1 && row.row_index == index)
                    .unwrap();
                ((row.top * snapshot.pixels_per_dip).floor() as i32).clamp(0, state.max_scroll())
            };
            let expected = vec![destination(39), destination(59), destination(39)];
            let mut actual = vec![state.scroll_y.get()];
            state.navigate_change(true)?;
            actual.push(state.scroll_y.get());
            state.navigate_change(false)?;
            actual.push(state.scroll_y.get());
            assert_eq!(actual, expected);
            Ok(())
        })
    }

    #[test]
    fn live_first_change_waits_for_body_and_yields_to_explicit_navigation() -> Result<(), String> {
        for line in [None, Some(70)] {
            let (runtime, requests) = source_runtime(0);
            with_source_renderer(Some(runtime), |state| {
                let bodies = state.files.borrow().clone();
                state.all_lines.set(true);
                // SAFETY: Resize only the fixture's owned frame on its UI thread.
                unsafe {
                    MoveWindow(state.frame, 0, 0, 1200, 400, false)?;
                }
                state.focus_file(1)?;
                state.draw_rows()?;
                let mut adopt =
                    scroll_reset_rca_adopt(state, requests.try_recv().unwrap(), &bodies);
                if let Some(line) = line {
                    adopt.adopt.destination_line = Some(line);
                    adopt.adopt.navigation_command_id =
                        Some("explicit-first-change-override".into());
                    adopt.navigation_row = Some(usize::try_from(line).unwrap() - 1);
                }
                scroll_reset_rca_queue(state, adopt);
                state.apply_live_adopt()?;
                state.draw_rows()?;
                state.complete_pending_navigation()?;
                state.draw_rows()?;
                state.complete_pending_navigation()?;
                state.draw_rows()?;
                let snapshot = state.visible.lock().unwrap();
                let row = snapshot
                    .rows
                    .iter()
                    .find(|row| {
                        row.file == 1
                            && row.row_index == usize::try_from(line.unwrap_or(40)).unwrap() - 1
                    })
                    .unwrap();
                let expected = ((row.top * snapshot.pixels_per_dip).floor() as i32)
                    .clamp(0, state.max_scroll());
                assert_eq!(snapshot.scroll_y, expected, "explicit line {line:?}");
                Ok(())
            })?;
        }
        Ok(())
    }

    fn source_runtime(selected: usize) -> (SourceRuntime, Receiver<SourceLiveCommand>) {
        let (commands, requests) = mpsc::channel();
        let identities = vec![
            ("src/demo.rs".to_owned(), "default".to_owned()),
            ("src/other.rs".to_owned(), "default".to_owned()),
        ];
        let runtime = SourceRuntime {
            generation: 1,
            commands,
            pending: std::sync::Arc::new(std::sync::Mutex::new(VecDeque::new())),
            active_file_identity: Some(identities[selected].clone()),
            file_identities: identities,
            sources: Vec::new(),
            source_identity: SourceIdentity::WorkingSet,
            bound_oid: None,
            binding_revision: 1,
            inventory_revision: 1,
        };
        (runtime, requests)
    }

    fn native_clipboard_text(_pane: HWND) -> windows::core::Result<String> {
        Ok(TEST_CLIPBOARD_TEXT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    #[test]
    fn select_all_copies_only_the_selected_file_source_side() -> Result<(), String> {
        let _clipboard = clipboard_test_guard();
        with_renderer(|state| {
            state.draw_rows()?;
            state.focus_file(1)?;
            state.draw_rows()?;
            put_clipboard(state.pane, "clipboard before focused source selection")?;
            state.select_all()?;
            state.copy_selection()?;
            assert_eq!(
                native_clipboard_text(state.pane)?,
                state.files.borrow()[1].new.text(),
                "Ctrl+A is the exact focused-file source side, not the aggregate document"
            );
            Ok(())
        })
    }

    #[test]
    fn split_line_ending_context_copies_exact_old_source() -> Result<(), String> {
        let _clipboard = clipboard_test_guard();
        use soda_ui_contract::{DisplayRow, SourceLine};

        with_renderer(|state| {
            {
                let mut files = state.files.borrow_mut();
                let file = &mut files[0];
                file.old = TextSnapshot::new("same\n".into());
                file.new = TextSnapshot::new("same\r\n".into());
                file.rows = vec![DisplayRow {
                    kind: RowKind::Context,
                    old: Some(SourceLine {
                        number: 1,
                        start: Utf8Offset(0),
                        end: Utf8Offset(5),
                    }),
                    new: Some(SourceLine {
                        number: 1,
                        start: Utf8Offset(0),
                        end: Utf8Offset(6),
                    }),
                }];
            }

            state.all_lines.set(true);
            // SAFETY: Commands target the fixture's owned frame on its STA.
            unsafe {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::SPLIT)), None);
            }
            state.draw_rows()?;
            state.active_side.set(false);
            state.select_all()?;
            state.copy_selection()?;
            assert_eq!(
                (
                    state
                        .visible
                        .lock()
                        .unwrap()
                        .selection
                        .map(|selection| selection.side),
                    native_clipboard_text(state.pane)?,
                ),
                (Some(false), "same\n".to_owned())
            );
            Ok(())
        })
    }

    #[test]
    fn pointer_selection_and_unpressed_move_preserve_exact_unicode_source() -> Result<(), String> {
        let _clipboard = clipboard_test_guard();
        with_renderer(|state| {
            // SAFETY: The owned frame receives its existing split command on this STA.
            unsafe {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::SPLIT)), None);
            }
            state.draw_rows()?;
            let span = "世界 e\u{301}😀";
            let scale_x = state.dpi_x.get() as f32 / 96.0;
            let scale_y = state.dpi_y.get() as f32 / 96.0;
            for side in [false, true] {
                for reverse in [false, true] {
                    let (first, last) = {
                        let layouts = state.layouts.borrow();
                        let run = layouts
                            .iter()
                            .find(|run| {
                                run.side == side
                                    && run.selectable
                                    && run.text.text()[run.body..].contains(span)
                            })
                            .ok_or_else(|| invalid_text("selection source layout missing"))?;
                        let body = TextSnapshot::new(run.text.text()[run.body..].to_owned());
                        let start = body
                            .text()
                            .find(span)
                            .ok_or_else(|| invalid_text("selection fixture span missing"))?;
                        let end = start + span.len();
                        let start_utf16 = body
                            .to_utf16(Utf8Offset(start))
                            .map_err(|error| invalid_text(error.to_string()))?
                            .0;
                        let last_char_utf16 = body
                            .to_utf16(Utf8Offset(end - "😀".len()))
                            .map_err(|error| invalid_text(error.to_string()))?
                            .0;
                        let mut first_x = 0.0;
                        let mut first_y = 0.0;
                        let mut first_metrics = DWRITE_HIT_TEST_METRICS::default();
                        let mut last_x = 0.0;
                        let mut last_y = 0.0;
                        let mut last_metrics = DWRITE_HIT_TEST_METRICS::default();
                        // SAFETY: Both offsets address the retained source layout on this STA.
                        unsafe {
                            run.layout.HitTestTextPosition(
                                u32::try_from(start_utf16)
                                    .map_err(|error| invalid_text(error.to_string()))?,
                                false,
                                &mut first_x,
                                &mut first_y,
                                &mut first_metrics,
                            )?;
                            run.layout.HitTestTextPosition(
                                u32::try_from(last_char_utf16)
                                    .map_err(|error| invalid_text(error.to_string()))?,
                                false,
                                &mut last_x,
                                &mut last_y,
                                &mut last_metrics,
                            )?;
                        }
                        if first_metrics.width <= 0.0 || last_metrics.width <= 0.0 {
                            return Err(invalid_text("selection fixture glyph width is empty"));
                        }
                        let point = |x: f32, y: f32, width: f32, height: f32, fraction: f32| {
                            (
                                ((run.x + x + width * fraction) * scale_x).round() as i32,
                                ((run.y + y + height / 2.0) * scale_y).round() as i32,
                            )
                        };
                        let start_point = point(
                            first_x,
                            first_y,
                            first_metrics.width,
                            first_metrics.height,
                            0.25,
                        );
                        let end_point = point(
                            last_x,
                            last_y,
                            last_metrics.width,
                            last_metrics.height,
                            0.75,
                        );
                        if reverse {
                            (end_point, start_point)
                        } else {
                            (start_point, end_point)
                        }
                    };
                    let packed = |point: (i32, i32)| {
                        LPARAM(((point.0 as u16 as u32) | ((point.1 as u16 as u32) << 16)) as isize)
                    };
                    state.pointer(WM_LBUTTONDOWN, WPARAM(0), packed(first))?;
                    state.pointer(WM_MOUSEMOVE, WPARAM(MK_LBUTTON.0 as usize), packed(last))?;
                    state.pointer(WM_LBUTTONUP, WPARAM(0), packed(last))?;
                    let selection = state
                        .visible
                        .lock()
                        .unwrap()
                        .selection
                        .ok_or_else(|| invalid_text("source selection was not retained"))?;
                    assert_eq!(
                        selection.side, side,
                        "pointer selection must remain bound to its source column"
                    );
                    state.copy_selection()?;
                    assert_eq!(
                        native_clipboard_text(state.pane)?,
                        span,
                        "pointer selection must preserve exact Unicode source in side {side}, reverse {reverse}"
                    );
                    state.pointer(WM_MOUSEMOVE, WPARAM(0), packed(first))?;
                    let current = state.visible.lock().unwrap().selection.ok_or_else(|| {
                        invalid_text("unpressed move cleared the source selection")
                    })?;
                    assert_eq!(
                        (current.start, current.end, current.side,),
                        (selection.start, selection.end, selection.side,),
                        "an unpressed pointer move must retain the exact source endpoints"
                    );
                    state.copy_selection()?;
                    assert_eq!(
                        native_clipboard_text(state.pane)?,
                        span,
                        "an unpressed pointer move must preserve the exact source selection in side {side}, reverse {reverse}"
                    );
                }
            }
            Ok(())
        })
    }

    #[test]
    fn click_in_unmeasured_main_area_is_not_fatal() -> Result<(), String> {
        with_renderer(|state| {
            state.files.borrow_mut().clear();
            state.layouts.replace(Rc::default());
            state.fold_bounds.borrow_mut().clear();
            state.overview.replace(Overview::default());
            {
                let mut visible = state.visible.lock().unwrap();
                visible.text.clear();
                visible.range = None;
                visible.rows.clear();
                visible.selection = None;
                visible.bodies.clear();
                visible.lines.clear();
            }
            let point = LPARAM(((100u32) | (100u32 << 16)) as isize);
            let result = state.pointer(WM_LBUTTONDOWN, WPARAM(0), point);
            assert!(
                result.is_ok(),
                "main-pane click outside published source geometry must be a no-op: {result:?}"
            );
            Ok(())
        })
    }

    #[test]
    fn source_rectangles_clip_and_restore_after_scroll() -> Result<(), String> {
        let _clipboard = clipboard_test_guard();
        with_renderer(|state| {
            state.all_lines.set(true);
            state.draw_rows()?;
            let (start, end) = {
                let layouts = state.layouts.borrow();
                let body = layouts
                    .iter()
                    .find(|run| run.selectable && run.side)
                    .map(LayoutRun::body_bounds)
                    .ok_or_else(|| invalid_text("visible source body is missing"))?;
                (body.start, body.start + "let ".len())
            };
            state.select(start, end, true)?;
            state.draw_rows()?;
            let presentation = state.presentation.get();
            let rectangles = |state: &State| -> windows::core::Result<Vec<f64>> {
                state.text_rectangles(presentation, start, end)
            };
            let initial = rectangles(state)?;
            let mut client = RECT::default();
            let mut origin = windows::Win32::Foundation::POINT::default();
            // SAFETY: These Win32 queries use the renderer's owned pane and stack outputs.
            unsafe {
                GetClientRect(state.pane, &mut client)?;
                windows::Win32::Graphics::Gdi::ClientToScreen(state.pane, &mut origin).ok()?;
            }
            assert!(
                !initial.is_empty() && initial.len().is_multiple_of(4),
                "visible source text must expose physical rectangle groups"
            );
            assert!(initial.as_chunks::<4>().0.iter().all(|rect| {
                rect[2] > 0.0
                    && rect[3] > 0.0
                    && rect[0] >= f64::from(origin.x)
                    && rect[1] >= f64::from(origin.y)
                    && rect[0] + rect[2] <= f64::from(origin.x + client.right)
                    && rect[1] + rect[3] <= f64::from(origin.y + client.bottom)
            }));
            let max_scroll = state.max_scroll();
            assert!(
                max_scroll > 0,
                "source fixture must have a scrollable viewport"
            );
            state.set_scroll(max_scroll)?;
            state.draw_rows()?;
            assert!(
                rectangles(state)?.is_empty(),
                "source rectangles must disappear when their row is offscreen"
            );
            state.set_scroll(0)?;
            state.draw_rows()?;
            assert_eq!(
                rectangles(state)?,
                initial,
                "restoring the viewport must restore the same physical source geometry"
            );
            state.copy_selection()?;
            assert_eq!(
                native_clipboard_text(state.pane)?,
                "\tlet",
                "scroll restoration must preserve exact selected source"
            );
            Ok(())
        })
    }

    #[test]
    fn sidebar_drag_preserves_selection_and_dpi_scale() -> Result<(), String> {
        let _clipboard = clipboard_test_guard();
        with_renderer(|state| {
            state.draw_rows()?;
            let (start, end) = {
                let layouts = state.layouts.borrow();
                let body = layouts
                    .iter()
                    .find(|run| run.selectable && run.side)
                    .map(LayoutRun::body_bounds)
                    .ok_or_else(|| invalid_text("visible source body is missing"))?;
                (body.start, body.start + "\tlet".len())
            };
            state.select(start, end, true)?;
            state.draw_rows()?;
            let mut pane_before = RECT::default();
            let mut origin = windows::Win32::Foundation::POINT::default();
            // SAFETY: These geometry queries use the renderer's owned frame and pane.
            unsafe {
                GetWindowRect(state.pane, &mut pane_before)?;
                origin.x = pane_before.left;
                origin.y = pane_before.top;
                windows::Win32::Graphics::Gdi::ScreenToClient(state.frame, &mut origin).ok()?;
            }
            let scale = state.dpi_x.get() as f32 / 96.0;
            let delta = (80.0 * scale).round() as i32;
            let from = (origin.x - (3.0 * scale).round() as i32, origin.y + 20);
            let to = (from.0 + delta, from.1);
            let packed = |point: (i32, i32)| {
                LPARAM((point.0 as u16 as u32 | ((point.1 as u16 as u32) << 16)) as isize)
            };
            // SAFETY: Synchronous mouse messages target this fixture's owned frame.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_LBUTTONDOWN,
                    Some(WPARAM(0)),
                    Some(packed(from)),
                );
                SendMessageW(
                    state.frame,
                    WM_MOUSEMOVE,
                    Some(WPARAM(MK_LBUTTON.0 as usize)),
                    Some(packed(to)),
                );
                SendMessageW(state.frame, WM_LBUTTONUP, Some(WPARAM(0)), Some(packed(to)));
            }
            let mut pane_after = RECT::default();
            let mut frame_before_dpi = RECT::default();
            let mut toolbar_before_dpi = RECT::default();
            // SAFETY: The same owned window handles remain live after the drag.
            unsafe {
                GetWindowRect(state.pane, &mut pane_after)?;
                GetWindowRect(state.frame, &mut frame_before_dpi)?;
                GetWindowRect(state.toolbar, &mut toolbar_before_dpi)?;
            }
            assert_eq!(pane_after.left - pane_before.left, delta);
            state.copy_selection()?;
            assert_eq!(
                native_clipboard_text(state.pane)?,
                "\tlet",
                "sidebar drag must preserve exact source selection"
            );
            let sidebar_dips = state
                .sidebar_dips
                .get()
                .ok_or_else(|| invalid_text("sidebar drag did not retain its width"))?;
            let suggested = RECT {
                right: frame_before_dpi.right + 100,
                bottom: frame_before_dpi.bottom + 100,
                ..frame_before_dpi
            };
            // SAFETY: WM_DPICHANGED reads the stack RECT during this synchronous call.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_DPICHANGED,
                    Some(WPARAM(192 | (192 << 16))),
                    Some(LPARAM((&suggested as *const RECT) as isize)),
                );
            }
            let mut pane_after_dpi = RECT::default();
            let mut toolbar_after_dpi = RECT::default();
            // SAFETY: DPI handling resizes the same owned pane and toolbar controls.
            unsafe {
                GetWindowRect(state.pane, &mut pane_after_dpi)?;
                GetWindowRect(state.toolbar, &mut toolbar_after_dpi)?;
            }
            assert_eq!(state.dpi_x.get(), 192);
            assert_eq!(
                state.sidebar_dips.get(),
                Some(sidebar_dips),
                "DPI change must retain the user's sidebar width in DIPs"
            );
            assert!(pane_after_dpi.left < pane_after_dpi.right);
            assert_eq!(
                toolbar_after_dpi.bottom - toolbar_after_dpi.top,
                (((toolbar_before_dpi.bottom - toolbar_before_dpi.top) as f32 / scale) * 2.0)
                    .round() as i32,
                "native toolbar height must scale from its measured prior geometry"
            );
            state.copy_selection()?;
            assert_eq!(
                native_clipboard_text(state.pane)?,
                "\tlet",
                "DPI change must preserve exact source selection"
            );
            assert!(
                state.error.borrow().is_none(),
                "native frame messages must not hide a resize or DPI error"
            );
            Ok(())
        })
    }

    #[test]
    fn sidebar_drag_invalidates_previous_splitter_in_sidebar_gaps() -> Result<(), String> {
        with_renderer(|state| {
            use windows::Win32::Graphics::Gdi::*;
            let to_client_rect = |control: HWND| -> windows::core::Result<RECT> {
                // SAFETY: Owned child control and frame handles are live on this STA.
                unsafe {
                    let mut rect = RECT::default();
                    GetWindowRect(control, &mut rect)?;
                    let mut top_left = windows::Win32::Foundation::POINT {
                        x: rect.left,
                        y: rect.top,
                    };
                    let mut bottom_right = windows::Win32::Foundation::POINT {
                        x: rect.right,
                        y: rect.bottom,
                    };
                    ScreenToClient(state.frame, &mut top_left).ok()?;
                    ScreenToClient(state.frame, &mut bottom_right).ok()?;
                    Ok(RECT {
                        left: top_left.x,
                        top: top_left.y,
                        right: bottom_right.x,
                        bottom: bottom_right.y,
                    })
                }
            };
            // SAFETY: Flush any pending paints so the update region starts empty.
            unsafe {
                RedrawWindow(
                    Some(state.frame),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
                )
                .ok()?;
            }
            let tree_before = to_client_rect(state.tree)?;
            let source_before = to_client_rect(state.chrome.source)?;
            let search_before = to_client_rect(state.chrome.search_field)?;
            let pane_before = to_client_rect(state.pane)?;
            let old_edge = tree_before.right - tree_before.left;
            let scale = state.dpi_x.get() as f32 / 96.0;
            let delta = (60.0 * scale).round() as i32;
            let from = (
                pane_before.left - (3.0 * scale).round() as i32,
                pane_before.top + 20,
            );
            let to = (from.0 + delta, from.1);
            let packed = |point: (i32, i32)| {
                LPARAM((point.0 as u16 as u32 | ((point.1 as u16 as u32) << 16)) as isize)
            };
            // SAFETY: Synchronous mouse drag against the owned frame.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_LBUTTONDOWN,
                    Some(WPARAM(0)),
                    Some(packed(from)),
                );
                SendMessageW(
                    state.frame,
                    WM_MOUSEMOVE,
                    Some(WPARAM(MK_LBUTTON.0 as usize)),
                    Some(packed(to)),
                );
                SendMessageW(state.frame, WM_LBUTTONUP, Some(WPARAM(0)), Some(packed(to)));
            }
            let tree_after = to_client_rect(state.tree)?;
            let new_edge = tree_after.right - tree_after.left;
            assert_eq!(new_edge - old_edge, delta);
            let gaps = [
                ("top_gap", (source_before.top / 2).max(1)),
                (
                    "source_to_search_gap",
                    (source_before.bottom + search_before.top) / 2,
                ),
                (
                    "search_to_tree_gap",
                    (search_before.bottom + tree_before.top) / 2,
                ),
            ];
            // SAFETY: Inspect the frame's pending update region before any WM_PAINT runs.
            let missing: Vec<_> = unsafe {
                let region = CreateRectRgn(0, 0, 0, 0);
                let _ = GetUpdateRgn(state.frame, region, false);
                let mut missing = Vec::new();
                for (name, y) in gaps {
                    if !PtInRegion(region, old_edge, y).as_bool() {
                        missing.push((name, old_edge, y));
                    }
                    if !PtInRegion(region, new_edge, y).as_bool() {
                        missing.push((name, new_edge, y));
                    }
                }
                let _ = DeleteObject(region.into());
                missing
            };
            assert!(
                missing.is_empty(),
                "dragging the sidebar splitter must invalidate both old ({old_edge}) and new ({new_edge}) splitter edges across all sidebar gaps; missing={missing:?}"
            );
            Ok(())
        })
    }

    #[test]
    fn change_navigation_uses_the_selected_file_row_not_the_first_duplicate() -> Result<(), String>
    {
        with_renderer(|state| {
            // SAFETY: The owned frame receives only its existing scope and context commands on this STA.
            unsafe {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::ALL)), None);
            }
            state.draw_rows()?;
            state.focus_file(1)?;
            state.draw_rows()?;
            state.selected_change.set(None);
            state.set_scroll(0)?;
            let expected = {
                let snapshot = state.visible.lock().unwrap();
                let row = snapshot
                    .rows
                    .iter()
                    .find(|row| row.file == 1 && row.row_index == 39 && row.side)
                    .unwrap();
                ((row.top * snapshot.pixels_per_dip).floor() as i32).min(state.max_scroll())
            };
            // SAFETY: The owned frame receives the actual toolbar command on this STA.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(NEXT_CHANGE_COMMAND)),
                    None,
                );
            }
            assert_eq!(
                state.scroll_y.get(),
                expected,
                "the second file's duplicate row number and text cannot navigate to the first file"
            );
            Ok(())
        })
    }

    #[test]
    fn renderer_native_context_input_reveals_exact_source_and_retains_theme_state(
    ) -> Result<(), String> {
        let _clipboard = clipboard_test_guard();
        with_renderer(|state| {
            let source = state.files.borrow()[0].new.text().to_owned();
            state.draw_rows()?;
            let y = {
                let bounds = state.fold_bounds.borrow();
                (bounds[0].top + bounds[0].bottom) / 2.0
            };
            let y = (y * state.dpi_y.get() as f32 / 96.0).round() as i32;
            let x = ((diff_layout::OVERVIEW_GUTTER + diff_layout::CONTEXT_TEXT_LEFT)
                * state.dpi_x.get() as f32
                / 96.0)
                .round() as i32;
            // SAFETY: Native input and synchronous paint target this fixture's owned pane.
            unsafe {
                SendMessageW(
                    state.pane,
                    WM_LBUTTONDOWN,
                    Some(WPARAM(0)),
                    Some(LPARAM((x | y << 16) as isize)),
                );
                SendMessageW(
                    state.pane,
                    WM_LBUTTONUP,
                    Some(WPARAM(0)),
                    Some(LPARAM((x | y << 16) as isize)),
                );
                UpdateWindow(state.pane).ok()?;
            }
            assert!(state
                .visible_text()
                .contains("1   \tlet value_1 = \"世界 e\u{301}😀\"; // source 1"));
            assert_eq!(
                state.folds.borrow().expanded.as_slice(),
                std::slice::from_ref(&(0..29))
            );
            // SAFETY: The fixture owns the pane/frame and all commands run on its publishing STA.
            unsafe {
                SendMessageW(state.pane, WM_KEYDOWN, Some(WPARAM(0x0d)), None);
                UpdateWindow(state.pane).ok()?;
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::SPLIT)), None);
                UpdateWindow(state.pane).ok()?;
            }
            assert!(state
                .visible_text()
                .contains("80   \tlet value_80 = \"世界 e\u{301}😀\"; // source 80"));
            assert_eq!(state.folds.borrow().expanded, vec![0..29, 50..80]);
            state.set_scroll(state.max_scroll() / 2)?;
            state.select_all()?;
            let before = state
                .visible
                .lock()
                .map_err(|e| invalid_text(e.to_string()))?
                .selection
                .ok_or_else(|| invalid_text("renderer fixture whole-source selection missing"))?;
            let position = state.scroll_y.get();
            // SAFETY: Theme dispatch and paint target the live fixture only.
            unsafe {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::THEME)), None);
                UpdateWindow(state.pane).ok()?;
            }
            let after = state
                .visible
                .lock()
                .map_err(|e| invalid_text(e.to_string()))?
                .selection
                .ok_or_else(|| invalid_text("renderer fixture theme lost source selection"))?;
            assert_eq!(
                (after.start, after.end, after.side, after.whole_source),
                (before.start, before.end, before.side, before.whole_source)
            );
            assert_eq!(state.scroll_y.get(), position);
            assert_eq!(state.folds.borrow().expanded, vec![0..29, 50..80]);
            assert!(state.split.get());
            assert_eq!(state.files.borrow()[0].new.text(), source);
            state.copy_selection()?;
            assert_eq!(native_clipboard_text(state.pane)?, source);
            Ok(())
        })
    }

    #[test]
    fn renderer_expansion_ownership_tracks_actual_file_and_source() -> Result<(), String> {
        with_renderer(|state| {
            state.draw_rows()?;
            state.expand_fold(0)?;
            // SAFETY: File navigation enters the fixture's live owned frame on the publishing STA.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(NEXT_FILE_COMMAND)),
                    None,
                );
                UpdateWindow(state.pane).ok()?;
            }
            assert_eq!(
                state.files.borrow()[state.selected.get()].path,
                "src/other.rs"
            );
            assert_eq!(state.fold_bounds.borrow()[0].range, 0..29);
            state.expand_fold(0)?;
            state.live_source_identity.replace(SourceIdentity::History {
                oid: "renderer-source-change".into(),
            });
            state.draw_rows()?;
            assert_eq!(state.fold_bounds.borrow()[0].range, 0..29);
            let owner = state.folds.borrow();
            assert_eq!(
                owner
                    .owner
                    .as_ref()
                    .ok_or_else(|| invalid_text("renderer fixture fold owner missing"))?
                    .source,
                SourceIdentity::History {
                    oid: "renderer-source-change".into()
                }
            );
            Ok(())
        })
    }

    #[test]
    fn renderer_overview_input_navigates_to_a_measured_change() -> windows::core::Result<()> {
        let mut fixture = recovery_fixture(w!("SodaRendererOverviewGuard"))?;
        let state = &mut fixture.state;
        // SAFETY: The native toolbar is a child of this fixture and copies its stack button definitions.
        unsafe {
            use windows::Win32::UI::Controls::*;
            InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_BAR_CLASSES,
            })
            .ok()?;
            state.toolbar = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                TOOLBARCLASSNAMEW,
                None,
                WS_CHILD,
                0,
                0,
                1,
                1,
                Some(state.frame),
                None,
                None,
                None,
            )?;
            shell::populate_toolbar(state.toolbar, false)?;
        }
        state.files.borrow_mut()[1].rows[69].kind = RowKind::Insert;
        state.replace_presentation()?;
        for width in [640, 360] {
            // SAFETY: Resize only the fixture's owned child pane.
            unsafe { MoveWindow(state.pane, 0, 0, width, 200, false)? };
            for dpi in [96, 144] {
                state.dpi_x.set(dpi);
                state.dpi_y.set(dpi);
                for split in [true, false] {
                    state.split.set(split);
                    state.scroll_y.set(0);
                    state.draw_rows()?;
                    let snapshot = state
                        .visible
                        .lock()
                        .map_err(|e| invalid_text(e.to_string()))?;
                    let expected = (snapshot
                        .rows
                        .iter()
                        .find(|r| r.row_index == 69)
                        .ok_or_else(|| invalid_text("renderer fixture change geometry missing"))?
                        .top
                        * snapshot.pixels_per_dip)
                        .floor() as i32;
                    let expected = expected.min(state.max_scroll());
                    drop(snapshot);
                    let mut rect = RECT::default();
                    // SAFETY: GetClientRect fills this stack RECT from the owned fixture pane.
                    unsafe { GetClientRect(state.pane, &mut rect)? };
                    // The approved overview lane is on the left. Its marker is 10..19 DIPs.
                    let x = (14.0 * dpi as f32 / 96.0).round() as i32;
                    let y = rect.bottom - (20.0 * dpi as f32 / 96.0).round() as i32;
                    let target = state
                        .overview
                        .borrow()
                        .target(x as f32 * 96.0 / dpi as f32, y as f32 * 96.0 / dpi as f32);
                    assert_eq!(
                        target.map(|target| target.row),
                        Some(69),
                        "overview point must resolve the measured change at width {width}, DPI {dpi}, split {split}"
                    );
                    state.pointer(WM_LBUTTONDOWN, WPARAM(0), LPARAM((x | y << 16) as isize))?;
                    assert_eq!(state.scroll_y.get(), expected,
                        "overview input must follow actual change geometry at width {width}, DPI {dpi}, split {split}");
                }
            }
        }
        Ok(())
    }

    fn recovery_events(diagnostics: &[String]) -> Vec<String> {
        diagnostics
            .iter()
            .filter(|message| message.starts_with("native Direct2D"))
            .cloned()
            .collect()
    }

    fn assert_target_loss_recovers(name: PCWSTR, resize: bool) -> windows::core::Result<()> {
        let fixture = recovery_fixture(name)?;
        let state = &fixture.state;
        let old_target = state
            .target
            .borrow()
            .as_ref()
            .ok_or_else(|| invalid_text("fixture target missing"))?
            .clone();
        let files = state.files.borrow().clone();
        let source_identity = state.files.borrow()[1].new.text().as_ptr();
        let range = state
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .range;
        // 0x8899000C is the documented D2DERR_RECREATE_TARGET contract, not a
        // value computed by the implementation.
        let loss = windows::core::HRESULT(0x8899000Cu32 as i32);
        if resize {
            state.resize_fault.set(Some(loss));
        } else {
            state.end_draw_fault.set(Some(loss));
        }
        let result = state.paint();
        assert!(
            result.is_ok(),
            "documented target loss must schedule a surviving repaint: {result:?}"
        );
        assert!(
            state.target.borrow().is_none(),
            "lost COM target must be discarded"
        );
        assert!(
            state.layouts.borrow().is_empty(),
            "lost frame measurements must be discarded"
        );
        let stage = if resize { "Resize" } else { "EndDraw" };
        assert_eq!(fixture.diagnostics.borrow().as_slice(), &[format!(
            "native Direct2D {stage}: D2DERR_RECREATE_TARGET (0x8899000C); target discarded; repaint scheduled"
        )], "failed EndDraw is not a presented frame");
        // SAFETY: Query and update only this fixture's owned pane on its STA.
        unsafe {
            assert!(
                windows::Win32::Graphics::Gdi::GetUpdateRect(state.pane, None, false).as_bool(),
                "recovery must leave a real next WM_PAINT pending after EndPaint"
            );
            let _ = UpdateWindow(state.pane);
        }
        assert!(
            state.error.borrow().is_none(),
            "recreated paint must survive wndproc"
        );
        let target = state.target.borrow();
        assert_ne!(
            target
                .as_ref()
                .ok_or_else(|| invalid_text("recreated target missing"))?
                .as_raw(),
            old_target.as_raw()
        );
        assert!(
            !state.layouts.borrow().is_empty(),
            "next paint must rebuild measured rows"
        );
        assert_eq!(&*state.files.borrow(), &files);
        assert_eq!(state.files.borrow()[1].new.text().as_ptr(), source_identity);
        assert_eq!(
            recovery_events(&fixture.diagnostics.borrow()),
            [
                format!("native Direct2D {stage}: D2DERR_RECREATE_TARGET (0x8899000C); target discarded; repaint scheduled"),
                "native Direct2D EndDraw: recreated frame presented successfully".to_owned(),
            ]
        );
        assert_eq!(
            (
                state.selected.get(),
                state.split.get(),
                state.scroll_y.get()
            ),
            (1, true, 100)
        );
        assert_eq!(
            (
                state.presentation.get(),
                state.anchor.get(),
                state.wheel_delta.get()
            ),
            (7, Some((8, true)), 30)
        );
        let visible = state
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?;
        assert_eq!(visible.range, range);
        let selection = visible
            .selection
            .ok_or_else(|| invalid_text("preserved selection missing"))?;
        assert_eq!(
            (
                selection.start,
                selection.end,
                selection.side,
                selection.whole_source
            ),
            (8, 12, true, false)
        );
        Ok(())
    }

    #[test]
    fn renderer_recovery_resize_preserves_source_selection_and_viewport(
    ) -> windows::core::Result<()> {
        assert_target_loss_recovers(w!("SodaRecoveryResizeTest"), true)
    }

    #[test]
    fn renderer_recovery_end_draw_preserves_source_selection_and_viewport(
    ) -> windows::core::Result<()> {
        assert_target_loss_recovers(w!("SodaRecoveryEndDrawTest"), false)
    }

    #[test]
    fn renderer_recovery_unrelated_errors_retain_hresult_and_stage() -> windows::core::Result<()> {
        let fixture = recovery_fixture(w!("SodaRecoveryOtherErrorTest"))?;
        let state = &fixture.state;
        for resize in [true, false] {
            // E_ACCESSDENIED is unrelated to the documented target-loss code.
            let code = windows::core::HRESULT(0x80070005u32 as i32);
            let error = windows::core::Error::from(code);
            let stage = if resize { "Resize" } else { "EndDraw" };
            if resize {
                state.resize_fault.set(Some(code));
            } else {
                state.end_draw_fault.set(Some(code));
            }
            let actual = state.paint().unwrap_err();
            assert_eq!(actual.code(), code);
            assert_eq!(
                actual.message(),
                format!("native Direct2D {stage}: {error}")
            );
        }
        assert!(fixture.diagnostics.borrow().is_empty());
        Ok(())
    }

    #[test]
    fn renderer_recovery_failed_recreated_frame_is_explicit_not_a_hot_loop(
    ) -> windows::core::Result<()> {
        let fixture = recovery_fixture(w!("SodaRecoveryRepeatedLossTest"))?;
        let state = &fixture.state;
        let code = windows::core::HRESULT(0x8899000Cu32 as i32);
        state.end_draw_fault.set(Some(code));
        state.paint()?;
        state.end_draw_fault.set(Some(code));
        // SAFETY: Dispatch only the already-pending real repaint of this pane.
        unsafe {
            let _ = UpdateWindow(state.pane);
        }
        let expected = windows::core::Error::new(
            code,
            format!(
                "native Direct2D EndDraw: recreated frame failed: {}",
                windows::core::Error::from(code),
            ),
        )
        .to_string();
        let expected = format!("native message 0xf on {:?}: {expected}", state.pane);
        assert_eq!(state.error.borrow().as_deref(), Some(expected.as_str()));
        assert!(state.target.borrow().is_none());
        assert_eq!(fixture.diagnostics.borrow().len(), 1);
        // Clear a pending quit if present; this fixture does not run the
        // production message loop. The exact callback error above is the
        // positive fatal-path oracle, not a blocking wait for WM_QUIT.
        // SAFETY: Query/remove messages and update region only on the owning fixture STA.
        unsafe {
            let mut message = MSG::default();
            let _ = PeekMessageW(&mut message, None, WM_QUIT, WM_QUIT, PM_REMOVE);
            assert!(
                !windows::Win32::Graphics::Gdi::GetUpdateRect(state.pane, None, false).as_bool()
            );
        }
        Ok(())
    }

    #[test]
    fn renderer_recovery_success_rearms_later_independent_loss() -> windows::core::Result<()> {
        let fixture = recovery_fixture(w!("SodaRecoveryLaterLossTest"))?;
        let state = &fixture.state;
        for _episode in 0..2 {
            state
                .end_draw_fault
                .set(Some(windows::core::HRESULT(0x8899000Cu32 as i32)));
            state.paint()?;
            // SAFETY: Update only this fixture's pending pane paint on its STA.
            unsafe {
                let _ = UpdateWindow(state.pane);
            }
            assert!(state.error.borrow().is_none());
            assert!(!state.recreating.get());
        }
        let recovery_events = recovery_events(&fixture.diagnostics.borrow());
        assert_eq!(recovery_events.len(), 4);
        assert!(recovery_events.as_chunks::<2>().0.iter().all(|episode| {
            episode[0].contains("D2DERR_RECREATE_TARGET")
                && episode[1].contains("recreated frame presented successfully")
        }));
        Ok(())
    }

    #[test]
    fn renderer_recovery_does_not_hide_draw_publication_failure() -> windows::core::Result<()> {
        let fixture = recovery_fixture(w!("SodaRecoveryPublicationErrorTest"))?;
        let state = &fixture.state;
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _lock = match state.visible.lock() {
                Ok(lock) => lock,
                Err(error) => panic!("fixture unexpectedly already poisoned: {error}"),
            };
            panic!("test-only publication lock poison");
        }));
        state
            .end_draw_fault
            .set(Some(windows::core::HRESULT(0x8899000Cu32 as i32)));
        let error = state.paint().unwrap_err();
        assert_eq!(
            error.code(),
            windows::Win32::Foundation::E_FAIL,
            "unexpected draw publication error: {}",
            error.message()
        );
        assert_eq!(
            error.message(),
            "native cache visible snapshot update failed: poisoned lock: another task failed inside"
        );
        assert!(fixture.diagnostics.borrow().is_empty());
        Ok(())
    }

    #[test]
    fn renderer_recovery_owned_log_failure_is_explicit() -> windows::core::Result<()> {
        let mut fixture = recovery_fixture(w!("SodaRecoveryLogErrorTest"))?;
        fixture.state.diagnostic = Rc::new(|_| Err("owned stderr write failed".to_owned()));
        fixture
            .state
            .end_draw_fault
            .set(Some(windows::core::HRESULT(0x8899000Cu32 as i32)));
        let error = fixture.state.paint().unwrap_err();
        assert_eq!(error.code(), windows::Win32::Foundation::E_FAIL);
        assert_eq!(
            error.message(),
            "native renderer diagnostic failed: owned stderr write failed"
        );
        assert!(fixture.state.target.borrow().is_none());
        Ok(())
    }

    #[test]
    fn command_availability_follows_file_edges_and_source_selection() {
        assert_eq!(
            command_availability(2, 0, true, false),
            CommandAvailability {
                previous_file: false,
                next_file: true,
                copy: false,
                select_all: true,
                split: true,
            }
        );
        assert_eq!(
            command_availability(2, 1, true, false),
            CommandAvailability {
                previous_file: true,
                next_file: false,
                copy: false,
                select_all: true,
                split: true,
            }
        );
        assert!(command_availability(1, 0, true, true).copy);
        assert!(!command_availability(1, 0, false, true).select_all);
        assert!(!command_availability(1, 0, false, true).copy);
        assert!(!command_availability(0, 0, false, false).next_file);
    }

    #[test]
    fn native_line_boundaries_follow_directwrite_wrap() -> windows::core::Result<()> {
        // One specification label. Half of its independently measured unwrapped
        // width is the wrap constraint, not a guessed pane size.
        let document = "1   AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let snapshot = TextSnapshot::new(document.to_owned());
        let utf16 = snapshot.utf16();
        // SAFETY: The test owns these DirectWrite objects and stack metric structs.
        let (oracle_layout, production_layout, wide_width) = unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = write.CreateTextFormat(
                w!("Consolas"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                16.0,
                w!("en-US"),
            )?;
            let unwrapped = write.CreateTextLayout(utf16, &format, f32::MAX, f32::MAX)?;
            let mut wide = DWRITE_TEXT_METRICS::default();
            unwrapped.GetMetrics(&mut wide)?;
            let max_width = wide.width / 2.0;
            let oracle_layout = write.CreateTextLayout(utf16, &format, max_width, f32::MAX)?;
            let production_layout = write.CreateTextLayout(utf16, &format, max_width, f32::MAX)?;
            (oracle_layout, production_layout, wide.width)
        };
        assert!(
            wide_width > 0.0,
            "independent unwrapped Consolas width must be measurable"
        );
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: Metrics output is this stack struct for the owned oracle layout.
        unsafe { oracle_layout.GetMetrics(&mut metrics)? };
        let count = usize::try_from(metrics.lineCount)
            .map_err(|error| invalid_text(format!("invalid oracle line count: {error}")))?;
        assert!(
            count >= 2,
            "half of the measured unwrapped width must wrap the specification label"
        );
        let mut lines = vec![DWRITE_LINE_METRICS::default(); count];
        let mut actual = 0u32;
        // SAFETY: The buffer length equals the measured line count.
        unsafe { oracle_layout.GetLineMetrics(Some(&mut lines), &mut actual)? };
        assert_eq!(actual as usize, count);
        let mut expected = vec![0];
        let mut utf16_end = 0usize;
        for line in lines {
            utf16_end = utf16_end
                .checked_add(line.length as usize)
                .ok_or_else(|| invalid_text("oracle line length overflowed"))?;
            expected.push(
                snapshot
                    .to_utf8(Utf16Offset(utf16_end))
                    .map_err(|error| invalid_text(error.to_string()))?
                    .0,
            );
        }
        expected.dedup();
        assert_eq!(expected.last().copied(), Some(document.len()));
        assert_eq!(
            native_line_boundaries(document, &[(0, &production_layout, &snapshot)])?,
            expected,
            "native line ends must match an independent DirectWrite wrap of the same label"
        );
        Ok(())
    }

    #[test]
    fn native_line_boundaries_attach_trailing_document_lf() -> windows::core::Result<()> {
        let first = "1   AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let second = "2 + B";
        let document = format!("{first}\n{second}");
        let first_snapshot = TextSnapshot::new(first.to_owned());
        let second_snapshot = TextSnapshot::new(second.to_owned());
        let first_utf16 = first_snapshot.utf16();
        let second_utf16 = second_snapshot.utf16();
        // SAFETY: The test owns these DirectWrite objects and stack metric structs.
        let (first_layout, second_layout, wrap_width) = unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = write.CreateTextFormat(
                w!("Consolas"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                16.0,
                w!("en-US"),
            )?;
            let unwrapped = write.CreateTextLayout(first_utf16, &format, f32::MAX, f32::MAX)?;
            let mut wide = DWRITE_TEXT_METRICS::default();
            unwrapped.GetMetrics(&mut wide)?;
            let wrap_width = wide.width / 2.0;
            (
                write.CreateTextLayout(first_utf16, &format, wrap_width, f32::MAX)?,
                write.CreateTextLayout(second_utf16, &format, wrap_width, f32::MAX)?,
                wrap_width,
            )
        };
        assert!(wrap_width > 0.0);
        let lines = native_line_boundaries(
            &document,
            &[
                (0, &first_layout, &first_snapshot),
                (first.len() + 1, &second_layout, &second_snapshot),
            ],
        )?;
        assert!(lines.len() >= 3);
        assert!(
            lines.contains(&(first.len() + 1)),
            "the last visual line of a label owns the following document LF"
        );
        assert_eq!(lines.last().copied(), Some(document.len()));
        Ok(())
    }

    #[test]
    fn character_movement_from_inside_a_unit_uses_the_next_boundary() -> windows::core::Result<()> {
        let boundaries = [0, 4, 8];
        assert_eq!(moved_text_boundary(&boundaries, 1, 1)?, (4, 1));
        assert_eq!(moved_text_boundary(&boundaries, 1, -1)?, (0, -1));
        assert_eq!(moved_text_boundary(&boundaries, 1, 0)?, (1, 0));
        assert_eq!(moved_text_boundary(&boundaries, 4, i32::MAX)?, (8, 1));
        assert_eq!(moved_text_boundary(&boundaries, 4, i32::MIN)?, (0, -1));
        Ok(())
    }

    #[test]
    fn native_word_boundaries_match_fixed_linguistic_oracle() -> windows::core::Result<()> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        let _apartment = Apartment;
        let fixtures = [
            ("", &[][..]),
            (
                "Hello,  world!\tNext\n",
                &["Hello,  ", "world!\t", "Next\n"][..],
            ),
            ("--Hello world", &["--Hello ", "world"][..]),
            ("  Hello world  ", &["  Hello ", "world  "][..]),
            ("a\u{00a0}b c", &["a\u{00a0}", "b ", "c"][..]),
            ("a😀e\u{301}אב\tz", &["a😀", "e\u{301}אב\t", "z"][..]),
            (
                "1   a😀e\u{301}אב\tz\n2   क्ष\u{200e}",
                &["1   ", "a😀", "e\u{301}אב\t", "z\n", "2   ", "क्ष\u{200e}"][..],
            ),
            (
                "ไทยภาษา 中文日本語",
                &["ไทย", "ภาษา ", "中", "文", "日", "本", "語"][..],
            ),
            ("abcאבdef", &["abcאבdef"][..]),
            ("don't re-enter", &["don't ", "re-", "enter"][..]),
            ("., \t\n", &["., \t\n"][..]),
            ("go😀now", &["go😀", "now"][..]),
            ("e\u{301}lan", &["e\u{301}lan"][..]),
            ("one\r\ntwo", &["one\r\n", "two"][..]),
            ("ab\0cd", &["ab\0", "cd"][..]),
            (
                "\u{10400}\u{10428} \u{10401}",
                &["\u{10400}\u{10428} ", "\u{10401}"][..],
            ),
            (
                "\u{1d400}\u{1d41a} \u{1d401}",
                &["\u{1d400}\u{1d41a} ", "\u{1d401}"][..],
            ),
            (
                "\u{0915}\u{093f} \u{05e9}\u{05b8}\u{05c1}",
                &["\u{0915}\u{093f} ", "\u{05e9}\u{05b8}\u{05c1}"][..],
            ),
            ("😀 123 😀 456 !!", &["😀 123 😀 ", "456 !!"][..]),
            (" \t😀!!\n", &[" \t😀!!\n"][..]),
        ];
        for (input, units) in fixtures {
            let mut expected = vec![0usize];
            for unit in units {
                let end = expected.last().copied().unwrap() + unit.len();
                expected.push(end);
            }
            let actual = native_word_boundaries(input)?;
            assert_eq!(
                actual.as_ref(),
                expected.as_slice(),
                "fixture input {input:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn native_word_boundaries_accept_measured_143294_utf16_workload() -> windows::core::Result<()> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        let _apartment = Apartment;
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("cli-reference.json");
        let contents = std::fs::read_to_string(&fixture)
            .map_err(|error| invalid_text(format!("read measured Word fixture: {error}")))?;
        let source = contents
            .lines()
            .nth(893)
            .ok_or_else(|| invalid_text("measured Word fixture line 894 was missing"))?;
        assert_eq!(source.len(), 143_294);
        assert_eq!(source.encode_utf16().count(), 143_294);

        let boundaries = native_word_boundaries(source)?;
        assert_eq!(boundaries.first(), Some(&0));
        assert_eq!(boundaries.last(), Some(&source.len()));
        assert!(boundaries.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(boundaries
            .iter()
            .all(|&boundary| source.is_char_boundary(boundary)));
        Ok(())
    }

    #[test]
    fn global_free_accepts_valid_moveable_block_with_stale_last_error() -> windows::core::Result<()>
    {
        use windows::Win32::Foundation::{SetLastError, WIN32_ERROR};
        use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};

        // Parent ctypes probe: GMEM_MOVEABLE, sizeof(DWORD)=4, seed LastError 5.
        let bytes = std::mem::size_of::<u32>();
        assert_eq!(bytes, 4);
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes)?;
            SetLastError(WIN32_ERROR(5));
            super::global_free(memory)?;
        }
        Ok(())
    }

    #[test]
    fn gutter_plus_button_aligns_with_line_text_and_exposes_pane_tooltips(
    ) -> windows::core::Result<()> {
        use soda_ui_contract::{DisplayRow, SourceLine};
        let fixture = recovery_fixture(w!("SodaGutterPlusAlignTest"))?;
        let mut lines = String::new();
        for i in 1..=1050 {
            if i == 1000 {
                lines.push_str(&"wrapped_content_token_".repeat(12));
                lines.push('\n');
            } else {
                lines.push_str(&format!("line {i}\n"));
            }
        }
        let snapshot = TextSnapshot::new(lines);
        let mut rows = Vec::new();
        let mut offset = 0usize;
        for (idx, chunk) in snapshot.text().split_inclusive('\n').enumerate() {
            let end = offset + chunk.len();
            let line = SourceLine {
                number: idx + 1,
                start: Utf8Offset(offset),
                end: Utf8Offset(end),
            };
            rows.push(DisplayRow {
                kind: RowKind::Context,
                old: Some(line),
                new: Some(line),
            });
            offset = end;
        }
        let file = TextFile {
            path: "src/long.rs".into(),
            old: snapshot.clone(),
            new: snapshot,
            rows,
            notice: None,
            status: None,
        };
        fixture.state.files.replace(vec![file]);
        fixture.state.selected.set(0);
        fixture.state.all_lines.set(true);
        fixture.state.split.set(false);
        fixture.state.scroll_y.set(0);
        fixture.state.paint()?;

        let measured = fixture
            .state
            .measured_paint
            .borrow()
            .clone()
            .expect("paint populates measured_paint");
        let target_row = measured
            .rows
            .iter()
            .find(|r| {
                matches!(
                    r.kind,
                    RowPaintKind::Source {
                        line_number: 1000,
                        ..
                    }
                )
            })
            .expect("line 1000 row exists");
        let RowPaintKind::Source {
            column_x, gutters, ..
        } = &target_row.kind
        else {
            unreachable!()
        };
        let hover = fixture
            .state
            .gutter_plus_at(column_x + 5.0, target_row.top + 2.0)
            .expect("gutter_plus_at resolves line 1000");
        assert_eq!(hover.btn_right - hover.btn_left, GUTTER_PLUS_SIZE);
        assert_eq!(hover.btn_bottom - hover.btn_top, GUTTER_PLUS_SIZE);
        assert!(
            hover.btn_top >= target_row.top
                && hover.btn_bottom <= target_row.top + measured.line_text_height + 0.5,
            "gutter + button must stay centered on the first text line: btn=({},{}) row_top={} line_h={}",
            hover.btn_top,
            hover.btn_bottom,
            target_row.top,
            measured.line_text_height
        );
        let (first_gutter, first_left, _) = &gutters[0];
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: DirectWrite layout is owned by measured_paint.
        unsafe {
            first_gutter.GetMetrics(&mut metrics)?;
        }
        let first_digit_x = first_left + metrics.left;
        assert!(
            hover.btn_right + 4.0 <= first_digit_x,
            "gutter + button must clear 4-digit line numbers: btn_right={} first_digit_x={}",
            hover.btn_right,
            first_digit_x
        );
        assert_eq!(
            fixture
                .state
                .pane_button_tooltip_at(
                    (hover.btn_left + hover.btn_right) * 0.5,
                    (hover.btn_top + hover.btn_bottom) * 0.5,
                    Some(hover),
                )
                .as_deref(),
            Some("Add an inline comment on line 1000.")
        );
        assert_eq!(
            fixture.state.pane_button_tooltip_at(
                column_x + 200.0,
                target_row.top + 4.0,
                Some(hover)
            ),
            None
        );

        fixture.state.review.inline_hits.replace(vec![
            InlineHitTarget {
                left: 10.0,
                top: 10.0,
                right: 70.0,
                bottom: 36.0,
                action: InlineHitAction::Reply {
                    thread_id: "t1".into(),
                    side: soda_ui_contract::NativeNoteSide::New,
                    anchor_line: Some(10),
                },
            },
            InlineHitTarget {
                left: 80.0,
                top: 10.0,
                right: 140.0,
                bottom: 36.0,
                action: InlineHitAction::Resolve("t1".into()),
            },
            InlineHitTarget {
                left: 150.0,
                top: 10.0,
                right: 210.0,
                bottom: 36.0,
                action: InlineHitAction::Abandon("t1".into()),
            },
            InlineHitTarget {
                left: 220.0,
                top: 10.0,
                right: 300.0,
                bottom: 36.0,
                action: InlineHitAction::CancelComposer,
            },
            InlineHitTarget {
                left: 310.0,
                top: 10.0,
                right: 420.0,
                bottom: 36.0,
                action: InlineHitAction::SubmitComposer,
            },
        ]);
        for (x, expected) in [
            (30.0, "Reply to this inline comment thread."),
            (100.0, "Mark this inline comment thread as resolved."),
            (170.0, "Delete this inline comment thread."),
            (250.0, "Discard this comment draft (Esc)."),
            (350.0, "Post this inline comment (Ctrl+Enter)."),
        ] {
            assert_eq!(
                fixture
                    .state
                    .pane_button_tooltip_at(x, 20.0, None)
                    .as_deref(),
                Some(expected)
            );
        }
        Ok(())
    }

    #[test]
    fn wm_copydata_never_writes_caller_path_and_is_disabled_without_test_probe(
    ) -> windows::core::Result<()> {
        let fixture = recovery_fixture(w!("SodaCopyDataProbeTest"))?;
        let sentinel =
            std::env::temp_dir().join(format!("soda-copydata-sentinel-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&sentinel);
        let wide: Vec<u16> = sentinel
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut copy = NativeCopyData {
            dw_data: 1,
            cb_data: (wide.len() * 2) as u32,
            lp_data: wide.as_ptr() as *mut c_void,
        };
        let result = unsafe {
            SendMessageW(
                fixture.state.pane,
                WM_COPYDATA,
                Some(WPARAM(0)),
                Some(LPARAM((&mut copy as *mut NativeCopyData) as isize)),
            )
        };
        assert_eq!(
            result.0, 0,
            "WM_COPYDATA without a valid reply HWND (or without test-probe) must return 0"
        );
        assert!(
            !sentinel.exists(),
            "WM_COPYDATA must never write to a caller-supplied file path"
        );
        #[cfg(not(feature = "test-probe"))]
        {
            let mut select_copy = NativeCopyData {
                dw_data: 5,
                cb_data: 0,
                lp_data: std::ptr::null_mut(),
            };
            let select_result = unsafe {
                SendMessageW(
                    fixture.state.pane,
                    WM_COPYDATA,
                    Some(WPARAM(0)),
                    Some(LPARAM((&mut select_copy as *mut NativeCopyData) as isize)),
                )
            };
            assert_eq!(
                select_result.0, 0,
                "default build without test-probe must ignore WM_COPYDATA source-select probe"
            );
        }
        Ok(())
    }
}
