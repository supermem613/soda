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
    D2D1_RENDER_TARGET_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_HIT_TEST_METRICS, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, UpdateWindow, PAINTSTRUCT,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetOpenClipboardWindow, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(test)]
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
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

mod shell {
    use std::collections::BTreeMap;

    use soda_ui_contract::TextFile;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::Controls::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    pub(super) const SEARCH: usize = 60;
    pub(super) const HEADER: usize = 61;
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
    pub(super) const SINGLE_FILE: usize = 75;
    pub(super) const ALL_FILES: usize = 76;
    pub(super) const FLEX_SPACE: usize = 78;
    pub(super) const CHANGE_POSITION: usize = 79;
    const COLUMNS: usize = 80;
    const SOURCE_LABEL: usize = 81;
    const SOURCE_CAPTION: usize = 82;
    const SIDEBAR_NOTE: usize = 83;
    pub(super) const HELP: usize = 84;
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

    pub(super) unsafe fn draw_columns(
        item: &DRAWITEMSTRUCT,
        font: HFONT,
        metadata_font: HFONT,
        theme: Theme,
        split: bool,
    ) {
        let palette = theme.palette();
        // SAFETY: The owner-drawn STATIC lends its HDC for this synchronous draw.
        unsafe {
            fill(item.hDC, &item.rcItem, palette.surface);
            fill(
                item.hDC,
                &RECT {
                    top: item.rcItem.bottom - 1,
                    ..item.rcItem
                },
                palette.border,
            );
            let previous = SelectObject(item.hDC, font.into());
            SetBkMode(item.hDC, TRANSPARENT);
            SetTextColor(item.hDC, palette.muted);
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(item.hwndItem);
            let inset = ((12 * dpi + 48) / 96) as i32;
            let start = item.rcItem.left;
            let middle = start + (item.rcItem.right - start) / 2;
            let labels = if split {
                vec![
                    (start, middle, "Base"),
                    (middle, item.rcItem.right, "Working copy"),
                ]
            } else {
                vec![(start, item.rcItem.right, "Base / Working copy")]
            };
            for (index, (left, right, text)) in labels.into_iter().enumerate() {
                SelectObject(item.hDC, metadata_font.into());
                SetTextColor(item.hDC, palette.faint);
                let revision = if split {
                    if index == 0 {
                        "old"
                    } else {
                        "new"
                    }
                } else {
                    "old   new"
                };
                let mut revision: Vec<u16> = revision.encode_utf16().collect();
                let mut measured = RECT::default();
                DrawTextW(
                    item.hDC,
                    &mut revision,
                    &mut measured,
                    DT_CALCRECT | DT_SINGLELINE,
                );
                let mut metadata = RECT {
                    left: (right - inset - measured.right).max(left + inset),
                    right: right - inset,
                    ..item.rcItem
                };
                DrawTextW(
                    item.hDC,
                    &mut revision,
                    &mut metadata,
                    DT_SINGLELINE | DT_VCENTER | DT_RIGHT | DT_NOPREFIX,
                );
                SelectObject(item.hDC, font.into());
                SetTextColor(item.hDC, palette.muted);
                let mut rectangle = RECT {
                    left: left + inset,
                    right: (metadata.left - inset).max(left + inset),
                    ..item.rcItem
                };
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                DrawTextW(
                    item.hDC,
                    &mut wide,
                    &mut rectangle,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
            }
            if split {
                fill(
                    item.hDC,
                    &RECT {
                        left: middle,
                        right: middle + 1,
                        ..item.rcItem
                    },
                    palette.border,
                );
            }
            SelectObject(item.hDC, previous);
        }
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
    pub(super) struct FooterPresentation {
        pub left: [String; 3],
        pub right: [String; 4],
    }

    impl FooterPresentation {
        pub fn accessible_text(&self) -> String {
            format!("{} | {}", self.left.join(" | "), self.right.join(" | "))
        }
    }

    pub(super) unsafe fn draw_status(
        item: &DRAWITEMSTRUCT,
        message: &str,
        font: HFONT,
        palette: Palette,
        footer: Option<&FooterPresentation>,
    ) {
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
                let measure = |text: &str| {
                    let mut size = windows::Win32::Foundation::SIZE::default();
                    GetTextExtentPoint32W(
                        item.hDC,
                        &text.encode_utf16().collect::<Vec<_>>(),
                        &mut size,
                    );
                    size.cx
                };
                let right_width: i32 = footer.right.iter().map(|text| measure(text)).sum::<i32>()
                    + (footer.right.len() as i32 - 1) * (gap * 2 + 1);
                let right_left = (item.rcItem.right - right_width).max(item.rcItem.left);
                let summary = message.lines().next().unwrap_or("");
                let left: [&str; 3] = if matches!(summary, "Ready" | "Read-only") {
                    [&footer.left[0], &footer.left[1], &footer.left[2]]
                } else {
                    [&footer.left[0], summary, ""]
                };
                let draw_fields = |fields: &[&str], start: i32, end: i32, path: bool| {
                    let mut x = start;
                    for (index, text) in fields
                        .iter()
                        .enumerate()
                        .filter(|(_, text)| !text.is_empty())
                    {
                        if x >= end {
                            break;
                        }
                        let width = measure(text);
                        let mut rect = RECT {
                            left: x,
                            right: (x + width).min(end),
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
                };
                draw_fields(
                    &left,
                    item.rcItem.left,
                    (right_left - gap).max(item.rcItem.left),
                    true,
                );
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
            let summary = format!(
                "Status details (F8): {}",
                message.lines().next().unwrap_or("")
            );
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
        (SINGLE_FILE, "Single file"),
        (ALL_FILES, "All files"),
        (0, ""),
        (CHANGES, "Changes"),
        (ALL, "All lines"),
        (0, ""),
        (UNIFIED, "Unified"),
        (SPLIT, "Split"),
        (0, ""),
        (super::PREVIOUS_CHANGE_COMMAND, "Previous change"),
        (CHANGE_POSITION, "0 of 0"),
        (super::NEXT_CHANGE_COMMAND, "Next change"),
        (super::PREVIOUS_FILE_COMMAND, "Previous file"),
        (super::NEXT_FILE_COMMAND, "Next file"),
        (PREVIOUS_SOURCE, "Previous history source"),
        (NEXT_SOURCE, "Next history source"),
        (MORE_NAVIGATION, "More navigation"),
        (REFRESH, "Refresh"),
        (LIVE, "Live"),
        (FLEX_SPACE, ""),
        (THEME, "Switch to light theme"),
    ];

    pub(super) const MENUS: &[(&str, &[(usize, &str)])] = &[
        (
            "&File",
            &[
                (REFRESH, "&Refresh\tF5"),
                (super::SOURCE_DETAILS_COMMAND, "Source &details"),
                (super::STATUS_DETAILS_COMMAND, "&Status details\tF8"),
            ],
        ),
        (
            "&Edit",
            &[
                (super::COPY_COMMAND, "&Copy\tCtrl+C"),
                (super::SELECT_ALL_COMMAND, "Select &All\tCtrl+A"),
                (FIND, "&Find file\tCtrl+P"),
            ],
        ),
        (
            "&View",
            &[
                (SINGLE_FILE, "Single f&ile"),
                (ALL_FILES, "All &files"),
                (CHANGES, "&Changes"),
                (ALL, "&All lines"),
                (UNIFIED, "&Unified"),
                (SPLIT, "&Split"),
                (super::SPLIT_COMMAND, "Split / Unified\tCtrl+\\"),
                (THEME, "Switch &theme\tCtrl+Shift+L"),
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
            ],
        ),
        (
            "&Review",
            &[
                (super::REVIEW_NOTES_COMMAND, "Review &notes"),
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
        pub header: HWND,
        pub heading: HWND,
        pub count: HWND,
        pub source: HWND,
        pub columns: HWND,
        pub source_caption: HWND,
        pub note: HWND,
        pub(super) metadata_font: std::cell::RefCell<Option<super::ControlFont>>,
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
            let heading = child(w!("STATIC"), w!("Opened"), 69, WINDOW_STYLE(0x000d))?;
            let search = child(
                w!("EDIT"),
                w!(""),
                SEARCH,
                WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            )?;
            // SAFETY: The owned EDIT copies the static cue text during this call.
            unsafe {
                SendMessageW(
                    search,
                    EM_SETCUEBANNER,
                    Some(WPARAM(1)),
                    Some(LPARAM(w!("Find file... (Ctrl+P)").0 as isize)),
                );
            }
            Ok(Self {
                search,
                // SS_OWNERDRAW is the Win32 STATIC style, not the BUTTON style.
                header: child(w!("STATIC"), w!(""), HEADER, WINDOW_STYLE(0x000d))?,
                heading,
                count: child(w!("STATIC"), w!(""), 70, WINDOW_STYLE(0x000d))?,
                source: child(
                    w!("STATIC"),
                    w!("Read-only snapshot"),
                    SOURCE_LABEL,
                    WINDOW_STYLE::default(),
                )?,
                columns: child(
                    w!("STATIC"),
                    w!("Base / Working copy"),
                    COLUMNS,
                    WINDOW_STYLE(0x000d),
                )?,
                source_caption: child(
                    w!("STATIC"),
                    w!("Change"),
                    SOURCE_CAPTION,
                    WINDOW_STYLE(0x0200),
                )?,
                note: child(
                    w!("STATIC"),
                    w!("Read-only snapshot"),
                    SIDEBAR_NOTE,
                    WINDOW_STYLE(0x000d),
                )?,
                metadata_font: std::cell::RefCell::new(None),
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

        pub fn controls(&self) -> [HWND; 8] {
            [
                self.search,
                self.header,
                self.heading,
                self.count,
                self.source,
                self.columns,
                self.source_caption,
                self.note,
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
                    Some(WPARAM(((29 * dpi + 48) / 96) as usize)),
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

    #[derive(Eq, PartialEq)]
    pub(super) struct TreeRow {
        pub label: String,
        pub parent: Option<usize>,
        pub file: Option<usize>,
    }

    pub(super) fn tree_rows(
        files: &[TextFile],
        identities: &[(String, String)],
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
                    });
                    rows.len() - 1
                }));
            }
            rows.push(TreeRow {
                label: components.last().unwrap_or(&file.path.as_str()).to_string(),
                parent,
                file: Some(index),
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

    pub(super) unsafe fn draw_tree_file(
        draw: &NMTVCUSTOMDRAW,
        file: &TextFile,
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
            let background = if selected {
                palette.selected
            } else {
                palette.surface
            };
            let status_left = client.right - (40.0 * scale).round() as i32;
            fill(
                draw.nmcd.hdc,
                &RECT {
                    left: label.left.min(status_left),
                    right: client.right,
                    ..label
                },
                background,
            );
            let previous = SelectObject(
                draw.nmcd.hdc,
                HFONT(SendMessageW(tree, WM_GETFONT, None, None).0 as *mut _).into(),
            );
            SetBkMode(draw.nmcd.hdc, TRANSPARENT);
            SetTextColor(draw.nmcd.hdc, palette.foreground);
            label.right = status_left;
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
            let (status, kind) = if file.old.text().is_empty() && !file.new.text().is_empty() {
                ('A', soda_ui_contract::RowKind::Insert)
            } else if file.new.text().is_empty() && !file.old.text().is_empty() {
                ('D', soda_ui_contract::RowKind::Delete)
            } else {
                ('M', soda_ui_contract::RowKind::Insert)
            };
            SelectObject(draw.nmcd.hdc, status_font.into());
            SetTextColor(draw.nmcd.hdc, super::change_color(theme, kind));
            let mut status_rect = RECT {
                left: status_left,
                right: client.right - (12.0 * scale).round() as i32,
                ..label
            };
            DrawTextW(
                draw.nmcd.hdc,
                &mut [status as u16],
                &mut status_rect,
                DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
            if selected {
                fill(
                    draw.nmcd.hdc,
                    &RECT {
                        left: 0,
                        right: (2.0 * scale).round() as i32,
                        ..label
                    },
                    palette.accent,
                );
            }
            SelectObject(draw.nmcd.hdc, previous);
            Ok(())
        }
    }

    pub(super) unsafe fn control_color(dc: HDC, surface: bool, palette: Palette) -> isize {
        // SAFETY: WM_CTLCOLOR supplies this live HDC. The returned brush is a GDI stock object.
        unsafe {
            SetTextColor(dc, palette.foreground);
            SetBkColor(
                dc,
                if surface {
                    palette.surface
                } else {
                    palette.surface
                },
            );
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

    pub(super) unsafe fn draw_header(
        item: &DRAWITEMSTRUCT,
        title: &str,
        font: HFONT,
        counts_font: HFONT,
        theme: Theme,
        totals: (usize, usize),
    ) {
        let palette = theme.palette();
        // SAFETY: The owner-drawn STATIC owns this HDC. Fonts and text stay local to the callback.
        unsafe {
            fill(item.hDC, &item.rcItem, palette.raised);
            fill(
                item.hDC,
                &RECT {
                    top: item.rcItem.bottom - 1,
                    ..item.rcItem
                },
                palette.border,
            );
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(item.hwndItem);
            let scale = dpi as f32 / 96.0;
            let inset = (12.0 * scale).round() as i32;
            let mut glyph = item.rcItem;
            glyph.left += inset;
            glyph.right = glyph.left + (16.0 * scale).round() as i32;
            draw_icon(item.hDC, &glyph, FILE_ICON, palette.muted, theme, dpi);
            let previous = SelectObject(item.hDC, font.into());
            SetBkMode(item.hDC, TRANSPARENT);
            let mut rectangle = item.rcItem;
            rectangle.left = glyph.right + (8.0 * scale).round() as i32;
            rectangle.right -= inset;
            let mut added: Vec<u16> = format!("+{}", totals.0).encode_utf16().collect();
            let mut removed: Vec<u16> = format!("-{}", totals.1).encode_utf16().collect();
            let mut added_size = windows::Win32::Foundation::SIZE::default();
            let mut removed_size = windows::Win32::Foundation::SIZE::default();
            SelectObject(item.hDC, counts_font.into());
            GetTextExtentPoint32W(item.hDC, &added, &mut added_size);
            GetTextExtentPoint32W(item.hDC, &removed, &mut removed_size);
            let counts_left =
                (rectangle.right - added_size.cx - removed_size.cx - inset).max(rectangle.left);
            let mut counts_rect = RECT {
                left: counts_left,
                right: rectangle.right - removed_size.cx - inset,
                ..rectangle
            };
            SetTextColor(
                item.hDC,
                super::change_color(theme, soda_ui_contract::RowKind::Insert),
            );
            DrawTextW(
                item.hDC,
                &mut added,
                &mut counts_rect,
                DT_SINGLELINE | DT_VCENTER | DT_RIGHT | DT_NOPREFIX,
            );
            counts_rect.left = rectangle.right - removed_size.cx;
            counts_rect.right = rectangle.right;
            SetTextColor(
                item.hDC,
                super::change_color(theme, soda_ui_contract::RowKind::Delete),
            );
            DrawTextW(
                item.hDC,
                &mut removed,
                &mut counts_rect,
                DT_SINGLELINE | DT_VCENTER | DT_RIGHT | DT_NOPREFIX,
            );
            rectangle.right = (counts_left - inset).max(rectangle.left);
            let (directory, name) = title.rsplit_once(['/', '\\']).unwrap_or(("", title));
            let mut name_text: Vec<u16> = name.encode_utf16().collect();
            let mut name_size = windows::Win32::Foundation::SIZE::default();
            let name_font = HFONT(SendMessageW(item.hwndItem, WM_GETFONT, None, None).0 as *mut _);
            if !name_font.is_invalid() {
                SelectObject(item.hDC, name_font.into());
            }
            GetTextExtentPoint32W(item.hDC, &name_text, &mut name_size);
            SelectObject(item.hDC, font.into());
            if !directory.is_empty() {
                let mut directory_rect = rectangle;
                directory_rect.right = (rectangle.right - name_size.cx - inset).max(rectangle.left);
                let mut text: Vec<u16> = format!("{directory} /").encode_utf16().collect();
                SetTextColor(item.hDC, palette.muted);
                DrawTextW(
                    item.hDC,
                    &mut text,
                    &mut directory_rect,
                    DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS | DT_NOPREFIX,
                );
                let mut size = windows::Win32::Foundation::SIZE::default();
                GetTextExtentPoint32W(item.hDC, &text, &mut size);
                rectangle.left = (directory_rect.left
                    + size.cx.min(directory_rect.right - directory_rect.left)
                    + inset)
                    .min(rectangle.right);
            }
            if !name_font.is_invalid() {
                SelectObject(item.hDC, name_font.into());
            }
            SetTextColor(item.hDC, palette.foreground);
            DrawTextW(
                item.hDC,
                &mut name_text,
                &mut rectangle,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(item.hDC, previous);
        }
    }

    pub(super) unsafe fn draw_pane_label(
        item: &DRAWITEMSTRUCT,
        text: &str,
        font: HFONT,
        theme: Theme,
    ) {
        let palette = theme.palette();
        // SAFETY: The owned STATIC supplies its drawing HDC. Local text/fonts live until restored.
        unsafe {
            fill(item.hDC, &item.rcItem, palette.raised);
            fill(
                item.hDC,
                &RECT {
                    top: item.rcItem.bottom - 1,
                    ..item.rcItem
                },
                palette.border,
            );
            let mut rectangle = item.rcItem;
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(item.hwndItem);
            let inset = ((12 * dpi + 48) / 96) as i32;
            rectangle.left += inset;
            rectangle.right -= inset;
            let old = SelectObject(item.hDC, font.into());
            SetBkMode(item.hDC, TRANSPARENT);
            SetTextColor(item.hDC, palette.muted);
            if item.CtlID == 69 {
                let mut glyph = rectangle;
                glyph.right = glyph.left + ((16 * dpi + 48) / 96) as i32;
                draw_icon(item.hDC, &glyph, BRANCH_ICON, palette.muted, theme, dpi);
                rectangle.left = glyph.right + ((8 * dpi + 48) / 96) as i32;
                SetTextColor(item.hDC, palette.foreground);
            }
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(
                item.hDC,
                &mut wide,
                &mut rectangle,
                DT_SINGLELINE
                    | DT_VCENTER
                    | DT_END_ELLIPSIS
                    | DT_NOPREFIX
                    | if item.CtlID == 70 {
                        DT_RIGHT
                    } else {
                        DRAW_TEXT_FORMAT::default()
                    },
            );
            SelectObject(item.hDC, old);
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
            fill(
                dc,
                &RECT {
                    left: origin.x - window.left,
                    right: origin.x - window.left + client.right,
                    top,
                    bottom: top + 1,
                },
                palette.border,
            );
            ReleaseDC(Some(hwnd), dc);
            Ok(())
        }
    }

    pub(super) unsafe fn layout_toolbar(
        toolbar: HWND,
        position: &str,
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
                if command == THEME {
                    continue;
                }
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
            let mut theme_width = 0;
            let mut position_size = windows::Win32::Foundation::SIZE::default();
            let measured = (|| {
                for label in ["Light mode", "Dark mode"] {
                    let mut size = windows::Win32::Foundation::SIZE::default();
                    GetTextExtentPoint32W(dc, &label.encode_utf16().collect::<Vec<_>>(), &mut size)
                        .ok()?;
                    theme_width = theme_width.max(size.cx);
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
            let theme = TBBUTTONINFOW {
                cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
                dwMask: TBIF_SIZE | TBIF_STYLE,
                cx: u16::try_from(theme_width + i32::from(icon_width)).map_err(|_| {
                    super::invalid_text("native theme label exceeds its coordinate range")
                })?,
                fsStyle: BTNS_SHOWTEXT as u8,
                ..Default::default()
            };
            if SendMessageW(
                toolbar,
                TB_SETBUTTONINFOW,
                Some(WPARAM(THEME)),
                Some(LPARAM(&theme as *const _ as isize)),
            )
            .0 == 0
            {
                return Err(super::invalid_text("native theme label measurement failed"));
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
                            | REFRESH
                            | LIVE
                    ),
                )?;
            }
            // Ancillary actions stay in the menus. At narrow widths the change
            // pair also moves there, based on the real native measurements.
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

    pub(super) unsafe fn toolbar_draw(
        draw: &NMCUSTOMDRAW,
        all: bool,
        split: bool,
        all_files: bool,
        position: &str,
        live: bool,
        theme: Theme,
    ) -> isize {
        // SAFETY: NM_CUSTOMDRAW supplies this owned toolbar's HDC and item rectangle for this callback.
        unsafe {
            let palette = theme.palette();
            if draw.dwDrawStage == CDDS_PREPAINT {
                fill(draw.hdc, &draw.rc, palette.surface);
                return (CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT) as isize;
            }
            if draw.dwDrawStage == CDDS_POSTPAINT {
                let scale =
                    windows::Win32::UI::HiDpi::GetDpiForWindow(draw.hdr.hwndFrom) as f32 / 96.0;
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
                        if index > 0 && TOOLBAR[index - 1].0 == SPLIT {
                            let center = (rect.top + rect.bottom) / 2;
                            let left = (rect.left + rect.right) / 2;
                            fill(
                                draw.hdc,
                                &RECT {
                                    left,
                                    right: left + (scale.round() as i32).max(1),
                                    top: center - (9.0 * scale).round() as i32,
                                    bottom: center + (9.0 * scale).round() as i32,
                                },
                                palette.border,
                            );
                        }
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
                SINGLE_FILE => !all_files,
                ALL_FILES => all_files,
                CHANGES => !all,
                ALL => all,
                UNIFIED => !split,
                SPLIT => split,
                LIVE => live,
                _ => false,
            };
            let disabled = draw.uItemState.contains(CDIS_DISABLED) && command != LIVE;
            let segment = matches!(
                command,
                SINGLE_FILE | ALL_FILES | CHANGES | ALL | UNIFIED | SPLIT
            );
            let background = if active && segment {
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
                if command == CHANGE_POSITION {
                    background
                } else {
                    palette.border
                },
            );
            let mut group = rect;
            let pair = match command {
                SINGLE_FILE | ALL_FILES => Some((SINGLE_FILE, ALL_FILES)),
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
            RestoreDC(draw.hdc, saved);
            SelectObject(draw.hdc, brush);
            SelectObject(draw.hdc, pen);
            SetBkMode(draw.hdc, TRANSPARENT);
            let foreground = if disabled {
                palette.muted
            } else if command == LIVE && live {
                rgb(46, 160, 67)
            } else if active && segment {
                palette.accent
            } else {
                palette.foreground
            };
            SetTextColor(draw.hdc, foreground);
            if is_icon(command) && command != THEME {
                draw_icon(
                    draw.hdc,
                    &rect,
                    command,
                    foreground,
                    theme,
                    windows::Win32::UI::HiDpi::GetDpiForWindow(draw.hdr.hwndFrom),
                );
                return CDRF_SKIPDEFAULT as isize;
            }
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
            let text = if command == THEME {
                let mut glyph = rect;
                glyph.right = glyph.left + (rect.bottom - rect.top);
                draw_icon(
                    draw.hdc,
                    &glyph,
                    command,
                    if disabled {
                        palette.muted
                    } else {
                        palette.foreground
                    },
                    theme,
                    windows::Win32::UI::HiDpi::GetDpiForWindow(draw.hdr.hwndFrom),
                );
                rect.left = glyph.right;
                if theme == Theme::Dark {
                    "Light mode"
                } else {
                    "Dark mode"
                }
            } else if command == CHANGE_POSITION {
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
            REFRESH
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
            super::PREVIOUS_CHANGE_COMMAND => asset!("arrow-up"),
            super::NEXT_CHANGE_COMMAND => asset!("arrow-down"),
            super::PREVIOUS_FILE_COMMAND => asset!("arrow-left"),
            super::NEXT_FILE_COMMAND => asset!("arrow-right"),
            PREVIOUS_SOURCE => asset!("chevron-left"),
            NEXT_SOURCE => asset!("chevron-right"),
            MORE_NAVIGATION => asset!("more"),
            REFRESH => asset!("refresh"),
            HEADER => asset!("lock"),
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
                // Exact reference image dimensions, scaled to the drawing DC's DPI.
                let dips = if command == HEADER { 14 } else { 15 };
                let size = ((dips * dpi + 48) / 96) as i32;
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

    pub(super) unsafe fn shortcut(message: &MSG, frame: HWND) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        if !matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
            return false;
        }
        // SAFETY: The publishing STA dispatches its live MSG to its owned frame without retaining pointers.
        unsafe {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let command = match message.wParam.0 {
                0x4c if ctrl && shift => THEME,
                0x50 if ctrl => FIND,
                0xdc if ctrl => super::SPLIT_COMMAND,
                key if key == VK_F5.0 as usize => REFRESH,
                key if key == VK_F8.0 as usize => super::STATUS_DETAILS_COMMAND,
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
                _ => return false,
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
const SOURCE_DETAILS_COMMAND: usize = 6;
const PREVIOUS_CHANGE_COMMAND: usize = 7;
const NEXT_CHANGE_COMMAND: usize = 8;
const ASSIGN_FILE_COMMAND: usize = 9;
const REVERT_FILE_COMMAND: usize = 13;
const ACTION_STATUS_CONTROL: usize = 14;
const STATUS_DETAILS_COMMAND: usize = 77;
// winuser.h: SS_OWNERDRAW | SS_NOPREFIX | SS_NOTIFY. These STATIC styles are not
// exported by the pinned windows bindings.
const STATUS_STYLE: WINDOW_STYLE = WINDOW_STYLE(0x000d | 0x0080 | 0x0100);
const ASSIGN_LINE_COMMAND: usize = 15;
const ACTION_LINE_CONTROL: usize = 16;
const REVERT_CL_COMMAND: usize = 17;
const SUBMIT_CL_COMMAND: usize = 18;
const RESOLVE_FILE_COMMAND: usize = 19;
const RESOLVE_CHUNK_COMMAND: usize = 20;
const MERGE_REFERENCE_CONTROL: usize = 21;
const MERGE_CHUNK_CONTROL: usize = 22;
const MERGE_PREVIEW_CONTROL: usize = 23;
const HISTORY_SOURCE_CONTROL: usize = 24;
const APPLY_ACTION_COMMAND: usize = 10;
const CANCEL_ACTION_COMMAND: usize = 11;
const ACTION_INPUT_CONTROL: usize = 12;
const REVIEW_NOTES_COMMAND: usize = 40;
const BLAME_OLD_COMMAND: usize = 41;
const BLAME_NEW_COMMAND: usize = 42;
const POST_NOTE_COMMAND: usize = 43;
const REPLY_NOTE_COMMAND: usize = 44;
const CLOSE_REVIEW_COMMAND: usize = 45;
const REVIEW_THREAD_CONTROL: usize = 46;
const REVIEW_INPUT_CONTROL: usize = 47;
const REVIEW_TEXT_CONTROL: usize = 48;

static WORKER_EXITED: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
static MODAL_ENTERED: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);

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

pub fn request_owned_source_details() -> Result<(), String> {
    unsafe {
        let frame = FindWindowW(w!("SodaNativeReview"), w!("sd vdiff"))
            .map_err(|error| error.to_string())?;
        PostMessageW(
            Some(frame),
            WM_COMMAND,
            WPARAM(SOURCE_DETAILS_COMMAND),
            LPARAM(0),
        )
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
    source_details: bool,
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
        source_details: true,
        split: true,
    }
}
const RANGE_SCROLL_MESSAGE: u32 = WM_APP;
const LIVE_ADOPT_MESSAGE: u32 = WM_APP + 2;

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceIdentity {
    WorkingSet,
    History { oid: String },
    Unspecified,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileBodyOwner {
    pub source_identity: SourceIdentity,
    pub binding_revision: u64,
    pub inventory_revision: u64,
    pub content_generation: Option<u64>,
    pub file_identity: (String, String),
    pub document_request: u64,
}

#[derive(Debug)]
pub struct FileBodyReply {
    pub owner: FileBodyOwner,
    pub content_generation: u64,
    pub result: Result<TextFile, String>,
}

#[derive(Debug)]
pub enum SourceLiveCommand {
    LoadFileBody {
        owner: FileBodyOwner,
        reply: mpsc::Sender<FileBodyReply>,
    },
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
    pub adopt: ViewerAdopt,
    pub sources: Vec<(String, String)>,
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
    pub sources: Vec<(String, String)>,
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
    file: usize,
    source_start: Option<usize>,
    shared_source_start: Option<usize>,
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
            file: self.file,
            source_start: self.source_start.unwrap_or(0),
            start: self.start + self.body,
            end: self.start + self.text.text().len(),
            side: self.side,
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
    file: usize,
    source_start: usize,
    start: usize,
    end: usize,
    side: bool,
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

struct FileBodySlot {
    identity: (String, String),
    body: Option<TextFile>,
    error: Option<String>,
    confirmed: bool,
}

#[derive(Default)]
struct ContinuousDocument {
    request: u64,
    owner: Option<DocumentOwner>,
    epoch: Option<u64>,
    candidate_epoch: Option<u64>,
    reuse_candidates: bool,
    in_flight: Option<FileBodyOwner>,
    slots: Vec<FileBodySlot>,
    versions: Vec<u64>,
}

#[derive(Clone)]
struct SourcePoint {
    identity: (String, String),
    offset: usize,
}

#[derive(Clone)]
struct SourceSelection {
    start: SourcePoint,
    end: SourcePoint,
    side: bool,
}

#[derive(Clone)]
struct ViewportAnchor {
    identity: (String, String),
    source: Option<(bool, usize)>,
    offset: f32,
}

#[derive(Clone, Copy)]
struct TreeViewport {
    first: HTREEITEM,
    horizontal: i32,
    top: i32,
}

#[repr(C)]
struct NativeCopyData {
    dw_data: usize,
    cb_data: u32,
    lp_data: *mut c_void,
}

#[derive(Clone)]
#[cfg(test)]
enum TextRequestKind {
    Hit((i32, i32)),
    Rectangles(usize, usize),
    Select(usize, usize),
}
#[cfg(test)]
enum TextReply {
    Hit(usize),
    Rectangles(Vec<f64>),
    Selected,
}
#[cfg(test)]
struct TextRequest {
    presentation: u64,
    kind: TextRequestKind,
    result: RefCell<Option<windows::core::Result<TextReply>>>,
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
    chrome: shell::Chrome,
    all_lines: Cell<bool>,
    all_files: Cell<bool>,
    section_folds: RefCell<Vec<FoldState>>,
    sections: RefCell<Vec<SectionBounds>>,
    document: RefCell<ContinuousDocument>,
    body_reply: mpsc::Sender<FileBodyReply>,
    body_results: RefCell<Receiver<FileBodyReply>>,
    source_selection: RefCell<Option<SourceSelection>>,
    source_drag: RefCell<Option<SourcePoint>>,
    viewport_anchor: RefCell<Option<ViewportAnchor>>,
    header_anchor: RefCell<Option<ViewportAnchor>>,
    tree_viewport: Cell<Option<TreeViewport>>,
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
    header_caption: RefCell<Option<String>>,
    render_work: Cell<RenderWork>,
    folds: RefCell<FoldState>,
    fold_bounds: RefCell<Vec<FoldBounds>>,
    focused_fold: Cell<Option<usize>>,
    overview: RefCell<Overview>,
    anchor: Cell<Option<(usize, bool)>>,
    active_side: Cell<bool>,
    sidebar_dips: Cell<Option<f32>>,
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
    live_source_identity: RefCell<SourceIdentity>,
    live_binding_revision: Cell<u64>,
    live_inventory_revision: Cell<u64>,
    live_generation: Cell<u64>,
    live_active: RefCell<Option<(String, String)>>,
    live_identities: RefCell<Vec<(String, String)>>,
    live_loading: Cell<bool>,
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
    live_actions_enabled: Cell<bool>,
    merge_reference: HWND,
    merge_chunk: HWND,
    merge_preview: HWND,
    review: ReviewPanel,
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

struct SectionBounds {
    file: usize,
    owner: DocumentOwner,
    identity: (String, String),
    // The first file owns the leading padding. Paint rows retain their actual bounds.
    top: f32,
    header_bottom: f32,
    start: usize,
}

#[derive(PartialEq)]
struct PaintKey {
    presentation: u64,
    owner: DocumentOwner,
    generation: u64,
    selected: Option<usize>,
    split: bool,
    all_files: bool,
    all_lines: bool,
    width: u32,
    height: u32,
    dpi: (u32, u32),
    theme: shell::Theme,
}

impl PaintKey {
    fn same_file_geometry(&self, other: &Self) -> bool {
        // The caller also checks exact projected source identity.
        // Revalidating its epoch does not change that source's geometry.
        self.owner.same_binding(&other.owner)
            && self.selected == other.selected
            && self.split == other.split
            && self.all_files == other.all_files
            && self.all_lines == other.all_lines
            && self.width == other.width
            // Viewport height changes the page and overview, not source wrapping.
            && self.dpi == other.dpi
            && self.theme == other.theme
    }
}

#[derive(Clone, PartialEq)]
struct FileMeasureStamp {
    request: u64,
    epoch: Option<u64>,
    version: u64,
    confirmed: bool,
    error: Option<String>,
    source_error: Option<String>,
}

#[derive(Clone)]
struct ProjectedFile {
    file: Rc<TextFile>,
    stamp: Option<FileMeasureStamp>,
}

struct MeasuredFile {
    index: usize,
    projected: ProjectedFile,
    top: f32,
    bottom: f32,
    start: usize,
    layouts: std::ops::Range<usize>,
    paint: std::ops::Range<usize>,
    rows: std::ops::Range<usize>,
    folds: std::ops::Range<usize>,
    changes: std::ops::Range<usize>,
    expanded: Vec<std::ops::Range<usize>>,
    lines: Option<Rc<Vec<usize>>>,
}

impl MeasuredFile {
    fn finish(&mut self, bottom: f32, ends: [usize; 5]) {
        self.bottom = bottom;
        self.layouts.end = ends[0];
        self.paint.end = ends[1];
        self.rows.end = ends[2];
        self.folds.end = ends[3];
        self.changes.end = ends[4];
    }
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
    Header,
    Notice,
    Fold(usize),
    Source {
        kind: RowKind,
        column_x: f32,
        column_width: f32,
        gutters: Vec<(IDWriteTextLayout, f32, windows::Win32::Foundation::COLORREF)>,
    },
}

#[derive(Clone)]
struct RowPaint {
    run: usize,
    top: f32,
    bottom: f32,
    kind: RowPaintKind,
}

struct MeasuredPaint {
    key: PaintKey,
    rows: Vec<RowPaint>,
    overview: windows::Win32::Graphics::Direct2D::ID2D1Bitmap,
    navigation: Vec<ChangeNavigation>,
    // The same canonical layouts as State.layouts, not a second native layout cache.
    layouts: Rc<Vec<LayoutRun>>,
    files: Vec<MeasuredFile>,
}

#[derive(Default)]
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
    all_files: bool,
    sections: &'a [SectionBounds],
    owner: &'a DocumentOwner,
    top: f32,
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
        if self.all_files {
            return self
                .sections
                .iter()
                .rev()
                .find(|section| section.owner == *self.owner && section.top <= self.top)
                .map(|section| section.identity.clone());
        }
        self.files.get(self.selected.get()).map(|file| {
            (
                file.path.clone(),
                self.identities
                    .get(self.selected.get())
                    .map_or(String::new(), |identity| identity.1.clone()),
            )
        })
    }

    fn title(&self) -> String {
        self.identity().map_or_else(
            || {
                if self.all_files && !self.files.is_empty() {
                    "Loading file layout".to_owned()
                } else {
                    "No file selected".to_owned()
                }
            },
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

    fn text(&self) -> String {
        format!("{}\nRead-only diff", self.title())
    }
}

struct ReviewPanel {
    open: Cell<bool>,
    owner: RefCell<Option<NativeActionOwner>>,
    in_flight: Cell<bool>,
    reply: mpsc::Sender<NativeContextReply>,
    results: RefCell<Receiver<NativeContextReply>>,
    threads: RefCell<Vec<(String, String)>>,
    input: HWND,
    text: HWND,
    thread: HWND,
    buttons: [HWND; 3],
}

impl ReviewPanel {
    fn controls(&self) -> [HWND; 6] {
        [
            self.input,
            self.text,
            self.thread,
            self.buttons[0],
            self.buttons[1],
            self.buttons[2],
        ]
    }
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
                let run = &layouts[row.run];
                let mut foreground = palette.foreground;
                match &row.kind {
                    RowPaintKind::Header | RowPaintKind::Fold(_) => {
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
                        foreground = match row.kind {
                            RowPaintKind::Header if run.file == self.selected.get() => {
                                palette.accent
                            }
                            RowPaintKind::Header => palette.foreground,
                            RowPaintKind::Fold(index) if self.focused_fold.get() == Some(index) => {
                                palette.accent
                            }
                            _ => palette.muted,
                        };
                        if matches!(row.kind, RowPaintKind::Fold(_)) {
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
                            if self.focused_fold.get().is_none() {
                                foreground = palette.faint;
                            }
                        }
                    }
                    RowPaintKind::Notice => foreground = palette.muted,
                    RowPaintKind::Source {
                        kind,
                        column_x,
                        column_width,
                        gutters,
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
                        let selected = if self.all_files.get() {
                            self.source_selection
                                .borrow()
                                .as_ref()
                                .and_then(|selection| self.selected_run(run, selection))
                        } else {
                            selection.filter(|selection| selection.side == run.side)
                        };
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
            && paint.key.generation == self.measurement_generation()
            && paint.key.split == self.split.get()
            && paint.key.all_files == self.all_files.get()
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
    bottom: f32,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Err(error) = self.retire_visible() {
            *self.error.borrow_mut() = Some(error.to_string());
        }
        // SAFETY: The boxed owner clears its own window pointers before fields drop, including on unwinding.
        unsafe {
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
            for hwnd in [self.tree, self.toolbar] {
                if IsWindow(Some(hwnd)).as_bool() {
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

    fn retire_document(&self) -> windows::core::Result<()> {
        let mut document = self.document.borrow_mut();
        document.request = document
            .request
            .checked_add(1)
            .ok_or_else(|| invalid_text("native document request identity exhausted"))?;
        if let Some(epoch) = document.epoch.take() {
            document.candidate_epoch = Some(epoch);
        }
        for slot in &mut document.slots {
            slot.confirmed = false;
        }
        Ok(())
    }

    fn begin_document(&self) -> windows::core::Result<()> {
        self.retire_document()?;
        if !self.all_files.get() || !matches!(self.live, Some(LiveBridge::Sources(_))) {
            return Ok(());
        }
        let owner = self.document_owner();
        let identities = self.live_identities.borrow().clone();
        let selected = self.selected.get();
        let files = self.files.borrow();
        let mut document = self.document.borrow_mut();
        let same_owner = document.owner.as_ref() == Some(&owner);
        let same_inventory = document
            .owner
            .as_ref()
            .is_some_and(|previous| previous.same_binding(&owner))
            && document
                .slots
                .iter()
                .map(|slot| &slot.identity)
                .eq(identities.iter());
        document.reuse_candidates = same_owner
            && same_inventory
            && !self.live_loading.get()
            && self.live_source_error.borrow().is_none()
            && document
                .slots
                .get(selected)
                .and_then(|slot| slot.body.as_ref())
                == files.get(selected);
        if !same_inventory {
            document.slots = identities
                .into_iter()
                .map(|identity| FileBodySlot {
                    identity,
                    body: None,
                    error: None,
                    confirmed: false,
                })
                .collect();
            document.candidate_epoch = None;
        }
        document.owner = Some(owner);
        drop(document);
        drop(files);
        Ok(())
    }

    fn schedule_file_body(&self) -> windows::core::Result<()> {
        let Some(LiveBridge::Sources(runtime)) = self.live.as_ref() else {
            return Ok(());
        };
        if !self.all_files.get()
            || self.live_loading.get()
            || self.live_source_error.borrow().is_some()
        {
            return Ok(());
        }
        let owner = {
            let mut document = self.document.borrow_mut();
            if document.in_flight.is_some()
                || document.owner.as_ref() != Some(&self.document_owner())
            {
                return Ok(());
            }
            let focus = self
                .pending_focus
                .borrow()
                .as_ref()
                .filter(|identity| self.live_active.borrow().as_ref() == Some(*identity))
                .and_then(|identity| {
                    document
                        .slots
                        .iter()
                        .position(|slot| &slot.identity == identity)
                });
            let index = if focus.is_some() {
                focus
            } else if document.epoch.is_none() {
                Some(self.selected.get())
            } else {
                document.slots.iter().position(|slot| !slot.confirmed)
            };
            let Some(slot) = index.and_then(|index| document.slots.get(index)) else {
                return Ok(());
            };
            let owner = FileBodyOwner {
                source_identity: self.live_source_identity.borrow().clone(),
                binding_revision: self.live_binding_revision.get(),
                inventory_revision: self.live_inventory_revision.get(),
                content_generation: document.epoch,
                file_identity: slot.identity.clone(),
                document_request: document.request,
            };
            document.in_flight = Some(owner.clone());
            owner
        };
        runtime
            .commands
            .send(SourceLiveCommand::LoadFileBody {
                owner,
                reply: self.body_reply.clone(),
            })
            .map_err(|e| invalid_text(format!("native file body request failed: {e}")))
    }

    fn apply_file_bodies(&self) -> windows::core::Result<()> {
        let replies: Vec<_> = self.body_results.borrow().try_iter().collect();
        for reply in replies {
            let current_request = self.all_files.get()
                && self.document.borrow().in_flight.as_ref() == Some(&reply.owner)
                && self.document.borrow().request == reply.owner.document_request
                && self.document_owner()
                    == DocumentOwner {
                        source: reply.owner.source_identity.clone(),
                        binding: reply.owner.binding_revision,
                        inventory: reply.owner.inventory_revision,
                    };
            let current = current_request
                && reply
                    .owner
                    .content_generation
                    .is_none_or(|epoch| epoch == reply.content_generation);
            if self.document.borrow().in_flight.as_ref() == Some(&reply.owner) {
                self.document.borrow_mut().in_flight = None;
            }
            if !current {
                (self.diagnostic)(&format!(
                    "native file body rejected: stale request={} file={} cl={}",
                    reply.owner.document_request,
                    reply.owner.file_identity.0,
                    reply.owner.file_identity.1
                ))
                .map_err(invalid_text)?;
                if current_request {
                    self.live_source_error.replace(Some(
                        "Source content changed. Refresh the source before using file actions."
                            .into(),
                    ));
                    self.pending_focus.replace(None);
                    self.live_confirmed.replace(None);
                    self.source_selection.replace(None);
                    self.source_drag.replace(None);
                    self.anchor.set(None);
                    // SAFETY: A stale source retires only this pane's own drag capture.
                    unsafe {
                        if windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() == self.pane {
                            ReleaseCapture()?;
                        }
                    }
                    self.retire_document()?;
                    self.replace_presentation()?;
                }
                continue;
            }
            self.capture_viewport_anchor();
            let mut invalidated = false;
            let mut changed = false;
            let mut focused_body = None;
            {
                let mut document = self.document.borrow_mut();
                document.in_flight = None;
                if document.epoch.is_none() {
                    let reuse = document.reuse_candidates
                        && document.candidate_epoch == Some(reply.content_generation)
                        && reply.result.as_ref().ok()
                            == document
                                .slots
                                .iter()
                                .find(|slot| slot.identity == reply.owner.file_identity)
                                .and_then(|slot| slot.body.as_ref());
                    for slot in &mut document.slots {
                        slot.confirmed = reuse && slot.body.is_some();
                    }
                    invalidated = !reuse
                        && (self.source_selection.borrow().is_some()
                            || self.source_drag.borrow().is_some());
                    document.epoch = Some(reply.content_generation);
                    document.candidate_epoch = Some(reply.content_generation);
                }
                let index = document
                    .slots
                    .iter()
                    .position(|slot| slot.identity == reply.owner.file_identity)
                    .ok_or_else(|| invalid_text("native body reply has no exact inventory slot"))?;
                let slot = &mut document.slots[index];
                changed |= match &reply.result {
                    Ok(file) => slot.error.is_some() || slot.body.as_ref() != Some(file),
                    Err(_) => true,
                };
                invalidated |= slot.body.is_some()
                    && reply
                        .result
                        .as_ref()
                        .ok()
                        .is_some_and(|file| Some(file) != slot.body.as_ref())
                    && self
                        .source_selection
                        .borrow()
                        .as_ref()
                        .is_some_and(|selection| {
                            selection.start.identity == slot.identity
                                || selection.end.identity == slot.identity
                        });
                match reply.result {
                    Ok(file) if file.path == slot.identity.0 => {
                        slot.body = Some(file);
                        slot.error = None;
                    }
                    Ok(_) => {
                        slot.error =
                            Some("Source body path does not match its requested file.".into())
                    }
                    Err(error) => slot.error = Some(error),
                }
                slot.confirmed = true;
                if (self.pending_focus.borrow().as_ref() == Some(&slot.identity)
                    || self.selected.get() == index)
                    && self.live_active.borrow().as_ref() == Some(&slot.identity)
                {
                    focused_body = Some((index, slot.body.clone(), slot.error.clone()));
                }
                if changed {
                    let count = document.slots.len();
                    document.versions.resize(count, 0);
                    document.versions[index] = document.versions[index]
                        .checked_add(1)
                        .ok_or_else(|| invalid_text("native file measurement version exhausted"))?;
                }
            }
            if let Some((index, file, error)) = focused_body {
                self.pending_focus.replace(None);
                if let Some(error) = error {
                    self.files.borrow_mut()[index].notice = Some(format!("Source error: {error}"));
                    self.live_confirmed.replace(None);
                } else if let Some(file) = file {
                    self.files.borrow_mut()[index] = file;
                    self.live_confirmed
                        .replace(self.live_active.borrow().clone());
                }
            }
            if invalidated {
                self.source_selection.replace(None);
                self.source_drag.replace(None);
                self.set_action_status("Selection cleared: the source content changed.")?;
            }
            if changed {
                self.replace_presentation()?;
            } else {
                self.publish_command_state()?;
            }
        }
        self.schedule_file_body()
    }

    fn capture_viewport_anchor(&self) {
        if !self.all_files.get() || self.viewport_anchor.borrow().is_some() {
            return;
        }
        if let Some(anchor) = self.header_anchor.borrow().clone() {
            self.viewport_anchor.replace(Some(anchor));
            return;
        }
        let top = self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
        let sections = self.sections.borrow();
        if let Some(section) = sections
            .iter()
            .find(|section| top >= section.top && top < section.header_bottom)
        {
            if let Some(identity) = self.document_identity(section.file) {
                self.viewport_anchor.replace(Some(ViewportAnchor {
                    identity,
                    source: None,
                    offset: top - section.top,
                }));
            }
            return;
        }
        let layouts = self.layouts.borrow();
        if let Some(run) = layouts.iter().filter(|run| run.selectable).min_by(|a, b| {
            let distance = |run: &LayoutRun| (run.y - top).max(0.0).max(top - run.y - run.height);
            distance(a).total_cmp(&distance(b))
        }) {
            if let (Some(identity), Some(source)) =
                (self.document_identity(run.file), run.source_start)
            {
                self.viewport_anchor.replace(Some(ViewportAnchor {
                    identity,
                    source: Some((run.side, source)),
                    offset: top - run.y,
                }));
            }
        }
    }

    fn restore_viewport_anchor(&self) -> windows::core::Result<bool> {
        let Some(anchor) = self.viewport_anchor.borrow_mut().take() else {
            return Ok(false);
        };
        let file = (0..self.files.borrow().len())
            .find(|index| self.document_identity(*index).as_ref() == Some(&anchor.identity));
        let Some(file) = file else {
            return Ok(false);
        };
        let y = if let Some((side, source)) = anchor.source {
            self.layouts
                .borrow()
                .iter()
                .find(|run| {
                    run.file == file && run.side == side && run.source_start == Some(source)
                })
                .map(|run| run.y)
        } else {
            self.sections
                .borrow()
                .iter()
                .find(|section| section.file == file)
                .map(|section| section.top)
        };
        let previous = self.scroll_y.get();
        if let Some(y) = y {
            self.set_scroll_preserving_owner(
                ((y + anchor.offset) * self.dpi_y.get() as f32 / 96.0).round() as i32,
            )?;
        }
        Ok(previous != self.scroll_y.get())
    }

    fn file_index(&self, identity: &(String, String)) -> Option<usize> {
        (0..self.files.borrow().len())
            .find(|index| self.document_identity(*index).as_ref() == Some(identity))
    }

    fn tree_item_rect(&self, item: HTREEITEM) -> windows::core::Result<RECT> {
        use windows::Win32::UI::Controls::TVM_GETITEMRECT;
        let mut rect = RECT::default();
        // SAFETY: The stack-owned RECT has room for the pointer-sized input item and synchronous output.
        unsafe {
            // TVM_GETITEMRECT takes an HTREEITEM in the RECT's first pointer-sized slot.
            std::ptr::write_unaligned((&mut rect as *mut RECT).cast::<HTREEITEM>(), item);
            if SendMessageW(
                self.tree,
                TVM_GETITEMRECT,
                Some(WPARAM(0)),
                Some(LPARAM(&mut rect as *mut _ as isize)),
            )
            .0 == 0
            {
                return Err(invalid_text("native sidebar item geometry is unavailable"));
            }
        }
        Ok(rect)
    }

    fn capture_tree_viewport(&self) -> windows::core::Result<()> {
        use windows::Win32::UI::Controls::{TVGN_FIRSTVISIBLE, TVM_GETNEXTITEM};
        if !self.all_files.get() || self.tree.is_invalid() || self.tree_viewport.get().is_some() {
            return Ok(());
        }
        // SAFETY: The synchronous query borrows only the owned tree on its STA.
        let first = HTREEITEM(unsafe {
            SendMessageW(
                self.tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_FIRSTVISIBLE as usize)),
                None,
            )
            .0
        });
        if first.0 == 0 {
            return Ok(());
        }
        let mut horizontal = SCROLLINFO {
            cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
            fMask: SIF_POS,
            ..Default::default()
        };
        // SAFETY: The initialized stack structure is borrowed only for this owned-tree query.
        unsafe {
            GetScrollInfo(self.tree, SB_HORZ, &mut horizontal)?;
        }
        self.tree_viewport.set(Some(TreeViewport {
            first,
            horizontal: horizontal.nPos,
            top: self.tree_item_rect(first)?.top,
        }));
        Ok(())
    }

    fn restore_tree_viewport(&self) -> windows::core::Result<()> {
        use windows::Win32::UI::Controls::{TVGN_FIRSTVISIBLE, TVM_SELECTITEM};
        let Some(viewport) = self.tree_viewport.take() else {
            return Ok(());
        };
        // SAFETY: The retained tree items belong to this unchanged owned tree and synchronous messages.
        unsafe {
            if SendMessageW(
                self.tree,
                TVM_SELECTITEM,
                Some(WPARAM(TVGN_FIRSTVISIBLE as usize)),
                Some(LPARAM(viewport.first.0)),
            )
            .0 == 0
            {
                return Err(invalid_text(
                    "native sidebar could not restore its first visible item",
                ));
            }
            // This native control consumes a 16-bit scrollbar message position.
            let horizontal = u16::try_from(viewport.horizontal).map_err(|_| {
                invalid_text(
                    "native sidebar horizontal offset exceeds its message coordinate range",
                )
            })?;
            SendMessageW(
                self.tree,
                WM_HSCROLL,
                Some(WPARAM(
                    SB_THUMBPOSITION.0 as usize | ((horizontal as usize) << 16),
                )),
                None,
            );
        }
        if self.tree_item_rect(viewport.first)?.top != viewport.top {
            return Err(invalid_text(
                "native sidebar could not preserve its first visible item offset",
            ));
        }
        Ok(())
    }

    fn navigate_clicked_tree_file(&self) -> windows::core::Result<()> {
        use windows::Win32::UI::Controls::{TVHITTESTINFO, TVM_HITTEST};
        let mut hit = TVHITTESTINFO::default();
        // SAFETY: Native queries borrow the stack-owned hit structure only for this owned tree.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut hit.pt)?;
            windows::Win32::Graphics::Gdi::ScreenToClient(self.tree, &mut hit.pt).ok()?;
            SendMessageW(
                self.tree,
                TVM_HITTEST,
                None,
                Some(LPARAM(&mut hit as *mut _ as isize)),
            );
        }
        if self
            .tree_items
            .borrow()
            .get(self.selected.get())
            .copied()
            .is_some_and(|item| item.0 != 0 && item == hit.hItem)
        {
            self.focus_file(self.selected.get(), true)?;
        }
        Ok(())
    }

    fn navigate_header(&self, index: usize) -> windows::core::Result<()> {
        let top = self
            .sections
            .borrow()
            .iter()
            .find(|section| section.file == index)
            .map(|section| section.top);
        if let Some(top) = top {
            // A rounded-down pixel still belongs to the preceding file.
            self.set_scroll((top * self.dpi_y.get() as f32 / 96.0).ceil() as i32)?;
            let identity = self.document_identity(index).ok_or_else(unavailable)?;
            let anchor = ViewportAnchor {
                identity,
                source: None,
                offset: self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32 - top,
            };
            self.header_anchor.replace(Some(anchor.clone()));
            self.viewport_anchor.replace(Some(anchor));
        }
        Ok(())
    }

    fn focus_file(&self, index: usize, header: bool) -> windows::core::Result<()> {
        let target = self
            .document_identity(index)
            .ok_or_else(|| invalid_text("native file focus is outside the source inventory"))?;
        self.capture_tree_viewport()?;
        let same = self.live_same_presented_file(self.selected.get(), index);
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
        if header {
            self.navigate_header(index)?;
        }
        if !same && self.pending_focus.borrow().as_ref() != Some(&target) {
            self.selected_change.set(None);
            self.pending_focus.replace(Some(target));
            self.request_live_select(index)?;
        } else {
            self.sync_file_header()?;
            self.publish_command_state()?;
        }
        self.restore_tree_viewport()
    }

    fn follow_visible_file(&self, user_scroll: bool) -> windows::core::Result<()> {
        if self.review.open.get() && self.review.owner.borrow().is_some() {
            return Ok(());
        }
        if !user_scroll && self.live.is_none() {
            if let (Some(active), Some(selected)) = (
                self.live_active.borrow().as_ref().cloned(),
                self.document_identity(self.selected.get()),
            ) {
                if active == selected {
                    return Ok(());
                }
            }
        }
        if !self.all_files.get()
            || self.applying_adopt.get()
            || self.measured_paint.borrow().as_ref().is_none_or(|paint| {
                paint.key.presentation != self.presentation.get()
                    || paint.key.owner != self.document_owner()
                    || !Rc::ptr_eq(&paint.layouts, &self.layouts.borrow())
            })
        {
            return Ok(());
        }
        let top = self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
        let index = {
            let sections = self.sections.borrow();
            sections
                .partition_point(|section| section.top <= top)
                .checked_sub(1)
                .map(|index| sections[index].file)
        };
        let Some(index) = index.filter(|index| *index != self.selected.get()) else {
            return Ok(());
        };
        let identity = self.document_identity(index).ok_or_else(unavailable)?;
        self.selected.set(index);
        self.selected_change.set(None);
        self.action_context.replace(None);
        if self.live.is_some() {
            self.pending_focus.replace(Some(identity));
            self.request_live_select(index)?;
        } else {
            self.live_active.replace(Some(identity));
            self.publish_command_state()?;
        }
        self.select_sidebar_owner(index)
    }

    fn select_sidebar_owner(&self, index: usize) -> windows::core::Result<()> {
        use windows::Win32::UI::Controls::{
            TVGN_CARET, TVM_ENSUREVISIBLE, TVM_GETITEMRECT, TVM_SELECTITEM,
        };
        let Some(item) = self
            .tree_items
            .borrow()
            .get(index)
            .copied()
            .filter(|item| item.0 != 0)
        else {
            if !self.tree.is_invalid() {
                self.capture_tree_viewport()?;
                let applying = self.applying_adopt.replace(true);
                // SAFETY: A filtered-out owner must not leave another file highlighted.
                let selected = unsafe {
                    SendMessageW(
                        self.tree,
                        TVM_SELECTITEM,
                        Some(WPARAM(TVGN_CARET as usize)),
                        Some(LPARAM(0)),
                    )
                };
                self.applying_adopt.set(applying);
                if selected.0 == 0 {
                    return Err(invalid_text(
                        "native tree could not clear its filtered file selection",
                    ));
                }
                self.restore_tree_viewport()?;
            }
            return Ok(());
        };
        let mut client = RECT::default();
        let mut rect = RECT::default();
        // SAFETY: TVM_GETITEMRECT uses RECT's first pointer-sized bytes for its owned HTREEITEM.
        let visible = unsafe {
            GetClientRect(self.tree, &mut client)?;
            (&mut rect as *mut RECT)
                .cast::<HTREEITEM>()
                .write_unaligned(item);
            SendMessageW(
                self.tree,
                TVM_GETITEMRECT,
                Some(WPARAM(1)),
                Some(LPARAM(&mut rect as *mut RECT as isize)),
            )
            .0 != 0
                && rect.bottom > client.top
                && rect.top < client.bottom
        };
        if visible {
            self.capture_tree_viewport()?;
        }
        let applying = self.applying_adopt.replace(true);
        // SAFETY: Only this hidden or visible viewer's own tree receives these synchronous messages.
        unsafe {
            SendMessageW(
                self.tree,
                TVM_SELECTITEM,
                Some(WPARAM(TVGN_CARET as usize)),
                Some(LPARAM(item.0)),
            );
        }
        self.applying_adopt.set(applying);
        if visible {
            self.restore_tree_viewport()?;
        } else {
            self.tree_viewport.set(None);
            // SAFETY: Expand/scroll only the current owned tree's otherwise invisible target row.
            unsafe {
                SendMessageW(self.tree, TVM_ENSUREVISIBLE, None, Some(LPARAM(item.0)));
            }
        }
        Ok(())
    }
    fn set_file_scope(&self, all: bool) -> windows::core::Result<()> {
        if self.all_files.replace(all) == all {
            return self.publish_command_state();
        }
        self.source_selection.replace(None);
        self.source_drag.replace(None);
        self.viewport_anchor.replace(None);
        self.header_anchor.replace(None);
        self.layouts.replace(Rc::default());
        self.sections.borrow_mut().clear();
        self.scroll_y.set(0);
        self.begin_document()?;
        self.schedule_file_body()?;
        self.replace_presentation()
    }

    fn source_point(&self, display: usize, side: bool) -> windows::core::Result<SourcePoint> {
        let visible = self
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?;
        let body = visible
            .bodies
            .iter()
            .find(|body| body.side == side && display >= body.start && display <= body.end)
            .ok_or_else(unsupported)?;
        Ok(SourcePoint {
            identity: self.document_identity(body.file).ok_or_else(unavailable)?,
            offset: body.source_start + display - body.start,
        })
    }

    fn source_selection_bounds(
        &self,
        selection: &SourceSelection,
    ) -> Option<(usize, usize, usize, usize)> {
        let first = self.file_index(&selection.start.identity)?;
        let last = self.file_index(&selection.end.identity)?;
        if (first, selection.start.offset) <= (last, selection.end.offset) {
            Some((first, selection.start.offset, last, selection.end.offset))
        } else {
            Some((last, selection.end.offset, first, selection.start.offset))
        }
    }

    fn selected_run(&self, run: &LayoutRun, selection: &SourceSelection) -> Option<Selection> {
        let (first, start, last, end) = self.source_selection_bounds(selection)?;
        let source = if run.side == selection.side {
            run.source_start?
        } else {
            run.shared_source_start?
        };
        if !run.selectable || run.file < first || run.file > last {
            return None;
        }
        let length = run.text.text().len() - run.body;
        let start = if run.file == first {
            start.saturating_sub(source).min(length)
        } else {
            0
        };
        let end = if run.file == last {
            end.saturating_sub(source).min(length)
        } else {
            length
        };
        (start < end).then_some(Selection {
            start: run.start + run.body + start,
            end: run.start + run.body + end,
            side: selection.side,
            whole_source: false,
        })
    }

    fn project_source_selection(&self) -> Option<Selection> {
        let source = self.source_selection.borrow();
        let source = source.as_ref()?;
        let layouts = self.layouts.borrow();
        let mut parts = layouts
            .iter()
            .filter_map(|run| self.selected_run(run, source));
        let first = parts.next()?;
        Some(parts.fold(first, |range, next| Selection {
            start: range.start.min(next.start),
            end: range.end.max(next.end),
            ..range
        }))
    }

    fn copy_source_selection(&self, selection: &SourceSelection) -> Result<String, String> {
        let (first, start, last, end) = self
            .source_selection_bounds(selection)
            .ok_or_else(|| "The selected file identity is no longer in this source.".to_owned())?;
        let files = self.presentation_files();
        let mut text = String::new();
        for index in first..=last {
            let file = files
                .get(index)
                .ok_or_else(|| "A selected file body is unavailable.".to_owned())?;
            if let Some(notice) = &file.notice {
                return Err(format!("{}: {notice}", file.path));
            }
            let source = if selection.side {
                file.new.text()
            } else {
                file.old.text()
            };
            let from = if index == first { start } else { 0 };
            let to = if index == last { end } else { source.len() };
            let chunk = source.get(from..to).ok_or_else(|| {
                format!(
                    "{}: the selected source offsets are no longer valid.",
                    file.path
                )
            })?;
            text.push_str(chunk);
        }
        Ok(text)
    }

    fn visual_rows_for(&self, index: usize, file: &TextFile) -> Vec<VisualRow> {
        let mut folds = if self.all_files.get() {
            std::cell::RefMut::map(self.section_folds.borrow_mut(), |folds| {
                folds.resize_with(self.files.borrow().len(), FoldState::default);
                &mut folds[index]
            })
        } else {
            self.folds.borrow_mut()
        };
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
            let target = pending.row.or_else(|| {
                pending.line.and_then(|line| {
                    file.rows
                        .iter()
                        .position(|row| row.new.is_some_and(|span| span.number as u64 == line))
                })
            });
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
        if let Some((file, range)) = range {
            if self.all_files.get() {
                self.section_folds.borrow_mut()[file].expanded.push(range);
            } else {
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
                    self.merge_preview,
                    self.review.thread,
                    self.review.input,
                    self.review.text,
                ])
                .chain(self.review.buttons.iter().copied());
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
            let menu = GetMenu(self.frame);
            if !menu.is_invalid() {
                self.chrome.menu_surface(menu, palette.surface)?;
                DrawMenuBar(self.frame)?;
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
        // SAFETY: The advertised destination belongs to this owned source ComboBox on the publishing STA.
        unsafe {
            if SendMessageW(
                self.source_combo,
                CB_SETCURSEL,
                Some(WPARAM(destination)),
                None,
            )
            .0 < 0
            {
                return Err(invalid_text("native history source selection failed"));
            }
        }
        self.request_history_combo()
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
                self.merge_preview,
                self.review.input,
                self.review.text,
                self.review.thread,
                self.review.buttons[0],
                self.review.buttons[1],
                self.review.buttons[2],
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
            for (control, size, weight, face) in [
                (self.toolbar, 11, 400, None),
                (self.chrome.heading, 13, 600, None),
                (self.chrome.header, 12, 600, None),
                (self.chrome.count, 11, 400, Some("Consolas")),
                (self.chrome.columns, 11, 400, None),
                (self.action_label, 11, 400, None),
                (self.chrome.source_caption, 11, 400, None),
                (self.chrome.note, 11, 400, None),
            ] {
                if control.is_invalid() {
                    continue;
                }
                let mut description = metrics.lfMessageFont;
                description.lfHeight = -(((size * self.dpi_y.get() + 48) / 96) as i32);
                description.lfWeight = weight;
                if let Some(face) = face {
                    description.lfFaceName.fill(0);
                    for (to, from) in description.lfFaceName.iter_mut().zip(face.encode_utf16()) {
                        *to = from;
                    }
                }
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
            description.lfHeight = -(((10 * self.dpi_y.get() + 48) / 96) as i32);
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
                .metadata_font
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
                    &D2D1_RENDER_TARGET_PROPERTIES::default(),
                    &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                        hwnd: self.pane,
                        pixelSize: D2D_SIZE_U { width, height },
                        ..Default::default()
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
                    generation: self.measurement_generation(),
                    selected: (!self.all_files.get()).then(|| self.selected.get()),
                    split: self.split.get(),
                    all_files: self.all_files.get(),
                    all_lines: self.all_lines.get(),
                    width,
                    height,
                    dpi: (self.dpi_x.get(), self.dpi_y.get()),
                    theme: self.theme.get(),
                };
                if self.measured_paint.borrow().as_ref().is_some_and(|paint| {
                    paint.key == key && paint.rows.len() == self.layouts.borrow().len()
                }) {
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
                let projected = self.measurement_files(previous.as_deref());
                let files: Vec<&TextFile> =
                    projected.iter().map(|file| file.file.as_ref()).collect();
                let Some(file) = files.get(self.selected.get()) else {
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
                if let Some(notice) = file.notice.as_ref().filter(|_| !self.all_files.get()) {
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
                        self.set_scroll_preserving_owner(self.scroll_y.get())?;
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
                let mut fold_bounds = Vec::new();
                let mut sections = Vec::new();
                let mut changes = Vec::new();
                let mut measured_files = Vec::new();
                for (file_index, file) in files
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| self.all_files.get() || *index == self.selected.get())
                {
                    let expanded = self
                        .section_folds
                        .borrow()
                        .get(file_index)
                        .map_or_else(Vec::new, |folds| folds.expanded.clone());
                    let mut measured_file = MeasuredFile {
                        index: file_index,
                        projected: projected[file_index].clone(),
                        top: y,
                        bottom: y,
                        start: document.len() + usize::from(!document.is_empty()),
                        layouts: layouts.len()..layouts.len(),
                        paint: paint_rows.len()..paint_rows.len(),
                        rows: measured_rows.len()..measured_rows.len(),
                        folds: fold_bounds.len()..fold_bounds.len(),
                        changes: changes.len()..changes.len(),
                        expanded: expanded.clone(),
                        lines: None,
                    };
                    let reusable =
                        previous
                            .as_ref()
                            .filter(|old| self.all_files.get() && old.key.same_file_geometry(&key))
                            .and_then(|old| old.files.get(file_index).map(|file| (old, file)))
                            .filter(|(_, old)| {
                                Rc::ptr_eq(&old.projected.file, &projected[file_index].file)
                                    && old.expanded == expanded
                                    && self.pending_navigation.borrow().as_ref().is_none_or(
                                        |pending| {
                                            pending.file_identity.as_ref().is_some_and(|identity| {
                                                self.document_identity(file_index).as_ref()
                                                    != Some(identity)
                                            })
                                        },
                                    )
                            });
                    if let Some((old_paint, old)) = reusable {
                        measured_file.lines = old.lines.clone();
                        let shift = y - old.top;
                        let layout_base = layouts.len();
                        let fold_base = fold_bounds.len();
                        for run in &old_paint.layouts[old.layouts.clone()] {
                            let mut run = run.clone();
                            if !document.is_empty() {
                                document.push('\n');
                            }
                            let start = document.len();
                            for range in &mut run.changed_words {
                                range.start = start + (range.start - run.start);
                                range.end = start + (range.end - run.start);
                            }
                            run.start = start;
                            document.push_str(run.text.text());
                            run.y += shift;
                            run.file = file_index;
                            layouts.push(run);
                        }
                        for row in &old_paint.rows[old.paint.clone()] {
                            let mut row = row.clone();
                            row.run = layout_base + row.run - old.layouts.start;
                            row.top += shift;
                            row.bottom += shift;
                            if let RowPaintKind::Fold(index) = &mut row.kind {
                                *index = fold_base + *index - old.folds.start;
                            }
                            paint_rows.push(row);
                        }
                        {
                            let snapshot = self
                                .visible
                                .lock()
                                .map_err(|error| invalid_text(error.to_string()))?;
                            for row in &snapshot.rows[old.rows.clone()] {
                                measured_rows.push(RowBounds {
                                    file: file_index,
                                    start: measured_file.start + row.start - old.start,
                                    end: measured_file.start + row.end - old.start,
                                    top: row.top + shift,
                                    bottom: row.bottom + shift,
                                    ..*row
                                });
                            }
                        }
                        for fold in &self.fold_bounds.borrow()[old.folds.clone()] {
                            fold_bounds.push(FoldBounds {
                                file: file_index,
                                range: fold.range.clone(),
                                top: fold.top + shift,
                                bottom: fold.bottom + shift,
                            });
                        }
                        for band in &self.overview.borrow().bands[old.changes.clone()] {
                            changes.push(ChangeBand {
                                file: file_index,
                                row: band.row,
                                kind: band.kind,
                                top: band.top + shift,
                                bottom: band.bottom + shift,
                            });
                        }
                        let header_bottom = paint_rows[measured_file.paint.start].bottom;
                        sections.push(SectionBounds {
                            file: file_index,
                            owner: key.owner.clone(),
                            identity: self.document_identity(file_index).ok_or_else(unavailable)?,
                            top: if sections.is_empty() { 0.0 } else { y },
                            header_bottom,
                            start: measured_file.start,
                        });
                        y += old.bottom - old.top;
                        measured_file.expanded = self
                            .section_folds
                            .borrow()
                            .get(file_index)
                            .map_or_else(Vec::new, |folds| folds.expanded.clone());
                        measured_file.finish(
                            y,
                            [
                                layouts.len(),
                                paint_rows.len(),
                                measured_rows.len(),
                                fold_bounds.len(),
                                changes.len(),
                            ],
                        );
                        measured_files.push(measured_file);
                        continue;
                    }
                    if self.all_files.get() {
                        let label = self.section_label(file_index, file);
                        let layout = self.create_text_layout(
                            &label.encode_utf16().collect::<Vec<_>>(),
                            &self.format,
                            (content_width - diff_layout::TEXT_PADDING * 2.0).max(1.0),
                            f32::MAX,
                        )?;
                        let mut metrics = DWRITE_TEXT_METRICS::default();
                        layout.GetMetrics(&mut metrics)?;
                        let header_height = metrics.height + diff_layout::TEXT_PADDING * 2.0;
                        if !document.is_empty() {
                            document.push('\n');
                        }
                        let start = document.len();
                        document.push_str(&label);
                        if y < offset + height_dip && y + header_height > offset {
                            visible_range =
                                Some((visible_range.map_or(start, |r| r.0), document.len()));
                        }
                        sections.push(SectionBounds {
                            file: file_index,
                            owner: self.document_owner(),
                            identity: self.document_identity(file_index).ok_or_else(|| {
                                invalid_text("native measured file has no source identity")
                            })?,
                            top: if sections.is_empty() { 0.0 } else { y },
                            header_bottom: y + header_height,
                            start,
                        });
                        paint_rows.push(RowPaint {
                            run: layouts.len(),
                            top: y,
                            bottom: y + header_height,
                            kind: RowPaintKind::Header,
                        });
                        layouts.push(LayoutRun {
                            file: file_index,
                            source_start: None,
                            shared_source_start: None,
                            changed_words: Vec::new(),
                            layout,
                            text: Rc::new(TextSnapshot::new(label)),
                            start,
                            body: 0,
                            side: true,
                            x: diff_layout::OVERVIEW_GUTTER + diff_layout::TEXT_PADDING,
                            y: y + diff_layout::TEXT_PADDING,
                            width: content_width,
                            height: metrics.height,
                            terminator: String::new(),
                            selectable: false,
                        });
                        y += header_height;
                        if let Some(notice) = &file.notice {
                            let layout = self.create_text_layout(
                                &notice.encode_utf16().collect::<Vec<_>>(),
                                &self.format,
                                (content_width - diff_layout::TEXT_PADDING * 2.0).max(1.0),
                                f32::MAX,
                            )?;
                            layout.GetMetrics(&mut metrics)?;
                            document.push('\n');
                            let start = document.len();
                            document.push_str(notice);
                            if y < offset + height_dip && y + metrics.height > offset {
                                visible_range =
                                    Some((visible_range.map_or(start, |r| r.0), document.len()));
                            }
                            paint_rows.push(RowPaint {
                                run: layouts.len(),
                                top: y,
                                bottom: y + metrics.height,
                                kind: RowPaintKind::Notice,
                            });
                            layouts.push(LayoutRun {
                                file: file_index,
                                source_start: None,
                                shared_source_start: None,
                                changed_words: Vec::new(),
                                layout,
                                text: Rc::new(TextSnapshot::new(notice.clone())),
                                start,
                                body: 0,
                                side: true,
                                x: diff_layout::OVERVIEW_GUTTER + diff_layout::TEXT_PADDING,
                                y,
                                width: content_width,
                                height: metrics.height,
                                terminator: String::new(),
                                selectable: false,
                            });
                            y += metrics.height;
                            measured_file.finish(
                                y,
                                [
                                    layouts.len(),
                                    paint_rows.len(),
                                    measured_rows.len(),
                                    fold_bounds.len(),
                                    changes.len(),
                                ],
                            );
                            measured_files.push(measured_file);
                            continue;
                        }
                    }
                    self.record_render_work(|work| {
                        work.tokenizations += 2;
                        work.token_bytes += file.old.text().len() + file.new.text().len();
                    });
                    let word_highlights = diff_layout::word_highlights(file);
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
                    let gutter_width = number_metrics.widthIncludingTrailingWhitespace
                        + diff_layout::TEXT_PADDING * 2.0;
                    let gutter_width = gutter_width.max(if split {
                        diff_layout::SPLIT_GUTTER_WIDTH
                    } else {
                        diff_layout::GUTTER_WIDTH
                    });
                    let space_layout =
                        self.create_text_layout(&[b' ' as u16], &self.format, f32::MAX, f32::MAX)?;
                    let mut space_metrics = DWRITE_TEXT_METRICS::default();
                    space_layout.GetMetrics(&mut space_metrics)?;
                    for row in self.visual_rows_for(file_index, file) {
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
                                file: file_index,
                                source_start: None,
                                shared_source_start: None,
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
                                let label = drawn_label(
                                    kind,
                                    span.number,
                                    &source.text()[span.start.0..span.end.0],
                                );
                                if !document.is_empty() {
                                    document.push('\n');
                                }
                                let start = document.len();
                                document.push_str(&label);
                                let raw = &source.text()[span.start.0..span.end.0];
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
                                    file: file_index,
                                    source_start: Some(span.start.0),
                                    changed_words: word_highlights[row_index]
                                        .iter()
                                        .map(|range| {
                                            let base = start + label.len() - body_text.len();
                                            base + range.start - span.start.0
                                                ..base + range.end - span.start.0
                                        })
                                        .collect(),
                                    shared_source_start: if !split && kind == RowKind::Context {
                                        let row = &file.rows[row_index];
                                        let (other, other_source) = if side {
                                            (row.old, &file.old)
                                        } else {
                                            (row.new, &file.new)
                                        };
                                        other
                                            .filter(|other| {
                                                other_source
                                                    .text()
                                                    .get(other.start.0..other.end.0)
                                                    .is_some_and(|text| {
                                                        text.trim_end_matches(['\r', '\n'])
                                                            == body_text
                                                    })
                                            })
                                            .map(|other| other.start.0)
                                    } else {
                                        None
                                    },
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
                                prepared.push((run, row_index, kind, column_x));
                            }
                        }
                        for (run, row_index, kind, column_x) in prepared {
                            if kind != RowKind::Context {
                                changes.push(ChangeBand {
                                    file: file_index,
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
                                },
                            });
                            measured_rows.push(RowBounds {
                                file: file_index,
                                side: run.side,
                                row_index,
                                start: run.start,
                                end: run.start + run.text.text().len(),
                                top: y,
                                bottom: y + row_height,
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
                    }
                    measured_file.expanded = self
                        .section_folds
                        .borrow()
                        .get(file_index)
                        .map_or_else(Vec::new, |folds| folds.expanded.clone());
                    measured_file.finish(
                        y,
                        [
                            layouts.len(),
                            paint_rows.len(),
                            measured_rows.len(),
                            fold_bounds.len(),
                            changes.len(),
                        ],
                    );
                    measured_files.push(measured_file);
                }
                if self.all_files.get() {
                    if let Some(last) = sections.last() {
                        // The measured viewport tail lets even the last header stay pinned
                        // while preceding loading sections acquire their real height.
                        y = y.max(last.top + height_dip);
                    }
                }
                let overview = Overview {
                    left: diff_layout::OVERVIEW_LEFT,
                    top: diff_layout::OVERVIEW_TOP,
                    bottom: (height_dip - diff_layout::OVERVIEW_BOTTOM)
                        .max(diff_layout::OVERVIEW_TOP),
                    document_height: y,
                    bands: changes,
                };
                let overview_target = target.CreateCompatibleRenderTarget(
                    Some(&windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                        width: diff_layout::OVERVIEW_WIDTH,
                        height: height_dip,
                    }),
                    None,
                    None,
                    windows::Win32::Graphics::Direct2D::D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
                )?;
                let overview_brush =
                    overview_target.CreateSolidColorBrush(&native_color(palette.border), None)?;
                overview_target.BeginDraw();
                overview_target.Clear(Some(&native_color(palette.background)));
                overview_target.FillRectangle(
                    &D2D_RECT_F {
                        left: 0.0,
                        right: 1.0,
                        top: overview.top,
                        bottom: overview.bottom,
                    },
                    &overview_brush,
                );
                for band in &overview.bands {
                    let marker = overview.marker(band);
                    overview_brush
                        .SetColor(&native_color(change_color(self.theme.get(), band.kind)));
                    let (left, right) = if split && band.kind == RowKind::Delete {
                        (2.0, 4.0)
                    } else if split {
                        (4.0, 7.0)
                    } else {
                        (2.0, 7.0)
                    };
                    overview_target.FillRectangle(
                        &D2D_RECT_F {
                            left,
                            right,
                            top: marker.start,
                            bottom: marker.end,
                        },
                        &overview_brush,
                    );
                }
                overview_target.EndDraw(None, None)?;
                let overview_bitmap = overview_target.GetBitmap()?;
                self.overview.replace(overview);
                self.fold_bounds.replace(fold_bounds);
                self.sections.replace(sections);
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
                let mut lines = vec![0];
                for index in 0..measured_files.len() {
                    let end = measured_files
                        .get(index + 1)
                        .map_or(document.len(), |file| file.start - 1);
                    let file = &mut measured_files[index];
                    if file.lines.is_none() {
                        let layouts = self.layouts.borrow().clone();
                        let layouts = &layouts[file.layouts.clone()];
                        let bodies: Vec<_> = layouts
                            .iter()
                            .map(|run| TextSnapshot::new(run.text.text()[run.body..].to_owned()))
                            .collect();
                        let runs: Vec<_> = layouts
                            .iter()
                            .zip(&bodies)
                            .map(|(run, body)| {
                                (run.start + run.body - file.start, &run.layout, body)
                            })
                            .collect();
                        self.record_render_work(|work| work.line_queries += runs.len());
                        file.lines = Some(Rc::new(native_line_boundaries(
                            &document[file.start..end],
                            &runs,
                        )?));
                    }
                    for offset in file.lines.as_ref().ok_or_else(unavailable)?.iter() {
                        let mut position = file.start + offset;
                        if position == end && document.as_bytes().get(end) == Some(&b'\n') {
                            position += 1;
                        }
                        if lines.last() != Some(&position) {
                            lines.push(position);
                        }
                    }
                }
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
                    files
                        .iter()
                        .enumerate()
                        .map(|(index, file)| {
                            let mut navigation = ChangeNavigation::default();
                            for row in file.change_rows() {
                                navigation.rows.push(row);
                                if let Some(top) = positions.get(&(index, row)) {
                                    navigation.positions.push((row, *top));
                                } else if navigation.first_missing.is_none() {
                                    navigation.first_missing = Some(row);
                                }
                            }
                            navigation
                        })
                        .collect()
                };
                let source_bytes: usize = files
                    .iter()
                    .map(|file| file.old.text().len() + file.new.text().len())
                    .sum();
                let document_bytes = self
                    .visible
                    .lock()
                    .map_err(|error| invalid_text(error.to_string()))?
                    .text
                    .len();
                measurement = Some(format!(
                    "native measured presentation: presentation={} files={} runs={} document_bytes={} source_bytes={} elapsed_us={} work={:?}",
                    key.presentation, files.len(), paint_rows.len(),
                    document_bytes,
                    source_bytes, measured_at.elapsed().as_micros(), self.render_work.get(),
                ));
                self.measured_paint.replace(Some(Rc::new(MeasuredPaint {
                    key,
                    rows: paint_rows,
                    overview: overview_bitmap,
                    navigation,
                    layouts: self.layouts.borrow().clone(),
                    files: measured_files,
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
            if self.restore_viewport_anchor()? {
                return self.draw_rows();
            }
            if self.live.is_none() {
                self.follow_visible_file(false)?;
            }
            Ok(false)
        }
    }

    fn max_scroll(&self) -> i32 {
        (self.content_height.get() - self.page_height.get()).max(0)
    }

    fn set_scroll(&self, position: i32) -> windows::core::Result<()> {
        self.set_scroll_inner(position, true)
    }

    fn set_scroll_preserving_owner(&self, position: i32) -> windows::core::Result<()> {
        self.set_scroll_inner(position, false)
    }

    fn set_scroll_inner(&self, position: i32, follow_visible: bool) -> windows::core::Result<()> {
        let position = position.clamp(0, self.max_scroll());
        let changed = self.scroll_y.replace(position) != position;
        if changed {
            self.selected_change.set(None);
            // SAFETY: This pane belongs to State and this helper runs only on its UI thread.
            unsafe {
                InvalidateRect(Some(self.pane), None, false).ok()?;
            }
        }
        self.update_scrollbar()?;
        if changed && follow_visible && self.all_files.get() {
            self.follow_visible_file(true)?;
        }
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
        if self.all_files.get() {
            self.sync_file_header()?;
        }
        Ok(())
    }

    fn scroll_command(&self, command: u16) -> windows::core::Result<()> {
        self.header_anchor.replace(None);
        self.viewport_anchor.replace(None);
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
        self.header_anchor.replace(None);
        self.viewport_anchor.replace(None);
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
            // Initial chrome proportions are the independently measured 96-DPI reference.
            let scale = self.dpi_x.get() as f32 / 96.0;
            let toolbar_height = (38.0 * self.dpi_y.get() as f32 / 96.0)
                .round()
                .min(rect.bottom as f32) as i32;
            let header_height = (37.0 * scale).round() as i32;
            let columns_height = (28.0 * scale).round() as i32;
            let separator = (shell::SPLITTER_WIDTH * scale).round() as i32;
            let mut tree_width = self
                .sidebar_dips
                .get()
                .map_or(
                    (rect.right as f32 * 0.24).max(260.0 * scale).round() as i32,
                    |width| (width * scale).round() as i32,
                )
                .clamp(0, (rect.right - separator).max(0));
            let has_sources =
                !self.source_combo.is_invalid() && self.source_bindings.borrow().len() > 1;
            MoveWindow(
                self.toolbar,
                tree_width + separator,
                header_height,
                (rect.right - tree_width - separator).max(0),
                toolbar_height,
                true,
            )?;
            let minimum_toolbar_width =
                shell::layout_toolbar(self.toolbar, &self.change_position(), toolbar_height)?;
            if rect.right - tree_width - separator < minimum_toolbar_width {
                // Reserve the measured primary controls and overflow before the sidebar.
                // Retain the requested DIPs so a wider frame restores the user's width.
                tree_width = (rect.right - separator - minimum_toolbar_width).max(0);
                MoveWindow(
                    self.toolbar,
                    tree_width + separator,
                    header_height,
                    (rect.right - tree_width - separator).max(0),
                    toolbar_height,
                    true,
                )?;
                shell::layout_toolbar(self.toolbar, &self.change_position(), toolbar_height)?;
            }
            let status_inset = (10.0 * scale).round() as i32;
            let status_margin =
                windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CYEDGE, self.dpi_y.get());
            let status_text_height = self.status_height((rect.right - status_inset * 2).max(1))?;
            let status_height = (status_text_height + status_margin * 2).max(
                if self.action_draft.borrow().is_none() {
                    (25.0 * scale).round() as i32
                } else {
                    0
                },
            );
            let action_height = {
                let _ = ShowWindow(self.action_label, SW_SHOW);
                MoveWindow(
                    self.action_label,
                    status_inset,
                    if self.action_draft.borrow().is_some() {
                        header_height + toolbar_height + status_margin
                    } else {
                        (rect.bottom - status_height).max(toolbar_height)
                    },
                    (rect.right - status_inset * 2).max(0),
                    if self.action_draft.borrow().is_none() {
                        status_height
                    } else {
                        status_text_height
                    },
                    true,
                )?;
                if self.action_draft.borrow().is_some() {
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
                    let top = header_height + toolbar_height + status_height;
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
                        MoveWindow(
                            self.merge_preview,
                            0,
                            top + height,
                            rect.right,
                            preview_height,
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
            if self.action_draft.borrow().is_none() {
                rect.bottom = (rect.bottom - status_height).max(0);
            }
            let content_top = header_height + toolbar_height + action_height;
            let heading_height = header_height;
            let sidebar_top = if action_height > 0 { content_top } else { 0 };
            let source_height = (if has_sources { 36.0 } else { 26.0 } * scale).round() as i32;
            let inset = (10.0 * scale).round() as i32;
            let gap = (8.0 * scale).round() as i32;
            let _ = ShowWindow(
                self.chrome.source_caption,
                if has_sources { SW_SHOW } else { SW_HIDE },
            );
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
                sidebar_top + heading_height + gap,
                caption_width,
                source_height - gap,
                true,
            )?;
            let picker_inset = inset + if has_sources { caption_width + gap } else { 0 };
            if !self.source_combo.is_invalid() {
                let _ = ShowWindow(
                    self.source_combo,
                    if has_sources { SW_SHOW } else { SW_HIDE },
                );
                MoveWindow(
                    self.source_combo,
                    picker_inset,
                    sidebar_top + heading_height + gap,
                    (tree_width - picker_inset - inset).max(0),
                    (rect.bottom - heading_height).max(toolbar_height),
                    true,
                )?;
            }
            let _ = ShowWindow(
                self.chrome.source,
                if has_sources { SW_HIDE } else { SW_SHOW },
            );
            MoveWindow(
                self.chrome.source,
                inset,
                sidebar_top + heading_height + gap,
                (tree_width - inset * 2).max(0),
                source_height - gap,
                true,
            )?;
            self.layout_sidebar_heading(tree_width, sidebar_top, heading_height)?;
            MoveWindow(
                self.chrome.search,
                inset + (30.0 * scale).round() as i32,
                sidebar_top + heading_height + source_height + gap + scale.round() as i32,
                (tree_width - inset * 2 - (37.0 * scale).round() as i32).max(0),
                (26.0 * scale).round() as i32,
                true,
            )?;
            MoveWindow(
                self.chrome.header,
                tree_width + separator,
                0,
                (rect.right - tree_width - separator).max(0),
                header_height,
                true,
            )?;
            let tree_top = sidebar_top + heading_height + source_height + toolbar_height + gap;
            let pane_top = content_top + columns_height;
            MoveWindow(
                self.chrome.columns,
                tree_width + separator,
                content_top,
                (rect.right - tree_width - separator).max(0),
                columns_height,
                true,
            )?;
            let review_height = if self.review.open.get() {
                (rect.bottom - content_top).max(0) / 2
            } else {
                0
            };
            if self.review.open.get() {
                let top = rect.bottom - review_height;
                let mut button_left = rect.right;
                for button in self.review.buttons.iter().rev() {
                    let mut size = windows::Win32::Foundation::SIZE::default();
                    if SendMessageW(
                        *button,
                        windows::Win32::UI::Controls::BCM_GETIDEALSIZE,
                        None,
                        Some(LPARAM(
                            (&mut size as *mut windows::Win32::Foundation::SIZE) as isize,
                        )),
                    )
                    .0 == 0
                    {
                        return Err(invalid_text("native review button measurement failed"));
                    }
                    button_left = (button_left - size.cx).max(0);
                    MoveWindow(*button, button_left, top, size.cx, toolbar_height, true)?;
                }
                MoveWindow(self.review.thread, 0, top, button_left, review_height, true)?;
                MoveWindow(
                    self.review.input,
                    0,
                    top + toolbar_height,
                    rect.right,
                    toolbar_height,
                    true,
                )?;
                MoveWindow(
                    self.review.text,
                    0,
                    top + toolbar_height * 2,
                    rect.right,
                    (review_height - toolbar_height * 2).max(0),
                    true,
                )?;
            }
            // Reference tree-note is 11px/1.4 plus 8px vertical padding and a 1px border.
            let note_height = ((11.0 * 1.4 + 8.0 * 2.0 + 1.0) * scale).ceil() as i32;
            let note_top = (rect.bottom - review_height - note_height).max(tree_top);
            MoveWindow(
                self.chrome.note,
                0,
                note_top,
                tree_width,
                (rect.bottom - review_height - note_top).max(0),
                true,
            )?;
            MoveWindow(
                self.tree,
                0,
                tree_top,
                tree_width,
                (note_top - tree_top).max(0),
                true,
            )?;
            MoveWindow(
                self.pane,
                tree_width + separator,
                pane_top,
                (rect.right - tree_width - separator).max(0),
                (rect.bottom - pane_top - review_height).max(0),
                true,
            )?;
            let _ = InvalidateRect(Some(self.pane), None, false);
            Ok(())
        }
    }

    fn measurement_generation(&self) -> u64 {
        if self.all_files.get() && matches!(self.live, Some(LiveBridge::Sources(_))) {
            return self
                .document
                .borrow()
                .epoch
                .unwrap_or(self.live_generation.get());
        }
        self.live_generation.get()
    }

    fn measurement_files(&self, previous: Option<&MeasuredPaint>) -> Vec<ProjectedFile> {
        self.record_render_work(|work| work.source_projections += 1);
        let previous =
            previous.filter(|paint| paint.key.owner.same_binding(&self.document_owner()));
        if self.all_files.get() && matches!(self.live, Some(LiveBridge::Sources(_))) {
            let document = self.document.borrow();
            return document
                .slots
                .iter()
                .enumerate()
                .map(|(index, slot)| {
                    let stamp = FileMeasureStamp {
                        request: document.request,
                        epoch: document.epoch,
                        version: document.versions.get(index).copied().unwrap_or_default(),
                        confirmed: slot.confirmed,
                        error: slot.error.clone(),
                        source_error: self.live_source_error.borrow().clone(),
                    };
                    // Keep cached geometry while current-source authority is revalidated.
                    // Copy and navigation still require the confirmed presentation_files.
                    let file = if slot.error.is_none() && self.live_source_error.borrow().is_none()
                    {
                        slot.body.as_ref()
                    } else {
                        None
                    };
                    if let Some(old) =
                        previous
                            .and_then(|paint| paint.files.get(index))
                            .filter(|old| {
                                old.projected.stamp.as_ref() == Some(&stamp)
                                    || file == Some(old.projected.file.as_ref())
                            })
                    {
                        return ProjectedFile {
                            file: old.projected.file.clone(),
                            stamp: Some(stamp),
                        };
                    }
                    let file = file.cloned().unwrap_or_else(|| TextFile {
                        path: slot.identity.0.clone(),
                        notice: Some(match (&*self.live_source_error.borrow(), &slot.error) {
                            (Some(error), _) => {
                                format!("Source error: {error}. File body is not current.")
                            }
                            (_, Some(error)) if slot.confirmed => format!("Source error: {error}"),
                            _ => format!(
                                "Loading file body: {} [{}]",
                                slot.identity.0, slot.identity.1
                            ),
                        }),
                        old: TextSnapshot::new(String::new()),
                        new: TextSnapshot::new(String::new()),
                        rows: Vec::new(),
                    });
                    ProjectedFile {
                        file: Rc::new(file),
                        stamp: Some(stamp),
                    }
                })
                .collect();
        }
        if matches!(self.live, Some(LiveBridge::Legacy(_))) && self.all_files.get() {
            return self
                .presentation_files()
                .into_iter()
                .map(|file| ProjectedFile {
                    file: Rc::new(file),
                    stamp: None,
                })
                .collect();
        }
        self.files
            .borrow()
            .iter()
            .enumerate()
            .map(|(index, file)| {
                if let Some(old) = previous
                    .and_then(|paint| paint.files.get(index))
                    .filter(|old| old.projected.file.as_ref() == file)
                {
                    return old.projected.clone();
                }
                ProjectedFile {
                    file: Rc::new(file.clone()),
                    stamp: None,
                }
            })
            .collect()
    }

    fn presentation_files(&self) -> Vec<TextFile> {
        self.record_render_work(|work| work.source_projections += 1);
        if self.all_files.get() && matches!(self.live, Some(LiveBridge::Sources(_))) {
            let document = self.document.borrow();
            return document
                .slots
                .iter()
                .map(|slot| {
                    if slot.confirmed {
                        if let Some(file) = slot.body.as_ref().filter(|_| slot.error.is_none()) {
                            return file.clone();
                        }
                    }
                    TextFile {
                        path: slot.identity.0.clone(),
                        notice: Some(match (&*self.live_source_error.borrow(), &slot.error) {
                            (Some(error), _) => {
                                format!("Source error: {error}. File body is not current.")
                            }
                            (_, Some(error)) if slot.confirmed => format!("Source error: {error}"),
                            _ => format!(
                                "Loading file body: {} [{}]",
                                slot.identity.0, slot.identity.1
                            ),
                        }),
                        old: TextSnapshot::new(String::new()),
                        new: TextSnapshot::new(String::new()),
                        rows: Vec::new(),
                    }
                })
                .collect();
        }
        if self.all_files.get() && matches!(self.live, Some(LiveBridge::Legacy(_))) {
            return self.files.borrow().iter().enumerate().map(|(index, file)| {
                if index == self.selected.get() {
                    return file.clone();
                }
                TextFile {
                    path: file.path.clone(),
                    notice: Some("Source body unavailable: this source does not support exact-identity background loading.".into()),
                    old: TextSnapshot::new(String::new()),
                    new: TextSnapshot::new(String::new()),
                    rows: Vec::new(),
                }
            }).collect();
        }
        self.files.borrow().clone()
    }

    fn section_label(&self, index: usize, file: &TextFile) -> String {
        match self.live_identities.borrow().get(index) {
            Some((_, cl)) if !cl.is_empty() => format!("File: {} [{cl}]", file.path),
            _ => format!("File: {}", file.path),
        }
    }

    fn visible_text(&self) -> String {
        let files = self.presentation_files();
        let Some(file) = files.get(self.selected.get()) else {
            return "No changed files".to_owned();
        };
        if let Some(notice) = file.notice.as_ref().filter(|_| {
            !self.all_files.get() && !(self.live_loading.get() && self.live_confirmed_source_body())
        }) {
            return notice.clone();
        }
        let mut labels = Vec::new();
        for (index, file) in files
            .iter()
            .enumerate()
            .filter(|(index, _)| self.all_files.get() || *index == self.selected.get())
        {
            if self.all_files.get() {
                labels.push(self.section_label(index, file));
                if let Some(notice) = &file.notice {
                    labels.push(notice.clone());
                    continue;
                }
            }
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
                            &source.text()[span.start.0..span.end.0],
                        ));
                    }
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
        if self.pending_navigation.borrow().is_some() || self.header_anchor.borrow().is_some() {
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
        let files = self.presentation_files();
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
        self.viewport_anchor.replace(None);
        self.header_anchor.replace(None);
        let previous = self.scroll_y.get();
        self.set_scroll_preserving_owner(position)?;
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
                && paint
                    .files
                    .iter()
                    .find(|file| file.index == self.selected.get())
                    .is_some_and(|file| file.projected.file.notice.is_none())
        }) {
            let file_index = if self.all_files.get() {
                let offset = self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
                paint
                    .files
                    .iter()
                    .find(|file| file.top <= offset && offset < file.bottom)
                    .or_else(|| paint.files.first())
                    .map(|file| file.index)
            } else {
                Some(self.selected.get())
            };
            if let Some(file_index) = file_index {
                if let Some(navigation) = paint.navigation.get(file_index) {
                    let selected_change = if file_index == self.selected.get() {
                        self.selected_change
                            .get()
                            .filter(|_| file_index == self.selected.get())
                    } else {
                        None
                    };
                    return Ok(navigation.destinations(selected_change, self.scroll_y.get()));
                }
            }
        }
        if self.all_files.get() {
            return Ok((None, None));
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
        self.header_anchor.replace(None);
        self.viewport_anchor.replace(None);
        // Resolve wrapped row geometry from this presentation, never from line
        // counts or a second source/hunk inventory.
        // SAFETY: This STA owns the pane. No Rust borrow spans paint dispatch.
        unsafe {
            UpdateWindow(self.pane).ok()?;
        }
        let (previous, next) = self.change_targets()?;
        if let Some((file, index)) = if forward { next } else { previous } {
            if file != self.selected.get() {
                self.pending_change_edge.replace(Some(PendingChangeEdge {
                    owner: self.document_owner(),
                    identity: self.document_identity(file).ok_or_else(unavailable)?,
                    forward,
                }));
                self.pending_first_change.set(true);
                self.focus_file(file, false)?;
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
            || (self.all_files.get()
                && self.measured_paint.borrow().as_ref().is_none_or(|paint| {
                    paint.key.presentation != self.presentation.get()
                        || paint
                            .files
                            .iter()
                            .find(|file| file.index == selected)
                            .is_none_or(|file| file.projected.file.notice.is_some())
                }))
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
            AppendMenuW(
                menu,
                MF_STRING,
                SOURCE_DETAILS_COMMAND,
                w!("Source details"),
            )
            .map_err(|e| context_error("append Source details", e))?;
            let (x, y) = if position.0 == -1 {
                let mut rect = RECT::default();
                GetWindowRect(self.pane, &mut rect)
                    .map_err(|e| context_error("pane rectangle", e))?;
                (rect.left, rect.top)
            } else {
                (
                    position.0 as u16 as i16 as i32,
                    (position.0 >> 16) as u16 as i16 as i32,
                )
            };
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
            COPY_COMMAND => self.copy_selection(),
            SELECT_ALL_COMMAND => self.select_all(),
            SOURCE_DETAILS_COMMAND => self.source_details(),
            _ => Ok(()), // Native cancellation is not an action failure.
        }
    }

    fn source_details(&self) -> windows::core::Result<()> {
        let files = self.files.borrow();
        let Some(file) = files.get(self.selected.get()) else {
            return Ok(());
        };
        let details = if let Some(notice) = &file.notice {
            format!(
                "{}\n\nRead-only captured input\n{}",
                file.path,
                shell_status_message(notice)
            )
        } else {
            format!(
                "{}\n\nRead-only captured input\nOld source: {} UTF-8 bytes\nNew source: {} UTF-8 bytes",
                file.path,
                file.old.text().len(),
                file.new.text().len()
            )
        };
        drop(files);
        let details: Vec<u16> = details.encode_utf16().chain([0]).collect();
        // No RefCell borrow or snapshot lock spans native dialog dispatch.
        // SAFETY: Owned zero-terminated text and frame remain live through the modal loop.
        signal_owned_modal_entered();
        if worker_has_exited() {
            return Ok(());
        }
        let result = unsafe {
            MessageBoxW(
                Some(self.frame),
                PCWSTR(details.as_ptr()),
                w!("Captured source"),
                MB_OK | MB_ICONINFORMATION,
            )
        };
        if result.0 == 0 {
            if worker_has_exited() {
                return Ok(());
            }
            return Err(windows::core::Error::from_thread());
        }
        Ok(())
    }

    fn status_details(&self) -> windows::core::Result<()> {
        let text = self.action_edit_text(self.action_label)?;
        let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
        // No State borrow spans the native modal loop.
        signal_owned_modal_entered();
        if worker_has_exited() {
            return Ok(());
        }
        let result = unsafe {
            MessageBoxW(
                Some(self.frame),
                PCWSTR(wide.as_ptr()),
                w!("Status details"),
                MB_OK | MB_ICONINFORMATION,
            )
        };
        if result.0 == 0 && !worker_has_exited() {
            return Err(windows::core::Error::from_thread());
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
        let source_selection = if self.all_files.get() {
            self.project_source_selection()
        } else {
            None
        };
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
            selection: if self.all_files.get() {
                source_selection
            } else if snapshot.presentation == self.presentation.get() {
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

    fn replace_presentation(&self) -> windows::core::Result<()> {
        self.capture_viewport_anchor();
        self.sync_file_header()?;
        let generation = self
            .presentation
            .get()
            .checked_add(1)
            .ok_or_else(|| invalid_text("native presentation identity exhausted"))?;
        self.presentation.set(generation);
        if !self.all_files.get() {
            self.measured_paint.replace(None);
        }
        self.selected_change.set(None);
        if !self.all_files.get() || self.source_drag.borrow().is_none() {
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
        if !self.all_files.get() {
            self.pending_first_change.set(true);
        }
        self.action_status_message.replace(None);
        let Some(live) = self.live.as_ref() else {
            if self.all_files.get() {
                self.pending_focus.replace(None);
                self.live_active.replace(self.document_identity(index));
                return self.publish_command_state();
            }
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
        if !self.all_files.get() {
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
        if self.all_files.get() {
            self.sync_file_header()?;
            return self.publish_command_state();
        } else {
            self.replace_presentation()?;
        }
        self.resize(self.frame)
    }

    fn sync_frame_caption(&self) -> windows::core::Result<()> {
        self.sync_file_header()?;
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
        let mut rows =
            shell::tree_rows(&self.files.borrow(), &self.live_identities.borrow(), &query);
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
        let result = (|| {
            if *self.tree_rows.borrow() == rows {
                self.tree_items
                    .borrow_mut()
                    .resize(self.files.borrow().len(), HTREEITEM::default());
                self.sync_file_count()?;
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
                return self.sync_file_header();
            }
            // SAFETY: This STA owns the tree. TVI_ROOT requests deletion without borrowing an item pointer.
            unsafe {
                SendMessageW(self.tree, TVM_DELETEITEM, None, Some(LPARAM(TVI_ROOT.0)));
            }
            let mut items = vec![HTREEITEM::default(); self.files.borrow().len()];
            let mut handles = Vec::new();
            for row in &rows {
                let mut text: Vec<u16> = row.label.encode_utf16().chain([0]).collect();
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
            self.sync_file_count()?;
            self.sync_file_header()
        })();
        self.applying_adopt.set(was_applying);
        result
    }

    fn sync_file_count(&self) -> windows::core::Result<()> {
        let label = {
            let items = self.tree_items.borrow();
            let count = items.iter().filter(|item| item.0 != 0).count();
            if count == items.len() {
                format!("{count} file{}", if count == 1 { "" } else { "s" })
            } else {
                format!("{count} / {} files", items.len())
            }
        };
        let label: Vec<u16> = label.encode_utf16().chain([0]).collect();
        // SAFETY: The owned count STATIC copies this live NUL-terminated label synchronously.
        unsafe {
            SetWindowTextW(self.chrome.count, PCWSTR(label.as_ptr()))?;
            let mut tree = RECT::default();
            let mut heading = RECT::default();
            GetWindowRect(self.tree, &mut tree)?;
            GetWindowRect(self.chrome.heading, &mut heading)?;
            let mut origin = windows::Win32::Foundation::POINT {
                x: heading.left,
                y: heading.top,
            };
            windows::Win32::Graphics::Gdi::ScreenToClient(self.frame, &mut origin).ok()?;
            if heading.bottom > heading.top {
                self.layout_sidebar_heading(
                    tree.right - tree.left,
                    origin.y,
                    heading.bottom - heading.top,
                )?;
            }
            Ok(())
        }
    }

    fn layout_sidebar_heading(
        &self,
        width: i32,
        top: i32,
        height: i32,
    ) -> windows::core::Result<()> {
        use windows::Win32::Graphics::Gdi::*;
        let text: Vec<_> = self
            .action_edit_text(self.chrome.count)?
            .encode_utf16()
            .collect();
        // SAFETY: This STA owns the controls and restores their DC before releasing it.
        unsafe {
            let dc = GetDC(Some(self.chrome.count));
            if dc.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            let font = HFONT(SendMessageW(self.chrome.count, WM_GETFONT, None, None).0 as *mut _);
            let previous = SelectObject(dc, font.into());
            let mut size = windows::Win32::Foundation::SIZE::default();
            let measured = GetTextExtentPoint32W(dc, &text, &mut size).ok();
            SelectObject(dc, previous);
            ReleaseDC(Some(self.chrome.count), dc);
            measured?;
            let inset = ((24 * self.dpi_x.get() + 48) / 96) as i32;
            let count_width = (size.cx + inset).min(width).max(0);
            MoveWindow(
                self.chrome.heading,
                0,
                top,
                (width - count_width).max(0),
                height,
                true,
            )?;
            MoveWindow(
                self.chrome.count,
                (width - count_width).max(0),
                top,
                count_width,
                height,
                true,
            )
        }
    }

    fn file_header<R>(&self, present: impl FnOnce(&FileHeaderPresentation<'_>) -> R) -> R {
        let identities = self.live_identities.borrow();
        let sections = self.sections.borrow();
        let current = self.document_owner();
        // Metadata can advance before repaint. Name the still-published display,
        // without giving its sections the new source authority.
        let owner = sections
            .first()
            .filter(|section| {
                section.owner != current
                    && section.owner.same_binding(&current)
                    && sections
                        .iter()
                        .map(|section| &section.identity)
                        .eq(identities.iter())
            })
            .map_or(&current, |section| &section.owner);
        present(&FileHeaderPresentation {
            files: &self.files.borrow(),
            identities: &identities,
            selected: &self.selected,
            all_files: self.all_files.get(),
            sections: &sections,
            owner,
            top: self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32,
        })
    }

    fn painted_file_title(&self) -> String {
        self.file_header(|header| header.title())
    }

    fn sync_file_header(&self) -> windows::core::Result<()> {
        let label = self.file_header(|header| header.text());
        if self.header_caption.borrow().as_ref() == Some(&label) {
            // A body refresh can change totals without changing the file label.
            if !self.chrome.header.is_invalid() {
                // SAFETY: This STA owns the header. Invalidation retains no pointers.
                unsafe { InvalidateRect(Some(self.chrome.header), None, false).ok()? };
            }
            return Ok(());
        }
        let wide: Vec<u16> = label.encode_utf16().chain([0]).collect();
        // SAFETY: The owned header copies this live label. Invalidation retains no Rust reference.
        unsafe {
            if !self.chrome.header.is_invalid() {
                SetWindowTextW(self.chrome.header, PCWSTR(wide.as_ptr()))?;
                InvalidateRect(Some(self.chrome.header), None, true).ok()?;
            }
        }
        self.header_caption.replace(Some(label));
        Ok(())
    }

    fn apply_visible_focus_adopt(
        &self,
        adopt: &ViewerAdopt,
        source: Option<&SourceViewerAdopt>,
    ) -> windows::core::Result<bool> {
        let Some(source) = source.filter(|source| {
            self.all_files.get()
                && self.document.borrow().epoch.is_some()
                && self.live_source_error.borrow().is_none()
                && self.pending_focus.borrow().as_ref() == adopt.active_file_identity.as_ref()
                && self.pending_focus.borrow().is_some()
                && self.selected.get() == adopt.selected
                && self.document_owner()
                    == (DocumentOwner {
                        source: source.source_identity.clone(),
                        binding: source.binding_revision,
                        inventory: source.inventory_revision,
                    })
                && *self.live_identities.borrow() == adopt.file_identities
                && adopt.navigation_command_id.is_none()
                && !adopt.loading
                && adopt.error.is_none()
                && adopt.files.get(adopt.selected).is_some_and(|file| {
                    adopt
                        .active_file_identity
                        .as_ref()
                        .is_some_and(|(path, _)| file.path == *path)
                })
        }) else {
            return Ok(false);
        };
        // Select acknowledges authoritative action ownership, not a document refresh.
        // The existing single-flight body path separately verifies its content epoch.
        self.live_active.replace(adopt.active_file_identity.clone());
        self.live_confirmed.replace(None);
        self.live_actions_enabled.set(source.actions_enabled);
        self.live_merge_files
            .replace(Some(source.merge_files.clone()));
        self.visible
            .lock()
            .map_err(|error| invalid_text(error.to_string()))?
            .generation = adopt.generation;
        self.publish_command_state()?;
        self.schedule_file_body()?;
        Ok(true)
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
            if self.apply_visible_focus_adopt(&adopt, source.as_ref())? {
                continue;
            }
            self.capture_viewport_anchor();
            let incoming = adopt.active_file_identity.clone();
            let same_file = match (self.live_active.borrow().as_ref(), incoming.as_ref()) {
                (Some(active), Some(incoming)) => active == incoming,
                _ => false,
            };
            if adopt.navigation_command_id.is_some() {
                self.pending_first_change.set(false);
                self.pending_change_edge.replace(None);
            } else if !same_file && !self.all_files.get() {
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
                self.live_source_identity
                    .replace(source.source_identity.clone());
                self.live_binding_revision.set(source.binding_revision);
                self.live_inventory_revision.set(source.inventory_revision);
                self.applying_adopt.set(true);
                let synced = self.sync_source_combo(source);
                self.applying_adopt.set(false);
                synced?;
            }
            *self.files.borrow_mut() = adopt.files;
            self.live_loading.set(adopt.loading);
            self.live_source_error.replace(adopt.error.clone());
            self.pending_focus.replace(None);
            self.selected.set(adopt.selected);
            if self.all_files.get() {
                self.begin_document()?;
            }
            if retain_confirmed {
                if self.all_files.get() {
                    self.replace_presentation()?;
                }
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
            self.restore_tree_viewport()?;
            self.replace_presentation()?;
            if self.review.open.get()
                && self.review.owner.borrow().as_ref() != self.action_owner().as_ref()
            {
                self.review.owner.replace(None);
                self.review_text(
                    "Review source changed. Select Review notes to load the current file.",
                )?;
                // SAFETY: Stale context cannot authorize a note or thread reply.
                unsafe {
                    for control in [
                        self.review.input,
                        self.review.buttons[0],
                        self.review.buttons[1],
                    ] {
                        let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                            control, false,
                        );
                    }
                }
            }
            self.action_context.replace(None);
            if self.action_draft.borrow().is_some() || self.action_open_owner.borrow().is_some() {
                self.inspect_actions()?;
            } else {
                self.publish_command_state()?;
            }
            if same_file {
                self.set_scroll_preserving_owner(previous_scroll)?;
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
        self.apply_file_bodies()?;
        self.apply_action_results()?;
        self.apply_review_results()
    }

    fn sync_source_combo(&self, source: &SourceViewerAdopt) -> windows::core::Result<()> {
        if self.source_combo.is_invalid() {
            return Ok(());
        }
        let mut bindings = vec![SourceIdentity::WorkingSet];
        let mut labels = vec!["Working set".to_owned()];
        for (id, label) in &source.sources {
            bindings.push(SourceIdentity::History { oid: id.clone() });
            labels.push(format!("{} {}", &id[..id.len().min(8)], label));
        }
        let selected = match &source.source_identity {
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
        let heading: Vec<u16> = labels[selected].encode_utf16().chain([0]).collect();
        *self.source_bindings.borrow_mut() = bindings;
        unsafe {
            SetWindowTextW(self.chrome.source, PCWSTR(heading.as_ptr()))?;
            let _ = SendMessageW(self.source_combo, CB_RESETCONTENT, None, None);
            for label in labels {
                let mut wide: Vec<u16> = label.encode_utf16().chain(Some(0)).collect();
                let _ = SendMessageW(
                    self.source_combo,
                    CB_ADDSTRING,
                    None,
                    Some(LPARAM(wide.as_mut_ptr() as isize)),
                );
            }
            let _ = SendMessageW(
                self.source_combo,
                CB_SETCURSEL,
                Some(WPARAM(selected)),
                None,
            );
        }
        self.resize(self.frame)?;
        Ok(())
    }

    fn request_history_combo(&self) -> windows::core::Result<()> {
        if self.applying_adopt.get() {
            return Ok(());
        }
        self.retire_document()?;
        let Some(live) = self.live.as_ref() else {
            return Ok(());
        };
        let index = unsafe { SendMessageW(self.source_combo, CB_GETCURSEL, None, None).0 };
        if index < 0 {
            return Ok(());
        }
        let binding = self
            .source_bindings
            .borrow()
            .get(index as usize)
            .cloned()
            .unwrap_or(SourceIdentity::Unspecified);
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
        let files = self.presentation_files();
        let Some(file) = files.get(self.selected.get()) else {
            return Ok(());
        };
        if file.notice.as_deref().is_some_and(|notice| {
            notice.starts_with("Loading —") || notice.starts_with("Loading file body:")
        }) {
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
            if self.all_files.get() {
                let header = self
                    .sections
                    .borrow()
                    .iter()
                    .find(|section| section.file == self.selected.get())
                    .map(|section| (section.start, section.top));
                let Some((start, top)) = header else {
                    return Ok(());
                };
                let snapshot = self
                    .visible
                    .lock()
                    .map_err(|error| invalid_text(error.to_string()))?;
                let shown = snapshot
                    .range
                    .is_some_and(|(first, last)| start >= first && start < last);
                let observation = LiveObserve {
                    stage: if shown {
                        "pending-nav-header-applied"
                    } else {
                        "pending-nav-header-scroll"
                    },
                    hwnd: self.pane,
                    command_id: Some(&pending.command_id),
                    generation: snapshot.generation,
                    presentation: snapshot.presentation,
                    document_chars: snapshot.text.len(),
                    split: snapshot.split,
                    scroll_y: snapshot.scroll_y,
                    range: snapshot.range,
                    dest_start: Some(start),
                    detail: None,
                };
                drop(snapshot);
                emit_live_observe(&self.diagnostic, observation)?;
                if !shown {
                    return self.set_scroll((top * self.dpi_y.get() as f32 / 96.0).round() as i32);
                }
            }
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
        let Some((target_index, target_side, label)) =
            file.rows.iter().enumerate().find_map(|(index, row)| {
                if pending.row.is_some_and(|expected| expected != index) {
                    return None;
                }
                let (source, span, side) = if let Some(span) = row
                    .new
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
                        &source.text()[span.start.0..span.end.0],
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
        let navigation = paint
            .as_ref()
            .and_then(|paint| paint.navigation.get(self.selected.get()));
        let Some(navigation) =
            navigation.filter(|navigation| !navigation.rows.is_empty() && !self.live_loading.get())
        else {
            return "0 of 0".to_owned();
        };
        let index = self
            .selected_change
            .get()
            .and_then(|row| navigation.rows.binary_search(&row).ok())
            .map_or_else(
                || {
                    navigation
                        .positions
                        .partition_point(|(_, top)| *top <= self.scroll_y.get())
                        .saturating_sub(1)
                },
                |index| index,
            );
        format!("{} of {}", index + 1, navigation.rows.len())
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
                REVIEW_NOTES_COMMAND,
                self.live.is_some() && self.has_action_owner(),
            ),
            (PREVIOUS_FILE_COMMAND, previous_file),
            (NEXT_FILE_COMMAND, next_file),
            (
                COPY_COMMAND,
                flags.copy || (self.all_files.get() && self.source_selection.borrow().is_some()),
            ),
            (SELECT_ALL_COMMAND, flags.select_all),
            (SOURCE_DETAILS_COMMAND, flags.source_details),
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
            let mut caption: Vec<u16> = self.change_position().encode_utf16().chain([0]).collect();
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
            if !self.chrome.columns.is_invalid() {
                InvalidateRect(Some(self.chrome.columns), None, false).ok()?;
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
                    (shell::SINGLE_FILE, !self.all_files.get(), has_source),
                    (shell::ALL_FILES, self.all_files.get(), has_source),
                    (shell::CHANGES, !self.all_lines.get(), has_source),
                    (shell::ALL, self.all_lines.get(), has_source),
                    (shell::UNIFIED, !self.split.get(), has_source),
                    (shell::SPLIT, self.split.get(), has_source),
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
                DrawMenuBar(self.frame)?;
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
            && (!self.all_files.get() || !matches!(self.live, Some(LiveBridge::Sources(_))) || {
                let document = self.document.borrow();
                document.owner.as_ref() == Some(&self.document_owner())
                    && document.epoch.is_some()
                    && document.slots.get(self.selected.get()).is_some_and(|slot| {
                        slot.confirmed
                            && slot.error.is_none()
                            && slot.body.as_ref() == self.files.borrow().get(self.selected.get())
                    })
            })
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
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: This STA owns the read-only EDIT. The control copies the text.
        unsafe { SetWindowTextW(self.review.text, PCWSTR(wide.as_ptr())) }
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
                .review_text("Review context unavailable. Select a fully loaded source file.");
        };
        if matches!(
            action,
            soda_ui_contract::NativeContextAction::PostNote { .. }
                | soda_ui_contract::NativeContextAction::Reply { .. }
        ) && self.review.owner.borrow().as_ref() != Some(&owner)
        {
            return self.review_text(
                "Review context changed. Select Review notes and confirm the current file.",
            );
        }
        let Some(live) = self.live.as_ref() else {
            return self.review_text("Captured review has no live notes session.");
        };
        let command = SourceLiveCommand::ReviewContext {
            owner: owner.clone(),
            action,
            reply: self.review.reply.clone(),
        };
        live.send_source(command).map_err(invalid_text)?;
        self.review.owner.replace(Some(owner));
        self.review.in_flight.set(true);
        // SAFETY: Only the current request may enable composer controls again.
        unsafe {
            for control in [
                self.review.input,
                self.review.buttons[0],
                self.review.buttons[1],
            ] {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(control, false);
            }
        }
        Ok(())
    }

    fn open_review_context(
        &self,
        action: soda_ui_contract::NativeContextAction,
    ) -> windows::core::Result<()> {
        self.review.open.set(true);
        // SAFETY: All panel controls belong to this live frame.
        unsafe {
            for control in self.review.controls() {
                let _ = ShowWindow(control, SW_SHOW);
            }
        }
        self.resize(self.frame)?;
        self.send_review(action)
    }

    fn post_review_note(&self, reply: bool) -> windows::core::Result<()> {
        let body = self.action_edit_text(self.review.input)?;
        let action = if reply {
            // SAFETY: The selected item index is checked against the owned thread inventory.
            let selected = unsafe { SendMessageW(self.review.thread, CB_GETCURSEL, None, None).0 };
            let thread = usize::try_from(selected).ok().and_then(|index| {
                self.review
                    .threads
                    .borrow()
                    .get(index)
                    .map(|(id, _)| id.clone())
            });
            let Some(thread) = thread else {
                return self.review_text("Select the exact thread before replying.");
            };
            soda_ui_contract::NativeContextAction::Reply { thread, body }
        } else {
            soda_ui_contract::NativeContextAction::PostNote { body, line: None }
        };
        self.send_review(action)
    }

    fn apply_review_results(&self) -> windows::core::Result<()> {
        let replies: Vec<_> = self.review.results.borrow().try_iter().collect();
        for reply in replies {
            self.review.in_flight.set(false);
            let current = self.action_owner();
            let same_owner = current.as_ref() == Some(&reply.owner);
            let can_compose = same_owner && reply.composer && reply.result.is_ok();
            if reply.applied {
                // SAFETY: An applied note must not leave a reusable submission in the composer.
                unsafe {
                    SetWindowTextW(self.review.input, w!(""))?;
                }
            }
            let text = match reply.result {
                Ok(view) if same_owner => {
                    let previous = {
                        // SAFETY: The panel owns this combo; its indices refer to the stored ids.
                        let selected =
                            unsafe { SendMessageW(self.review.thread, CB_GETCURSEL, None, None).0 };
                        usize::try_from(selected).ok().and_then(|index| {
                            self.review
                                .threads
                                .borrow()
                                .get(index)
                                .map(|(id, _)| id.clone())
                        })
                    };
                    // SAFETY: ComboBox copies each label during synchronous dispatch.
                    unsafe {
                        SendMessageW(self.review.thread, CB_RESETCONTENT, None, None);
                        for (_, label) in &view.threads {
                            let wide: Vec<u16> = label.encode_utf16().chain([0]).collect();
                            if SendMessageW(
                                self.review.thread,
                                CB_ADDSTRING,
                                None,
                                Some(LPARAM(wide.as_ptr() as isize)),
                            )
                            .0 < 0
                            {
                                return Err(invalid_text(
                                    "native review thread label allocation failed",
                                ));
                            }
                        }
                        if let Some(index) = previous.and_then(|id| {
                            view.threads.iter().position(|(thread, _)| *thread == id)
                        }) {
                            SendMessageW(
                                self.review.thread,
                                CB_SETCURSEL,
                                Some(WPARAM(index)),
                                None,
                            );
                        }
                        if reply.mutation {
                            SetWindowTextW(self.review.input, w!(""))?;
                        }
                    }
                    self.review.threads.replace(view.threads);
                    view.text
                }
                Ok(_) if reply.mutation => format!(
                    "Note applied to {} [{}]. Select Review notes to read the current source.",
                    reply.owner.file, reply.owner.changelist
                ),
                Ok(_) => "Review context changed. Select Review notes to reload.".to_owned(),
                Err(error) => error,
            };
            self.review_text(&text).map_err(|error| {
                invalid_text(format!("native review text update failed: {error}"))
            })?;
            (self.diagnostic)(&format!("native action: review-context {text}"))
                .map_err(invalid_text)?;
            // SAFETY: Availability reflects this exact completed request, not an automatic mutation retry.
            unsafe {
                for control in [
                    self.review.input,
                    self.review.buttons[0],
                    self.review.buttons[1],
                ] {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                        control,
                        can_compose,
                    );
                }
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
        Ok(shell::FooterPresentation {
            left: [
                format!(
                    "{} file{}",
                    files.len(),
                    if files.len() == 1 { "" } else { "s" }
                ),
                source,
                files
                    .get(file_index)
                    .map_or_else(String::new, |file| file.path.clone()),
            ],
            right: [
                "F7 / Shift+F7 Change".to_owned(),
                format!(
                    "Ln {}",
                    line.map_or_else(|| "-".to_owned(), |line| line.to_string())
                ),
                "UTF-8".to_owned(),
                "F8 Details".to_owned(),
            ],
        })
    }

    fn publish_shell_status(&self) -> windows::core::Result<()> {
        if !self.chrome.note.is_invalid() {
            let source = self.action_edit_text(self.chrome.source)?;
            if self.action_edit_text(self.chrome.note)? != source {
                let text: Vec<u16> = source.encode_utf16().chain([0]).collect();
                // SAFETY: This STA owns the note and SetWindowTextW copies its caption.
                unsafe {
                    SetWindowTextW(self.chrome.note, PCWSTR(text.as_ptr()))?;
                }
            }
        }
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
            } else if self.all_files.get() && matches!(self.live, Some(LiveBridge::Sources(_))) && {
                let document = self.document.borrow();
                document.epoch.is_none() && document.slots.iter().any(|slot| slot.body.is_some())
            } {
                Cow::Borrowed("Revalidating source...")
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
                None => match self.source_selection.borrow().as_ref().filter(|_| self.all_files.get()) {
                    Some(selection) => format!(
                        "{text}\nSelection: {} source, {} [{}] to {} [{}]. Copy includes hidden context.",
                        if selection.side { "new" } else { "old" },
                        selection.start.identity.0, selection.start.identity.1,
                        selection.end.identity.0, selection.end.identity.1,
                    ),
                    None => text.into_owned(),
                },
            }
        };
        let text = if self.all_files.get() && matches!(self.live, Some(LiveBridge::Sources(_))) {
            let document = self.document.borrow();
            let ready = document
                .slots
                .iter()
                .filter(|slot| slot.confirmed && slot.error.is_none() && slot.body.is_some())
                .count();
            let failed = document
                .slots
                .iter()
                .filter(|slot| slot.confirmed && slot.error.is_some())
                .count();
            let loading = document.slots.len() - ready - failed;
            format!(
                "{text}\nFiles: {ready}/{} ready, {loading} loading, {failed} failed.{}",
                document.slots.len(),
                if self.pending_focus.borrow().is_some() || document.epoch.is_none() {
                    " File actions await source confirmation."
                } else {
                    ""
                }
            )
        } else {
            text
        };
        let text = if self.all_files.get()
            && !self.tree.is_invalid()
            && self
                .tree_items
                .borrow()
                .get(self.selected.get())
                .is_some_and(|item| item.0 == 0)
        {
            let (path, changelist) = self
                .document_identity(self.selected.get())
                .ok_or_else(unavailable)?;
            format!(
                "{text}\nVisible file is outside the sidebar filter: {path}{}",
                if changelist.is_empty() {
                    String::new()
                } else {
                    format!(" [{changelist}]")
                }
            )
        } else {
            text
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
                        unsafe {
                            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                                self.action_apply,
                                can_apply,
                            );
                        }
                        if should_open {
                            self.action_open_owner.replace(None);
                            self.show_file_action()?;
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
                    self.close_action_input()?;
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

    fn open_file_action(&self, prompt: NativeActionPrompt) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return self.set_action_status("A native action is still pending.");
        }
        self.close_action_input()?;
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
            context.changelist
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
                let _ = ShowWindow(self.merge_preview, SW_SHOW);
                SetWindowTextW(
                    self.merge_preview,
                    w!("Choose a reference and, for chunk resolution, a canonical chunk."),
                )?;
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

    fn close_action_input(&self) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return self
                .set_action_status("The action is pending. Cancel cannot undo a queued mutation.");
        }
        self.action_draft.replace(None);
        self.action_open_owner.replace(None);
        // SAFETY: These controls remain owned by the live frame.
        unsafe {
            for control in [
                self.action_input,
                self.action_line,
                self.action_apply,
                self.action_cancel,
                self.merge_reference,
                self.merge_chunk,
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

    fn update_merge_preview(&self) -> windows::core::Result<()> {
        if self.action_in_flight.get() {
            return Ok(());
        }
        let Some((_, context)) = self.action_draft.borrow().clone() else {
            return Ok(());
        };
        let Some((reference, chunk)) = self.selected_merge_target(&context) else {
            return self.set_action_status(
                "Choose a reference and a canonical chunk if required before Apply.",
            );
        };
        let (sides, heading) = match chunk {
            Some(id) => {
                let Some(chunk) = context.merge_chunks.iter().find(|chunk| chunk.id == id) else {
                    return self.set_action_status("The selected canonical chunk is unavailable.");
                };
                (
                    &chunk.sides,
                    format!("{} — Chunk {} [{}]", context.file, chunk.ordinal + 1, id),
                )
            }
            None => (
                &context.merge_references,
                format!("{} — Whole file", context.file),
            ),
        };
        let Some(side) = sides.iter().find(|side| side.reference == reference) else {
            return self.set_action_status("The selected merge reference is unavailable.");
        };
        let text = format!(
            "{heading}\r\n{}\r\n\r\n{}",
            side.label,
            side.content
                .as_deref()
                .unwrap_or("(Source is absent or text is unavailable.)")
        );
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: This STA owns the read-only EDIT, which copies the preview text.
        unsafe { SetWindowTextW(self.merge_preview, PCWSTR(text.as_ptr()))? };
        Ok(())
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
        let action = match self.action_prompt.get() {
            NativeActionPrompt::Assign => NativeFileAction::Assign {
                changelist: self.action_edit_text(self.action_input)?,
            },
            NativeActionPrompt::AssignLine => {
                let text = self.action_edit_text(self.action_line)?;
                let Ok(line) = text.trim().parse::<u64>() else {
                    return self.set_action_status("Enter a positive worktree line number.");
                };
                if line == 0 {
                    return self.set_action_status("Enter a positive worktree line number.");
                }
                NativeFileAction::Chunk {
                    changelist: self.action_edit_text(self.action_input)?,
                    line,
                }
            }
            NativeActionPrompt::Revert => NativeFileAction::Revert,
            NativeActionPrompt::RevertChangelist => NativeFileAction::RevertChangelist,
            NativeActionPrompt::SubmitChangelist => NativeFileAction::SubmitChangelist,
            NativeActionPrompt::ResolveFile | NativeActionPrompt::ResolveChunk => {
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
            for control in [self.merge_reference, self.merge_chunk] {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(control, false);
            }
        }
        self.action_context.replace(None);
        self.set_action_status("Applying confirmed file action...")?;
        self.publish_command_state()
    }

    fn hit(&self, x: f32, y: f32, side: Option<bool>) -> windows::core::Result<(usize, bool)> {
        self.hit_run(x, y, side, true)
    }

    fn hit_run(
        &self,
        x: f32,
        y: f32,
        side: Option<bool>,
        source_only: bool,
    ) -> windows::core::Result<(usize, bool)> {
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
            .filter(|r| r.selectable || (!source_only && self.all_files.get()))
            .filter(|r| (!source_only && !r.selectable) || side.is_none_or(|s| r.side == s))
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
        if self.all_files.get() {
            let selection = if start == end {
                None
            } else {
                Some(SourceSelection {
                    start: self.source_point(start, side)?,
                    end: self.source_point(end, side)?,
                    side,
                })
            };
            self.source_selection.replace(selection);
        }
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
        if self.all_files.get() {
            self.publish_shell_status()?;
        }
        self.publish_command_state()
    }

    fn pointer(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> windows::core::Result<()> {
        let x = (lparam.0 as u16 as i16) as f32;
        let y = ((lparam.0 >> 16) as u16 as i16) as f32;
        let source_ready = |file: Option<usize>| {
            self.layouts
                .borrow()
                .iter()
                .any(|run| run.selectable && file.is_none_or(|file| run.file == file))
        };
        if message == WM_LBUTTONDOWN {
            // SAFETY: This STA flushes only its owned pane before using presented hit geometry.
            unsafe { UpdateWindow(self.pane).ok()? };
            let dip_x = x * 96.0 / self.dpi_x.get() as f32;
            let dip_y = y * 96.0 / self.dpi_y.get() as f32;
            let target = self.overview.borrow().target(dip_x, dip_y);
            if let Some(target) = target {
                if self.all_files.get() {
                    self.header_anchor.replace(None);
                    self.viewport_anchor.replace(None);
                    self.focus_file(target.file, false)?;
                }
                self.set_scroll((target.top * self.dpi_y.get() as f32 / 96.0).floor() as i32)?;
                self.selected_change.set(Some(target.row));
                return Ok(());
            }
            let document_y = dip_y + self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
            let section = self
                .sections
                .borrow()
                .iter()
                .rev()
                .find(|section| document_y >= section.top)
                .map(|section| (section.file, document_y < section.header_bottom));
            if let Some((index, true)) = section {
                self.source_drag.replace(None);
                self.anchor.set(None);
                return self.focus_file(index, true);
            }
            let fold = self
                .fold_bounds
                .borrow()
                .iter()
                .position(|fold| document_y >= fold.top && document_y < fold.bottom);
            if let Some(index) = fold {
                return self.expand_fold(index);
            }
            if !source_ready(section.map(|(file, _)| file)) {
                return Ok(());
            }
            let (position, side) = self.hit(x, y, None)?;
            if self.all_files.get() {
                self.header_anchor.replace(None);
                let point = self.source_point(position, side)?;
                let index = self.file_index(&point.identity).ok_or_else(unavailable)?;
                self.focus_file(index, false)?;
                self.source_drag.replace(Some(point));
            }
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
            if !source_ready(None) {
                if message == WM_LBUTTONUP {
                    self.anchor.set(None);
                    self.source_drag.replace(None);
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
            if self.all_files.get() {
                let first = self.source_drag.borrow().clone().ok_or_else(unavailable)?;
                let last = self.source_point(position, side)?;
                self.source_selection.replace(Some(SourceSelection {
                    start: first,
                    end: last,
                    side,
                }));
                let selection = self.project_source_selection();
                self.visible
                    .lock()
                    .map_err(|e| invalid_text(e.to_string()))?
                    .selection = selection;
                // SAFETY: The owned pane is invalidated after all selection borrows end.
                unsafe {
                    InvalidateRect(Some(self.pane), None, false).ok()?;
                }
                self.publish_shell_status()?;
                self.publish_command_state()?;
            } else {
                self.select(anchor, position, side)?;
            }
            if message == WM_LBUTTONUP {
                self.anchor.set(None);
                self.source_drag.replace(None);
                // SAFETY: The matching button-down took capture for this pane.
                unsafe {
                    ReleaseCapture()?;
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn text_request(&self, request: &TextRequest) -> windows::core::Result<TextReply> {
        if request.presentation != self.presentation.get() {
            return Err(unavailable());
        }
        match request.kind.clone() {
            TextRequestKind::Hit(point) => {
                let mut point = windows::Win32::Foundation::POINT {
                    x: point.0,
                    y: point.1,
                };
                // SAFETY: Stack point is owned; convert screen coordinates for this pane.
                unsafe {
                    windows::Win32::Graphics::Gdi::ScreenToClient(self.pane, &mut point).ok()?;
                }
                Ok(TextReply::Hit(
                    self.hit_run(point.x as f32, point.y as f32, None, false)?.0,
                ))
            }
            TextRequestKind::Select(start, end) => {
                // Flush an outstanding same-presentation resize before reading bodies.
                // SAFETY: Owned pane; no lock/borrow spans this synchronous paint.
                unsafe {
                    UpdateWindow(self.pane).ok()?;
                }
                let side = {
                    let visible = self
                        .visible
                        .lock()
                        .map_err(|e| invalid_text(e.to_string()))?;
                    if start == end {
                        true
                    } else {
                        let first = visible
                            .bodies
                            .iter()
                            .find(|b| start >= b.start && start < b.end)
                            .ok_or_else(unsupported)?;
                        if !visible
                            .bodies
                            .iter()
                            .any(|b| b.side == first.side && end > b.start && end <= b.end)
                        {
                            return Err(unsupported());
                        }
                        first.side
                    }
                };
                self.select(start, end, side)?;
                Ok(TextReply::Selected)
            }
            TextRequestKind::Rectangles(start, end) => {
                // SAFETY: Flush current wrapping before taking the STA layout borrow.
                unsafe {
                    UpdateWindow(self.pane).ok()?;
                }
                let mut origin = windows::Win32::Foundation::POINT::default();
                // SAFETY: Convert the pane's owned client origin to screen pixels.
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
                        let bottom = ((hit.top + hit.height) as f64 * yscale
                            - self.scroll_y.get() as f64)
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
                Ok(TextReply::Rectangles(result))
            }
        }
    }

    fn copy_selection(&self) -> windows::core::Result<()> {
        if self.all_files.get() {
            let selection = self.source_selection.borrow().clone();
            if let Some(selection) = selection {
                return match self.copy_source_selection(&selection) {
                    Ok(text) => put_clipboard(self.pane, &text),
                    Err(error) => {
                        (self.diagnostic)(&format!("native source copy refused: {error}"))
                            .map_err(invalid_text)?;
                        self.set_action_status(&format!("Copy refused: {error}"))
                    }
                };
            }
            return Ok(());
        }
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
        if self.all_files.get() {
            let files = self.presentation_files();
            let file = files.get(self.selected.get()).ok_or_else(unavailable)?;
            if let Some(notice) = &file.notice {
                return self
                    .set_action_status(&format!("Selection refused: {}: {notice}", file.path));
            }
            let identity = self
                .document_identity(self.selected.get())
                .ok_or_else(unavailable)?;
            let length = if side {
                file.new.text().len()
            } else {
                file.old.text().len()
            };
            self.source_selection.replace(Some(SourceSelection {
                start: SourcePoint {
                    identity: identity.clone(),
                    offset: 0,
                },
                end: SourcePoint {
                    identity,
                    offset: length,
                },
                side,
            }));
            let selection = self.project_source_selection();
            self.visible
                .lock()
                .map_err(|e| invalid_text(e.to_string()))?
                .selection = selection;
            // SAFETY: The selection lock is released before repainting the owned pane.
            unsafe {
                InvalidateRect(Some(self.pane), None, false).ok()?;
            }
            self.publish_shell_status()?;
            return self.publish_command_state();
        }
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

fn put_clipboard(hwnd: HWND, text: &str) -> windows::core::Result<()> {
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
                return Err(windows::core::Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), pointer, units.len());
            windows::Win32::Foundation::SetLastError(windows::Win32::Foundation::WIN32_ERROR(0));
            if let Err(error) = GlobalUnlock(memory) {
                if windows::Win32::Foundation::GetLastError().0 != 0 {
                    return Err(error);
                }
            }
            OpenClipboard(Some(hwnd))?;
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
                if message == WM_COPYDATA && hwnd == state.pane && lparam.0 != 0 {
                    let copy = &*(lparam.0 as *const NativeCopyData);
                    if copy.dw_data == 1 || copy.dw_data == 2 {
                        let units = (copy.cb_data as usize) / 2;
                        if copy.lp_data.is_null() || units == 0 {
                            return LRESULT(0);
                        }
                        let path: Vec<u16> =
                            std::slice::from_raw_parts(copy.lp_data.cast::<u16>(), units)
                                .iter()
                                .copied()
                                .take_while(|value| *value != 0)
                                .collect();
                        let path = String::from_utf16_lossy(&path);
                        let text = if copy.dw_data == 1 {
                            state.visible_text()
                        } else {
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
                        };
                        let _ = std::fs::write(&path, &text);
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
                        let mut search = RECT::default();
                        if GetWindowRect(state.chrome.search, &mut search).is_ok() {
                            let mut origin = windows::Win32::Foundation::POINT {
                                x: search.left,
                                y: search.top,
                            };
                            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(
                                state.frame,
                                &mut origin,
                            );
                            let scale = state.dpi_x.get() as f32 / 96.0;
                            let filter = RECT {
                                left: origin.x - (30.0 * scale).round() as i32,
                                right: origin.x + search.right - search.left
                                    + (7.0 * scale).round() as i32,
                                top: origin.y - scale.round() as i32,
                                bottom: origin.y + search.bottom - search.top
                                    + scale.round() as i32,
                            };
                            let brush = windows::Win32::Graphics::Gdi::SelectObject(
                                dc,
                                windows::Win32::Graphics::Gdi::GetStockObject(
                                    windows::Win32::Graphics::Gdi::DC_BRUSH,
                                ),
                            );
                            let pen = windows::Win32::Graphics::Gdi::SelectObject(
                                dc,
                                windows::Win32::Graphics::Gdi::GetStockObject(
                                    windows::Win32::Graphics::Gdi::DC_PEN,
                                ),
                            );
                            windows::Win32::Graphics::Gdi::SetDCBrushColor(dc, palette.background);
                            windows::Win32::Graphics::Gdi::SetDCPenColor(dc, palette.border);
                            let radius = (6.0 * scale).round() as i32;
                            let _ = windows::Win32::Graphics::Gdi::RoundRect(
                                dc,
                                filter.left,
                                filter.top,
                                filter.right,
                                filter.bottom,
                                radius,
                                radius,
                            );
                            windows::Win32::Graphics::Gdi::SelectObject(dc, brush);
                            windows::Win32::Graphics::Gdi::SelectObject(dc, pen);
                            let glyph = RECT {
                                left: filter.left + (7.0 * scale).round() as i32,
                                right: filter.left + (23.0 * scale).round() as i32,
                                top: filter.top,
                                bottom: filter.bottom,
                            };
                            shell::draw_icon(
                                dc,
                                &glyph,
                                shell::SEARCH_ICON,
                                palette.muted,
                                state.theme.get(),
                                state.dpi_y.get(),
                            );
                        }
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
                    }
                    return LRESULT(brush);
                }
                if message == WM_DRAWITEM {
                    let item = &*(lparam.0 as *const windows::Win32::UI::Controls::DRAWITEMSTRUCT);
                    if item.hwndItem == state.chrome.note {
                        use windows::Win32::Graphics::Gdi::*;
                        let palette = state.theme.get().palette();
                        shell::fill(item.hDC, &item.rcItem, palette.surface);
                        shell::fill(
                            item.hDC,
                            &RECT {
                                bottom: item.rcItem.top + 1,
                                ..item.rcItem
                            },
                            palette.border,
                        );
                        if let Ok(text) = state.action_edit_text(item.hwndItem) {
                            let font = HFONT(
                                SendMessageW(item.hwndItem, WM_GETFONT, None, None).0 as *mut _,
                            );
                            let previous = SelectObject(item.hDC, font.into());
                            SetBkMode(item.hDC, TRANSPARENT);
                            SetTextColor(item.hDC, palette.muted);
                            let inset = ((12 * state.dpi_x.get() + 48) / 96) as i32;
                            let mut bounds = RECT {
                                left: inset,
                                right: item.rcItem.right - inset,
                                ..item.rcItem
                            };
                            DrawTextW(
                                item.hDC,
                                &mut text.encode_utf16().collect::<Vec<_>>(),
                                &mut bounds,
                                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );
                            SelectObject(item.hDC, previous);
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
                                shell::draw_status(
                                    item,
                                    &text,
                                    font,
                                    state.theme.get().palette(),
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
                    if item.hwndItem == state.chrome.header {
                        let font = state.control_font.borrow().as_ref().map(|font| font.0);
                        if let Some(font) = font {
                            let title = state.painted_file_title();
                            let totals = state.file_header(|header| {
                                header
                                    .current()
                                    .and_then(|index| header.files.get(index))
                                    .map_or((0, 0), |file| {
                                        file.rows.iter().fold((0, 0), |(added, removed), row| {
                                            (
                                                added + usize::from(row.kind == RowKind::Insert),
                                                removed + usize::from(row.kind == RowKind::Delete),
                                            )
                                        })
                                    })
                            });
                            let counts_font = windows::Win32::Graphics::Gdi::HFONT(
                                SendMessageW(state.chrome.count, WM_GETFONT, None, None).0
                                    as *mut _,
                            );
                            shell::draw_header(
                                item,
                                &title,
                                font,
                                counts_font,
                                state.theme.get(),
                                totals,
                            );
                            return LRESULT(1);
                        }
                    }
                    if [
                        state.chrome.heading,
                        state.chrome.count,
                        state.chrome.columns,
                    ]
                    .contains(&item.hwndItem)
                    {
                        if let Some(font) = state.control_font.borrow().as_ref().map(|font| font.0)
                        {
                            let styled = windows::Win32::Graphics::Gdi::HFONT(
                                SendMessageW(item.hwndItem, WM_GETFONT, None, None).0 as *mut _,
                            );
                            let font = if styled.is_invalid() { font } else { styled };
                            if item.hwndItem == state.chrome.columns {
                                shell::draw_columns(
                                    item,
                                    font,
                                    state
                                        .chrome
                                        .metadata_font
                                        .borrow()
                                        .as_ref()
                                        .map_or(font, |font| font.0),
                                    state.theme.get(),
                                    state.split.get(),
                                );
                            } else if let Ok(text) = state.action_edit_text(item.hwndItem) {
                                shell::draw_pane_label(item, &text, font, state.theme.get());
                            }
                            return LRESULT(1);
                        }
                    }
                }
                if message == WM_NOTIFY {
                    use windows::Win32::UI::Controls::*;
                    let header = &*(lparam.0 as *const NMHDR);
                    if header.code == NM_CUSTOMDRAW {
                        if header.hwndFrom == state.toolbar {
                            return LRESULT(shell::toolbar_draw(
                                &*(lparam.0 as *const NMCUSTOMDRAW),
                                state.all_lines.get(),
                                state.split.get(),
                                state.all_files.get(),
                                &state.change_position(),
                                state.live.is_some(),
                                state.theme.get(),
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
                                draw.clrText = if !selected && !root && draw.nmcd.lItemlParam.0 < 0
                                {
                                    palette.muted
                                } else {
                                    palette.foreground
                                };
                                draw.clrTextBk = if selected {
                                    palette.selected
                                } else {
                                    palette.surface
                                };
                                return LRESULT(CDRF_NOTIFYPOSTPAINT as isize);
                            }
                            if draw.nmcd.dwDrawStage == CDDS_ITEMPOSTPAINT
                                && draw.nmcd.lItemlParam.0 >= 0
                            {
                                use windows::Win32::Graphics::Gdi::*;
                                let file = state
                                    .files
                                    .borrow()
                                    .get(draw.nmcd.lItemlParam.0 as usize)
                                    .cloned();
                                if let Some(file) = file {
                                    let status_font = HFONT(
                                        SendMessageW(state.chrome.count, WM_GETFONT, None, None).0
                                            as *mut _,
                                    );
                                    if let Err(error) = shell::draw_tree_file(
                                        draw,
                                        &file,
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
                    WM_SIZE if hwnd != state.pane => state.resize(hwnd),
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
                            w!("Ctrl+P  Find file\nCtrl+C  Copy source\nCtrl+A  Select all source\nCtrl+\\  Unified / Split\nF7 / Shift+F7  Next / previous change\nAlt+Down / Alt+Up  Next / previous file\nAlt+Right / Alt+Left  Next / previous history source\nF5  Refresh\nF8  Status details\nCtrl+Shift+L  Light / dark theme\nEnter  Expand focused context\nEsc  Cancel"),
                            w!("sd vdiff - Keyboard shortcuts"), MB_OK | MB_ICONINFORMATION);
                        if result.0 == 0 {
                            Err(windows::core::Error::from_thread())
                        } else {
                            Ok(())
                        }
                    }
                    WM_COMMAND
                        if wparam.0 & 0xffff == STATUS_DETAILS_COMMAND
                            || (wparam.0 & 0xffff == ACTION_STATUS_CONTROL
                                && (wparam.0 >> 16) as u32 == STN_CLICKED) =>
                    {
                        state.status_details()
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
                    WM_COMMAND
                        if matches!(
                            wparam.0 & 0xffff,
                            shell::PREVIOUS_SOURCE | shell::NEXT_SOURCE
                        ) =>
                    {
                        state.navigate_source(wparam.0 & 0xffff == shell::NEXT_SOURCE)
                    }
                    WM_COMMAND
                        if matches!(wparam.0 & 0xffff, shell::SINGLE_FILE | shell::ALL_FILES) =>
                    {
                        state.set_file_scope(wparam.0 & 0xffff == shell::ALL_FILES)
                    }
                    WM_COMMAND if matches!(wparam.0 & 0xffff, shell::CHANGES | shell::ALL) => {
                        state.all_lines.set(wparam.0 & 0xffff == shell::ALL);
                        if !state.all_files.get() {
                            state.scroll_y.set(0);
                        }
                        state.replace_presentation()
                    }
                    WM_COMMAND if matches!(wparam.0 & 0xffff, shell::UNIFIED | shell::SPLIT) => {
                        state.split.set(wparam.0 & 0xffff == shell::SPLIT);
                        state.replace_presentation()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND => {
                        let _ = SetFocus(Some(state.chrome.search));
                        Ok(())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::REFRESH => {
                        state.retire_document().and_then(|()| {
                            state.publish_command_state()?;
                            if let Some(LiveBridge::Sources(runtime)) = state.live.as_ref() {
                                runtime
                                    .commands
                                    .send(SourceLiveCommand::Refresh)
                                    .map_err(|e| invalid_text(e.to_string()))
                            } else {
                                Ok(())
                            }
                        })
                    }
                    WM_COMMAND
                        if wparam.0 & 0xffff == shell::SEARCH
                            && (wparam.0 >> 16) as u32 == EN_CHANGE =>
                    {
                        state
                            .rebuild_file_tree()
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
                    WM_COMMAND if wparam.0 & 0xffff == SOURCE_DETAILS_COMMAND => {
                        state.source_details()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == REVIEW_NOTES_COMMAND => {
                        state.open_review_context(soda_ui_contract::NativeContextAction::Notes)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == BLAME_OLD_COMMAND => state
                        .open_review_context(soda_ui_contract::NativeContextAction::Blame {
                            old: true,
                        }),
                    WM_COMMAND if wparam.0 & 0xffff == BLAME_NEW_COMMAND => state
                        .open_review_context(soda_ui_contract::NativeContextAction::Blame {
                            old: false,
                        }),
                    WM_COMMAND if wparam.0 & 0xffff == POST_NOTE_COMMAND => {
                        state.post_review_note(false)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == REPLY_NOTE_COMMAND => {
                        state.post_review_note(true)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == CLOSE_REVIEW_COMMAND => {
                        state.review.open.set(false);
                        for control in state.review.controls() {
                            let _ = ShowWindow(control, SW_HIDE);
                        }
                        state.resize(state.frame)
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
                        state.close_action_input()
                    }
                    WM_COMMAND if (wparam.0 >> 16) as u32 == CBN_SELCHANGE => {
                        if HWND(lparam.0 as *mut c_void) == state.source_combo {
                            state.request_history_combo()
                        } else {
                            Ok(())
                        }
                    }
                    WM_NOTIFY => {
                        let header = &*(lparam.0 as *const NMHDR);
                        if header.hwndFrom == state.tree
                            && header.code == windows::Win32::UI::Controls::NM_CLICK
                            && state.all_files.get()
                        {
                            state.navigate_clicked_tree_file()
                        } else if header.hwndFrom == state.tree
                            && header.code == windows::Win32::UI::Controls::TVN_SELCHANGINGW
                        {
                            state.capture_tree_viewport()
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
                            } else if state.all_files.get() {
                                state.focus_file(index, true)
                            } else if same {
                                state.selected.set(index);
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
                        state.layouts.replace(Rc::default());
                        state.target.borrow_mut().take();
                        state.retire_document().and_then(|()| DestroyWindow(hwnd))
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
            // SAFETY: Callback runs on the viewer UI thread; quitting prevents further use after failure.
            unsafe { PostQuitMessage(1) };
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
    )
}

pub fn run_captured(
    files: Vec<TextFile>,
    identities: Vec<(String, String)>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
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
    )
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
    if generation == 0 {
        return Err("live viewer requires a generation-bound snapshot".to_owned());
    }
    let title = repository.as_ref().map_or_else(
        || "sd vdiff".to_owned(),
        |path| format!("sd vdiff  |  {}", path.display()),
    );
    run_configured(
        &title,
        shell::FileInventory {
            files,
            identities: Vec::new(),
            repository,
        },
        on_ready,
        diagnostic,
        Some(LiveBridge::Sources(live)),
        worker,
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
    )
}

fn run_configured(
    title: &str,
    files: impl Into<shell::FileInventory>,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    live: Option<LiveBridge>,
    worker: Option<&JoinHandle<Result<(), String>>>,
) -> Result<(), String> {
    let cleanup = Rc::new(RefCell::new(None));
    let result = run_inner(
        title,
        files.into(),
        on_ready,
        diagnostic,
        cleanup.clone(),
        live,
        worker,
    )
    .map_err(|error| error.to_string());
    let cleanup_error = cleanup.borrow_mut().take();
    match (result, cleanup_error) {
        (result, None) => result,
        (Ok(()), Some(error)) => Err(error),
        (Err(error), Some(cleanup)) => Err(format!("{error}; {cleanup}")),
    }
}

fn run_inner(
    title: &str,
    inventory: shell::FileInventory,
    on_ready: impl FnOnce() -> Result<(), String>,
    diagnostic: impl Fn(&str) -> Result<(), String> + 'static,
    cleanup: Rc<RefCell<Option<String>>>,
    live: Option<LiveBridge>,
    worker: Option<&JoinHandle<Result<(), String>>>,
) -> windows::core::Result<()> {
    // SAFETY: This scope owns the STA, class definitions, frame, child handles and boxed State. Their destruction order keeps callback userdata valid.
    unsafe {
        let shell::FileInventory {
            files,
            identities: captured_identities,
            repository,
        } = inventory;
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
        let frame = Frame(
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("SodaNativeReview"),
                PCWSTR(title_wide.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                1361,
                944,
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
                w!("ComboBox"),
                w!("History source"),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
                    | WINDOW_STYLE((CBS_DROPDOWNLIST | CBS_HASSTRINGS) as u32),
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
            // Paint one native row. Full text stays in the accessible
            // control and in Status details, reached by click or the F8 menu item.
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
        let merge_preview = CreateWindowExW(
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
            Some(HMENU(MERGE_PREVIEW_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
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
        let review_input = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            0,
            0,
            Some(frame.0),
            Some(HMENU(REVIEW_INPUT_CONTROL as *mut c_void)),
            Some(instance),
            None,
        )?;
        let review_text = CreateWindowExW(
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
        let review_thread = merge_combo(REVIEW_THREAD_CONTROL)?;
        let mut review_buttons = [HWND::default(); 3];
        for (slot, (command, label)) in review_buttons.iter_mut().zip([
            (POST_NOTE_COMMAND, "Post note"),
            (REPLY_NOTE_COMMAND, "Reply to thread"),
            (CLOSE_REVIEW_COMMAND, "Close review context"),
        ]) {
            let wide: Vec<u16> = label.encode_utf16().chain([0]).collect();
            *slot = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("BUTTON"),
                PCWSTR(wide.as_ptr()),
                WS_CHILD | WS_TABSTOP,
                0,
                0,
                0,
                0,
                Some(frame.0),
                Some(HMENU(command as *mut c_void)),
                Some(instance),
                None,
            )?;
        }
        let (review_reply, review_results) = mpsc::channel();
        let review = ReviewPanel {
            open: Cell::new(false),
            owner: RefCell::new(None),
            in_flight: Cell::new(false),
            reply: review_reply,
            results: RefCell::new(review_results),
            threads: RefCell::new(Vec::new()),
            input: review_input,
            text: review_text,
            thread: review_thread,
            buttons: review_buttons,
        };
        let mut detached_menu = Menu(Some(menu), cleanup.clone());
        shell::menus(menu, &mut chrome, cleanup.clone())?;
        SetMenu(frame.0, Some(menu))?;
        detached_menu.0.take();
        {
            use windows::Win32::UI::Controls::*;
            SendMessageW(
                toolbar,
                TB_BUTTONSTRUCTSIZE,
                Some(WPARAM(std::mem::size_of::<TBBUTTON>())),
                None,
            );
            for &(command, text) in shell::TOOLBAR {
                // A zero instance means an owned double-NUL string list. The
                // control copies it into its own string pool synchronously.
                let text = if command == shell::LIVE && live.is_none() {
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
                    return Err(invalid_text("native toolbar string allocation failed"));
                }
                let button = TBBUTTON {
                    iBitmap: I_IMAGENONE,
                    idCommand: command as i32,
                    fsState: TBSTATE_ENABLED as u8,
                    fsStyle: if command == 0 || command == shell::FLEX_SPACE {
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
                    return Err(invalid_text("native toolbar button allocation failed"));
                }
            }
        }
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
        let (body_reply, body_results) = mpsc::channel();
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
            chrome,
            all_lines: Cell::new(false),
            all_files: Cell::new(false),
            document: RefCell::new(ContinuousDocument::default()),
            body_reply,
            body_results: RefCell::new(body_results),
            source_selection: RefCell::new(None),
            source_drag: RefCell::new(None),
            viewport_anchor: RefCell::new(None),
            header_anchor: RefCell::new(None),
            tree_viewport: Cell::new(None),
            pending_focus: RefCell::new(None),
            status_footprint: RefCell::new(None),
            section_folds: RefCell::new(Vec::new()),
            sections: RefCell::new(Vec::new()),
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
            header_caption: RefCell::new(None),
            render_work: Cell::new(RenderWork::default()),
            folds: RefCell::new(FoldState::default()),
            fold_bounds: RefCell::new(Vec::new()),
            focused_fold: Cell::new(None),
            overview: RefCell::new(Overview::default()),
            anchor: Cell::new(None),
            active_side: Cell::new(true),
            sidebar_dips: Cell::new(None),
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
            live_actions_enabled: Cell::new(false),
            merge_reference,
            merge_chunk,
            merge_preview,
            review,
        });
        let pointer = &*state as *const State as isize;
        SetWindowLongPtrW(frame.0, GWLP_USERDATA, pointer);
        SetWindowLongPtrW(pane, GWLP_USERDATA, pointer);
        let outcome = (|| -> Result<(), String> {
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
            let _ = ShowWindow(frame.0, SW_SHOW);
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
                        if shell::shortcut(&message, state.frame) {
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
                if shell::shortcut(&message, state.frame) {
                    continue;
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
                if let Some(error) = state.error.borrow_mut().take() {
                    return Err(error);
                }
            }
        })();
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
                let (menu, columns) = paints.get();
                paints.set((
                    menu + usize::from(message == WM_NCPAINT),
                    // Control 80 is the native Base / Working copy label.
                    columns + usize::from(message == WM_DRAWITEM && wparam.0 == 80),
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

    struct VisibleHeaderFixture {
        files: Vec<TextFile>,
        identities: Vec<(String, String)>,
        sections: Vec<SectionBounds>,
    }

    fn visible_header_measured_fixture(
        owner: &DocumentOwner,
        width: f32,
        bodies: &[String],
    ) -> windows::core::Result<VisibleHeaderFixture> {
        let paths = [
            "review_sessions.rs",
            "Cargo.lock",
            "cargo.toml",
            "docs/NATIVE-VDIFF.md",
        ];
        let identities: Vec<_> = paths
            .iter()
            .map(|path| ((*path).to_owned(), "default".to_owned()))
            .collect();
        let files: Vec<_> = paths
            .iter()
            .zip(bodies)
            .map(|(path, body)| TextFile {
                path: (*path).to_owned(),
                notice: None,
                old: TextSnapshot::new(body.clone()),
                new: TextSnapshot::new(body.clone()),
                rows: Vec::new(),
            })
            .collect();
        // SAFETY: These windowless DirectWrite objects measure fixture text only.
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = write.CreateTextFormat(
                w!("Consolas"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                w!("en-US"),
            )?;
            let height = |text: &str| -> windows::core::Result<f32> {
                let layout = write.CreateTextLayout(
                    &text.encode_utf16().collect::<Vec<_>>(),
                    &format,
                    width,
                    f32::MAX,
                )?;
                let mut metrics = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut metrics)?;
                Ok(metrics.height)
            };
            let mut top = 0.0;
            let mut sections = Vec::new();
            for (file, identity) in identities.iter().enumerate() {
                let header_bottom = top
                    + height(&format!("File: {} [{}]", identity.0, identity.1))?
                    + diff_layout::TEXT_PADDING * 2.0;
                sections.push(SectionBounds {
                    file,
                    owner: owner.clone(),
                    identity: identity.clone(),
                    top,
                    header_bottom,
                    start: 0,
                });
                top = header_bottom + height(&bodies[file])?;
            }
            Ok(VisibleHeaderFixture {
                files,
                identities,
                sections,
            })
        }
    }

    fn visible_header_bodies() -> Vec<String> {
        [
            "selected source\n",
            "Cargo.lock tail\n",
            "29 unchanged lines (old 1-29, new 1-29) - click or Enter to expand",
            "Loading source body",
        ]
        .map(str::to_owned)
        .into()
    }

    #[test]
    fn visible_header_tracks_measured_headers_bodies_folds_and_notices_both_directions(
    ) -> windows::core::Result<()> {
        let owner = DocumentOwner {
            source: SourceIdentity::WorkingSet,
            binding: 1,
            inventory: 1,
        };
        let VisibleHeaderFixture {
            files,
            identities,
            sections,
        } = visible_header_measured_fixture(&owner, 720.0, &visible_header_bodies())?;
        let selected = Cell::new(0);
        let action = NativeActionOwner {
            source_identity: owner.source.clone(),
            generation: 1,
            binding_revision: owner.binding,
            inventory_revision: owner.inventory,
            file: identities[selected.get()].0.clone(),
            changelist: identities[selected.get()].1.clone(),
            old_content: files[selected.get()].old.text().to_owned(),
            new_content: files[selected.get()].new.text().to_owned(),
        };
        for section in sections.iter().chain(sections.iter().rev()) {
            for top in [section.top, section.header_bottom] {
                let header = FileHeaderPresentation {
                    files: &files,
                    identities: &identities,
                    selected: &selected,
                    all_files: true,
                    sections: &sections,
                    owner: &owner,
                    top,
                };
                assert_eq!(
                    header.text(),
                    format!("{}\nRead-only diff", section.identity.0),
                    "the native fixed header must describe the measured top-visible owner"
                );
                assert_eq!(header.identity(), Some(section.identity.clone()));
                assert_eq!(
                    (
                        selected.get(),
                        &identities[selected.get()].0,
                        &identities[selected.get()].1,
                    ),
                    (0, &action.file, &action.changelist),
                    "display-only scrolling must preserve the explicit selected/action target"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn visible_header_remeasures_delayed_bodies_and_reflow_without_retargeting(
    ) -> windows::core::Result<()> {
        let owner = DocumentOwner {
            source: SourceIdentity::WorkingSet,
            binding: 1,
            inventory: 1,
        };
        let selected = Cell::new(0);
        let mut bodies = visible_header_bodies();
        let VisibleHeaderFixture {
            files,
            identities,
            sections: initial,
        } = visible_header_measured_fixture(&owner, 1200.0, &bodies)?;
        let anchor = ViewportAnchor {
            identity: identities[3].clone(),
            source: None,
            offset: 0.0,
        };
        bodies[1] = "actual delayed source body with wrapped content\n".repeat(bodies.len());
        for width in [1200.0, 720.0] {
            let sections = visible_header_measured_fixture(&owner, width, &bodies)?.sections;
            let section = sections
                .iter()
                .find(|section| section.identity == anchor.identity)
                .expect("the same exact file remains in the measured document");
            assert!(section.top > initial[3].top);
            let header = FileHeaderPresentation {
                files: &files,
                identities: &identities,
                selected: &selected,
                all_files: true,
                sections: &sections,
                owner: &owner,
                top: section.top + anchor.offset,
            };
            assert_eq!(header.text(), "docs/NATIVE-VDIFF.md\nRead-only diff");
            assert_eq!(header.identity(), Some(anchor.identity.clone()));
            assert_eq!(selected.get(), 0);
        }
        Ok(())
    }

    #[test]
    fn file_header_exposes_line_ending_conversion_without_source_noise() {
        let files = vec![TextFile {
            path: "SKILL.md".into(),
            notice: None,
            old: TextSnapshot::new("same\n".into()),
            new: TextSnapshot::new("same\r\n".into()),
            rows: Vec::new(),
        }];
        let owner = DocumentOwner {
            source: SourceIdentity::WorkingSet,
            binding: 1,
            inventory: 1,
        };
        let header = FileHeaderPresentation {
            files: &files,
            identities: &[],
            selected: &Cell::new(0),
            all_files: false,
            sections: &[],
            owner: &owner,
            top: 0.0,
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
    fn visible_header_single_default_retains_selected_file_across_scroll(
    ) -> windows::core::Result<()> {
        let owner = DocumentOwner {
            source: SourceIdentity::WorkingSet,
            binding: 1,
            inventory: 1,
        };
        let VisibleHeaderFixture {
            files,
            identities,
            sections,
        } = visible_header_measured_fixture(&owner, 720.0, &visible_header_bodies())?;
        let selected = Cell::new(0);
        let all_files = Cell::<bool>::default();
        for section in &sections {
            let header = FileHeaderPresentation {
                files: &files,
                identities: &identities,
                selected: &selected,
                all_files: all_files.get(),
                sections: &sections,
                owner: &owner,
                top: section.top,
            };
            assert_eq!(header.text(), "review_sessions.rs\nRead-only diff");
            assert_eq!(header.identity(), Some(identities[0].clone()));
            assert_eq!(selected.get(), 0);
        }
        Ok(())
    }

    #[test]
    fn visible_header_keeps_exact_changelist_and_rejects_old_source_geometry(
    ) -> windows::core::Result<()> {
        let owner = DocumentOwner {
            source: SourceIdentity::WorkingSet,
            binding: 1,
            inventory: 1,
        };
        let VisibleHeaderFixture {
            mut files,
            mut identities,
            mut sections,
        } = visible_header_measured_fixture(&owner, 720.0, &visible_header_bodies())?;
        files[2].path = files[1].path.clone();
        identities[2] = (
            files[2].path.clone(),
            "native-build-prerequisites".to_owned(),
        );
        sections[2].identity = identities[2].clone();
        let selected = Cell::new(0);
        let mut header = FileHeaderPresentation {
            files: &files,
            identities: &identities,
            selected: &selected,
            all_files: true,
            sections: &sections,
            owner: &owner,
            top: sections[2].header_bottom,
        };
        assert_eq!(header.text(), "Cargo.lock\nRead-only diff");
        assert_eq!(header.identity(), Some(identities[2].clone()));
        for changed in [
            DocumentOwner {
                source: SourceIdentity::History {
                    oid: "other-source".to_owned(),
                },
                ..owner.clone()
            },
            DocumentOwner {
                binding: owner.binding + 1,
                ..owner.clone()
            },
            DocumentOwner {
                inventory: owner.inventory + 1,
                ..owner.clone()
            },
        ] {
            assert_eq!(
                FileHeaderPresentation {
                    owner: &changed,
                    ..header
                }
                .text(),
                "Loading file layout\nRead-only diff"
            );
        }
        header.sections = &[];
        assert_eq!(header.text(), "Loading file layout\nRead-only diff");
        assert_eq!(selected.get(), 0);
        Ok(())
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
            let (body_reply, body_results) = mpsc::channel();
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
                chrome: shell::Chrome::default(),
                all_lines: Cell::new(true),
                all_files: Cell::new(false),
                document: RefCell::new(ContinuousDocument::default()),
                body_reply,
                body_results: RefCell::new(body_results),
                source_selection: RefCell::new(None),
                source_drag: RefCell::new(None),
                viewport_anchor: RefCell::new(None),
                header_anchor: RefCell::new(None),
                tree_viewport: Cell::new(None),
                pending_focus: RefCell::new(None),
                status_footprint: RefCell::new(None),
                section_folds: RefCell::new(Vec::new()),
                sections: RefCell::new(Vec::new()),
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
                header_caption: RefCell::new(None),
                render_work: Cell::new(RenderWork::default()),
                folds: RefCell::new(FoldState::default()),
                fold_bounds: RefCell::new(Vec::new()),
                focused_fold: Cell::new(None),
                overview: RefCell::new(Overview::default()),
                anchor: Cell::new(Some((8, true))),
                active_side: Cell::new(true),
                sidebar_dips: Cell::new(Some(250.0)),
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
                live_source_identity: RefCell::new(SourceIdentity::Unspecified),
                live_binding_revision: Cell::new(0),
                live_inventory_revision: Cell::new(0),
                live_generation: Cell::new(0),
                live_active: RefCell::new(None),
                live_identities: RefCell::new(Vec::new()),
                live_loading: Cell::new(false),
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
                live_actions_enabled: Cell::new(false),
                merge_reference: HWND::default(),
                merge_chunk: HWND::default(),
                merge_preview: HWND::default(),
                review: {
                    let (reply, results) = mpsc::channel();
                    ReviewPanel {
                        open: Cell::new(false),
                        owner: RefCell::new(None),
                        in_flight: Cell::new(false),
                        reply,
                        results: RefCell::new(results),
                        threads: RefCell::new(Vec::new()),
                        input: HWND::default(),
                        text: HWND::default(),
                        thread: HWND::default(),
                        buttons: [HWND::default(); 3],
                    }
                },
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
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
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
        state.files.borrow_mut()[3] = changed.clone();
        {
            let mut document = state.document.borrow_mut();
            document.slots[3].body = Some(changed);
            document.versions[3] += 1;
        }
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
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        assert!(
            state.render_work.get().painted_rows > 0,
            "first native paint must draw the measured viewport"
        );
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
            let request = state.document.borrow().request;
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
                assert_eq!(state.document.borrow().request, request);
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

    #[test]
    fn scroll_stability_footer_reserves_native_notice_pending_and_filter_space(
    ) -> windows::core::Result<()> {
        use windows::Win32::UI::Controls::{TVGN_CARET, TVM_GETNEXTITEM};
        let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenReservedStatusStability"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        // Loading replaces the fixture's initial tree inventory and item handles.
        // The filter exercise must start from the current native tree.
        state.tree_viewport.set(None);
        state.resize(state.frame)?;
        state.draw_rows()?;
        let bodies = state.files.borrow().clone();
        let baseline = status_closure_geometry(state)?;
        let request = state.document.borrow().request;
        let presentation = state.presentation.get();
        let work = state.render_work.get();
        let mut geometry = Vec::new();
        for (index, filtered) in [
            (1, true),
            (2, false),
            (3, true),
            (0, false),
            (1, false),
            (3, false),
        ] {
            state.restore_tree_viewport()?;
            let query: Vec<_> = if filtered { "Cargo.lock" } else { "" }
                .encode_utf16()
                .chain([0])
                .collect();
            unsafe {
                SetWindowTextW(state.chrome.search, PCWSTR(query.as_ptr()))?;
            }
            state.rebuild_file_tree()?;
            // This direct setup replaces native items, not a scroll transaction.
            state.tree_viewport.set(None);
            let top = (state.sections.borrow()[index].top * state.dpi_y.get() as f32 / 96.0).ceil()
                as i32;
            state.set_scroll(top)?;
            let pending = status_closure_geometry(state)?;
            let pending_text = state.action_edit_text(state.action_label)?;
            assert!(pending_text.contains("File actions await source confirmation."));
            let adopt = scroll_reset_rca_adopt(state, requests.try_recv().unwrap(), &bodies);
            scroll_reset_rca_queue(state, adopt);
            state.apply_live_adopt()?;
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                panic!("source confirmation requires the existing epoch-bound body reply");
            };
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 1,
                    result: Ok(bodies[index].clone()),
                })
                .unwrap();
            state.apply_file_bodies()?;
            state.draw_rows()?;
            let after = status_closure_geometry(state)?;
            let text = state.action_edit_text(state.action_label)?;
            let caret = unsafe {
                SendMessageW(
                    state.tree,
                    TVM_GETNEXTITEM,
                    Some(WPARAM(TVGN_CARET as usize)),
                    None,
                )
                .0
            };
            let ready = state
                .document
                .borrow()
                .slots
                .iter()
                .filter(|slot| slot.confirmed)
                .count();
            println!("scroll-stability-footer index={index} filtered={filtered} baseline={baseline:?} pending={pending:?} confirmed={after:?} ready={ready} request={request}->{} presentation={presentation}->{} before={work:?} after={:?} text={text:?}",
                state.document.borrow().request, state.presentation.get(), state.render_work.get());
            assert!(
                pending.0 >= pending.1 && after.0 >= after.1,
                "complete pending and confirmed native status text must fit"
            );
            assert!(text.contains("Files: 4/4 ready, 0 loading, 0 failed."));
            assert_eq!(caret, state.tree_items.borrow()[index].0);
            assert_eq!(*state.live_active.borrow(), state.document_identity(index));
            assert_eq!(state.has_action_owner(), bodies[index].notice.is_none());
            assert_eq!(
                (
                    state.document.borrow().request,
                    state.presentation.get(),
                    ready,
                    state.scroll_y.get()
                ),
                (request, presentation, bodies.len(), top)
            );
            geometry.push((
                (pending.0, pending.2, pending.3),
                (after.0, after.2, after.3),
            ));
        }
        let expected = (baseline.0, baseline.2, baseline.3);
        assert!(geometry.iter().all(|(pending, after)| *pending == expected && *after == expected),
            "ordinary file/notice/pending/filter transitions must retain the measured status/pane/tree footprint: {geometry:?}");
        assert_eq!(
            RenderWork {
                painted_rows: work.painted_rows,
                ..state.render_work.get()
            },
            work
        );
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
        unavailable.path = "rust/windows-ui/assets/refresh-muted-light.ico".into();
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
    fn scroll_reset_rca_notice_height_keeps_confirmed_file_measurements(
    ) -> windows::core::Result<()> {
        let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenScrollHeightRca"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let bodies = state.files.borrow().clone();
        let original_work = state.render_work.get();
        let original_request = state.document.borrow().request;
        let original_presentation = state.presentation.get();
        let mut observations = Vec::new();
        for index in [1, 2, 3, 0, 1, 2, 3] {
            let top = (state.sections.borrow()[index].top * state.dpi_y.get() as f32 / 96.0).ceil()
                as i32;
            let before = status_closure_geometry(state)?;
            let work = state.render_work.get();
            let layouts = state.layouts.borrow().clone();
            let cache = state.measured_paint.borrow().clone().unwrap();
            let width = cache.key.width;
            let text = state.visible.lock().unwrap().text.clone();
            state.set_scroll(top)?;
            let adopt = scroll_reset_rca_adopt(state, requests.try_recv().unwrap(), &bodies);
            scroll_reset_rca_queue(state, adopt);
            state.apply_live_adopt()?;
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                panic!("owner confirmation must use the existing body route");
            };
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 1,
                    result: Ok(bodies[index].clone()),
                })
                .unwrap();
            state.apply_file_bodies()?;
            state.draw_rows()?;
            let after = status_closure_geometry(state)?;
            let current = state.render_work.get();
            let paint = state.measured_paint.borrow().clone().unwrap();
            let same_layouts = state.layouts.borrow().len() == layouts.len()
                && state
                    .layouts
                    .borrow()
                    .iter()
                    .zip(layouts.iter())
                    .all(|(new, old)| new.layout.as_raw() == old.layout.as_raw());
            println!("scroll-reset-height index={index} dpi={} width={width}->{} geometry={before:?}->{after:?} request={original_request}->{} presentation={original_presentation}->{} scroll={top}->{} layouts_shared={} native_layouts_same={same_layouts} cache_shared={} document_text_same={} before={work:?} after={current:?}",
                state.dpi_y.get(), paint.key.width, state.document.borrow().request,
                state.presentation.get(), state.scroll_y.get(),
                Rc::ptr_eq(&layouts, &state.layouts.borrow()), Rc::ptr_eq(&cache, &paint),
                state.visible.lock().unwrap().text == text);
            observations.push((
                before,
                after,
                current.layouts - work.layouts,
                current.tokenizations - work.tokenizations,
                same_layouts,
                width,
                paint.key.width,
            ));
        }
        let final_work = state.render_work.get();
        println!("scroll-reset-height aggregate before={original_work:?} after={final_work:?} observations={observations:?}");
        assert_eq!(
            (final_work.layouts, final_work.tokenizations, final_work.token_bytes),
            (original_work.layouts, original_work.tokenizations, original_work.token_bytes),
            "scroll-induced footer height changes must retain native measurements of unchanged-width, unchanged-content files"
        );
        Ok(())
    }

    #[test]
    fn scroll_reset_rca_delayed_fifo_select_keeps_current_document() -> windows::core::Result<()> {
        let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenDelayedSelectRca"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let bodies = state.files.borrow().clone();
        let request = state.document.borrow().request;
        let presentation = state.presentation.get();
        let mut pending = Vec::new();
        for index in [1, 2, 3] {
            let top = (state.sections.borrow()[index].top * state.dpi_y.get() as f32 / 96.0).ceil()
                as i32;
            state.set_scroll(top)?;
            pending.push(scroll_reset_rca_adopt(
                state,
                requests.try_recv().unwrap(),
                &bodies,
            ));
        }
        let generations: Vec<_> = pending.iter().map(|adopt| adopt.adopt.generation).collect();
        for adopt in pending {
            scroll_reset_rca_queue(state, adopt);
        }
        state.apply_live_adopt()?;
        let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap() else {
            panic!("latest owner must require actual content confirmation");
        };
        let confirmation_target = owner.file_identity.clone();
        reply
            .send(FileBodyReply {
                owner,
                content_generation: 1,
                result: Ok(bodies[3].clone()),
            })
            .unwrap();
        state.apply_file_bodies()?;
        let ready = state
            .document
            .borrow()
            .slots
            .iter()
            .filter(|slot| slot.confirmed)
            .count();
        println!("scroll-reset-delayed generations={generations:?} request={request}->{} presentation={presentation}->{} selected={} ready={ready} confirmation={confirmation_target:?} owner={:?}",
            state.document.borrow().request, state.presentation.get(), state.selected.get(),
            state.action_owner());
        assert_eq!(
            (state.document.borrow().request, state.presentation.get(), state.selected.get(), ready,
                confirmation_target, state.action_owner().unwrap().file),
            (request, presentation, 3, bodies.len(), state.document_identity(3).unwrap(),
                bodies[3].path.clone()),
            "producer-FIFO replies delayed behind newer scrolling must retain the document and confirm only the current owner"
        );
        Ok(())
    }

    #[test]
    fn scroll_reset_rca_fractional_sidebar_ack_keeps_current_document() -> windows::core::Result<()>
    {
        use windows::Win32::UI::Controls::{TVGN_CARET, TVM_SELECTITEM};
        let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenFractionalSelectRca"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let bodies = state.files.borrow().clone();
        let pixels_per_dip = state.dpi_y.get() as f32 / 96.0;
        let candidate = state
            .sections
            .borrow()
            .iter()
            .skip(1)
            .find_map(|section| {
                let physical = section.top * pixels_per_dip;
                (physical.fract() > 0.0 && physical.round() < physical)
                    .then_some((section.file, physical))
            })
            .ok_or_else(|| {
                invalid_text("source-derived fixture has no round-down header boundary")
            })?;
        let (index, physical) = candidate;
        let request = state.document.borrow().request;
        let presentation = state.presentation.get();
        let item = state.tree_items.borrow()[index];
        // This synchronous native notification uses the real tree-selection route.
        unsafe {
            SendMessageW(
                state.tree,
                TVM_SELECTITEM,
                Some(WPARAM(TVGN_CARET as usize)),
                Some(LPARAM(item.0)),
            );
        }
        let mut sent = Vec::new();
        for command in requests.try_iter() {
            let adopt = scroll_reset_rca_adopt(state, command, &bodies);
            sent.push((adopt.adopt.generation, adopt.adopt.selected));
            scroll_reset_rca_queue(state, adopt);
        }
        let selected_before_adopt = state.selected.get();
        state.apply_live_adopt()?;
        let ready = state
            .document
            .borrow()
            .slots
            .iter()
            .filter(|slot| slot.confirmed)
            .count();
        println!("scroll-reset-fractional dpi={} target={index} header_px={physical} rounded={} selected_before_adopt={selected_before_adopt} commands={sent:?} request={request}->{} presentation={presentation}->{} selected={} ready={ready} epoch={:?} scroll={}",
            state.dpi_y.get(), physical.round(), state.document.borrow().request,
            state.presentation.get(), state.selected.get(), state.document.borrow().epoch,
            state.scroll_y.get());
        assert_eq!(
            (state.document.borrow().request, state.presentation.get(), ready),
            (request, presentation, bodies.len()),
            "native header selection and its authoritative acknowledgement must retain confirmed continuous bodies"
        );
        Ok(())
    }

    #[test]
    fn status_closure_one_native_row_keeps_notice_independent_geometry() -> windows::core::Result<()>
    {
        use windows::Win32::Graphics::Gdi::*;
        let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenCompactRowRed"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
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

    thread_local! {
        static STATUS_DETAILS_CAPTURE: RefCell<Option<(HWND, Vec<String>)>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn status_details_capture(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code < 0 {
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let message = unsafe { &*(lparam.0 as *const CWPRETSTRUCT) };
        let dialog = message.hwnd;
        let owned = STATUS_DETAILS_CAPTURE.with(|capture| {
            capture.borrow().as_ref().is_some_and(|(frame, _)| {
                unsafe { GetWindow(dialog, GW_OWNER) }.ok() == Some(*frame)
            })
        });
        if message.message == WM_INITDIALOG && owned {
            let text = unsafe { GetDlgItem(Some(dialog), 0xffff) }
                .map(|control| {
                    let mut text = vec![0; unsafe { GetWindowTextLengthW(control) } as usize + 1];
                    let count = unsafe { GetWindowTextW(control, &mut text) } as usize;
                    String::from_utf16_lossy(&text[..count])
                })
                .unwrap_or_else(|error| format!("popup text read failed: {error}"));
            STATUS_DETAILS_CAPTURE.with(|capture| {
                if let Some((_, messages)) = capture.borrow_mut().as_mut() {
                    messages.push(text);
                }
            });
            // Close only this fixture's initialized native dialog. Hidden
            // owners need not activate, so an activation hook cannot prove this.
            unsafe {
                let _ = ShowWindow(dialog, SW_HIDE);
                if let Err(error) = PostMessageW(Some(dialog), WM_CLOSE, WPARAM(0), LPARAM(0)) {
                    STATUS_DETAILS_CAPTURE.with(|capture| {
                        if let Some((_, messages)) = capture.borrow_mut().as_mut() {
                            messages.push(format!("popup close failed: {error}"));
                        }
                    });
                }
            }
        }
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    #[test]
    fn status_closure_click_and_f8_open_complete_native_details() -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenStatusDetails"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state
            .live_source_error
            .replace(Some("provider refused β.txt".into()));
        state
            .action_status_message
            .replace(Some("Action refused: source changed.".into()));
        state.pending_focus.replace(state.document_identity(0));
        state.publish_command_state()?;
        state.resize(state.frame)?;
        let expected = "Source error: provider refused β.txt\nAction refused: source changed.\nFiles: 2/2 ready, 0 loading, 0 failed. File actions await source confirmation.";
        let caption = state.action_edit_text(state.action_label)?;
        assert_eq!(caption.rsplit_once('\n').unwrap().0, expected);
        let expected = caption.as_str();
        let geometry = status_closure_geometry(state)?;
        STATUS_DETAILS_CAPTURE.with(|capture| capture.replace(Some((state.frame, Vec::new()))));
        let hook = unsafe {
            SetWindowsHookExW(
                WH_CALLWNDPROCRET,
                Some(status_details_capture),
                None,
                GetCurrentThreadId(),
            )?
        };
        unsafe {
            SendMessageW(
                state.action_label,
                WM_LBUTTONDOWN,
                Some(WPARAM(MK_LBUTTON.0 as usize)),
                Some(LPARAM(0)),
            );
            SendMessageW(
                state.action_label,
                WM_LBUTTONUP,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            );
            let key = MSG {
                hwnd: state.action_label,
                message: WM_KEYDOWN,
                wParam: WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_F8.0 as usize),
                ..Default::default()
            };
            assert!(shell::shortcut(&key, state.frame));
            UnhookWindowsHookEx(hook)?;
        }
        let (_, messages) = STATUS_DETAILS_CAPTURE
            .with(|capture| capture.take())
            .unwrap();
        assert_eq!(
            messages,
            [expected, expected],
            "click and keyboard each expose the complete current native dialog text"
        );
        assert_eq!(status_closure_geometry(state)?, geometry);
        assert!(shell::MENUS
            .iter()
            .flat_map(|(_, items)| *items)
            .any(|(command, title)| *command == STATUS_DETAILS_COMMAND
                && *title == "&Status details\tF8"));
        Ok(())
    }

    fn status_closure_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
        let mut fixture = loading_follow_fixture(name)?;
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
            for &(command, label) in shell::TOOLBAR {
                let label: Vec<_> = label.encode_utf16().chain([0, 0]).collect();
                let string = SendMessageW(
                    state.toolbar,
                    TB_ADDSTRINGW,
                    Some(WPARAM(0)),
                    Some(LPARAM(label.as_ptr() as isize)),
                )
                .0;
                let button = TBBUTTON {
                    iBitmap: I_IMAGENONE,
                    idCommand: command as i32,
                    fsState: TBSTATE_ENABLED as u8,
                    fsStyle: if command == 0 || command == shell::FLEX_SPACE {
                        BTNS_SEP as u8
                    } else {
                        (BTNS_SHOWTEXT | BTNS_AUTOSIZE) as u8
                    },
                    iString: string,
                    ..Default::default()
                };
                assert_ne!(
                    SendMessageW(
                        state.toolbar,
                        TB_ADDBUTTONSW,
                        Some(WPARAM(1)),
                        Some(LPARAM(&button as *const TBBUTTON as isize))
                    )
                    .0,
                    0
                );
            }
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
        let capture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/shared-core/diff-one.capture.json"
        ))
        .unwrap();
        let mut record = capture["data"][1].clone();
        let object = record.as_object_mut().unwrap();
        for key in ["oldContent", "newContent", "orig", "changed"] {
            object.remove(key);
        }
        object.insert("path".into(), file.path.clone().into());
        let source = include_str!("../../../docs/NATIVE-VDIFF.md");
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
    fn status_closure_repeated_notice_select_preserves_confirmed_document(
    ) -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenNoticeSelectClosure"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let bodies = state.files.borrow().clone();
        for (step, kind) in [0, 1, 2, 3, 0, 1].into_iter().enumerate() {
            let index = if step % 2 == 0 { 1 } else { 0 };
            let top = state.sections.borrow()[index].top.ceil() as i32;
            state.set_scroll(top)?;
            state.draw_rows()?;
            let before = status_closure_geometry(state)?;
            let request = state.document.borrow().request;
            let presentation = state.presentation.get();
            let layout = state.layouts.borrow()[0].layout.clone();
            let text = state.visible.lock().unwrap().text.as_ptr();
            let items = state.tree_items.borrow().clone();
            let SourceLiveCommand::Select {
                index: selected,
                generation,
                file_identity,
                source_identity,
                binding_revision,
                inventory_revision,
            } = requests.try_recv().unwrap()
            else {
                panic!("visible transition must dispatch Select");
            };
            assert_eq!(selected, index);
            let descriptor = status_closure_descriptor(&bodies[index], kind);
            let descriptors = bodies
                .iter()
                .enumerate()
                .map(|(slot, file)| {
                    if slot == index {
                        descriptor.clone()
                    } else {
                        status_closure_descriptor(file, 1)
                    }
                })
                .collect();
            let Some(LiveBridge::Sources(runtime)) = state.live.as_ref() else {
                panic!("source runtime");
            };
            runtime
                .pending
                .lock()
                .unwrap()
                .push_back(SourceViewerAdopt {
                    actions_enabled: true,
                    navigation_row: None,
                    merge_files: Vec::new(),
                    adopt: ViewerAdopt {
                        generation,
                        loading: false,
                        error: None,
                        files: descriptors,
                        selected,
                        destination_line: None,
                        navigation_command_id: None,
                        active_file_identity: file_identity.clone(),
                        file_identities: state.live_identities.borrow().clone(),
                    },
                    sources: Vec::new(),
                    source_identity,
                    bound_oid: None,
                    pending_oid: None,
                    binding_revision,
                    inventory_revision,
                });
            state.apply_live_adopt()?;
            let after = status_closure_geometry(state)?;
            println!("status-closure-select step={step} kind={kind} before={before:?} after={after:?} request={request}->{} presentation={presentation}->{} scroll={top}->{}",
                state.document.borrow().request, state.presentation.get(), state.scroll_y.get());
            assert_eq!(
                (state.document.borrow().request, state.presentation.get(), after, state.scroll_y.get()),
                (request, presentation, before, top),
                "notice-bearing Select is an owner acknowledgement, not a document or viewport replacement"
            );
            assert_eq!(state.layouts.borrow()[0].layout.as_raw(), layout.as_raw());
            assert_eq!(state.visible.lock().unwrap().text.as_ptr(), text);
            assert_eq!(*state.tree_items.borrow(), items);
            assert_eq!(state.action_owner(), None);
            assert_eq!(state.live_active.borrow().as_ref(), file_identity.as_ref());
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                panic!("descriptor cannot authorize actions without content-epoch confirmation");
            };
            assert_eq!(owner.file_identity, file_identity.unwrap());
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 1,
                    result: Ok(bodies[index].clone()),
                })
                .unwrap();
            state.apply_file_bodies()?;
            state.draw_rows()?;
            assert_eq!(state.action_owner().unwrap().file, bodies[index].path);
            assert_eq!(state.document.borrow().request, request);
            assert_eq!(state.presentation.get(), presentation);
            assert_eq!(state.scroll_y.get(), top);
            assert_eq!(state.layouts.borrow()[0].layout.as_raw(), layout.as_raw());
            state.select_all()?;
            let selection = state.source_selection.borrow().clone().unwrap();
            assert_eq!(
                state.copy_source_selection(&selection).unwrap(),
                bodies[index].new.text()
            );
        }
        Ok(())
    }

    #[test]
    fn status_closure_compact_status_restores_and_fits_native_geometry() -> windows::core::Result<()>
    {
        let mut fixture = status_closure_fixture(w!("SodaHiddenStatusGeometryClosure"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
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
                text.contains("2/2 ready")
                    && text.contains("await source confirmation")
                    && text.contains("outside the sidebar filter: a.txt")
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
        state.all_files.set(false);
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
    fn status_closure_native_static_paints_counts_pending_and_filtered_owner(
    ) -> windows::core::Result<()> {
        use windows::Win32::Graphics::Gdi::*;
        let mut fixture = status_closure_fixture(w!("SodaHiddenStatusNativePaintClosure"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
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
            text.contains("2/2 ready")
                && text.contains("await source confirmation")
                && text.contains("outside the sidebar filter: a.txt")
        );
        Ok(())
    }

    fn loading_follow_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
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
                &mut state.chrome.heading,
                &mut state.chrome.count,
                &mut state.chrome.header,
                &mut state.chrome.source,
                &mut state.chrome.columns,
                &mut state.chrome.source_caption,
                &mut state.chrome.note,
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

    fn loading_follow_runtime(state: &mut State) -> Receiver<SourceLiveCommand> {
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
    struct LoadingFollowMemory {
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

    fn loading_follow_memory() -> windows::core::Result<LoadingFollowMemory> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(
                process: windows::Win32::Foundation::HANDLE,
                counters: *mut LoadingFollowMemory,
                size: u32,
            ) -> windows::core::BOOL;
        }
        let mut memory = LoadingFollowMemory {
            size: std::mem::size_of::<LoadingFollowMemory>() as u32,
            ..Default::default()
        };
        // SAFETY: PROCESS_MEMORY_COUNTERS_EX has its documented ABI and exact cb size.
        unsafe {
            K32GetProcessMemoryInfo(
                windows::Win32::System::Threading::GetCurrentProcess(),
                &mut memory,
                std::mem::size_of::<LoadingFollowMemory>() as u32,
            )
            .ok()?;
        }
        Ok(memory)
    }

    #[test]
    fn loading_follow_progressive_bodies_measure_each_source_once() -> windows::core::Result<()> {
        let mut fixture = loading_follow_fixture(w!("SodaHiddenProgressiveWork"))?;
        let state = &mut fixture.state;
        cached_scroll_source_workload(state);
        let mut files = state.files.borrow().clone();
        for (path, source) in [
            (
                "rust/src/review_native_session.rs",
                include_str!("../../src/review_native_session.rs"),
            ),
            (
                "rust/windows-ui/src/diff_layout.rs",
                include_str!("diff_layout.rs"),
            ),
        ] {
            let mut file = files[0].clone();
            file.path = path.into();
            file.old = TextSnapshot::new(source.into());
            file.new = file.old.clone();
            let mut offset = 0;
            file.rows = source
                .split_inclusive('\n')
                .enumerate()
                .map(|(index, text)| {
                    let line = soda_ui_contract::SourceLine {
                        number: index + 1,
                        start: Utf8Offset(offset),
                        end: Utf8Offset(offset + text.len()),
                    };
                    offset += text.len();
                    soda_ui_contract::DisplayRow {
                        kind: RowKind::Context,
                        old: Some(line),
                        new: Some(line),
                    }
                })
                .collect();
            files.push(file);
        }
        *state.files.borrow_mut() = files.clone();
        let requests = loading_follow_runtime(state);
        state.begin_document()?;
        state.rebuild_file_tree()?;
        state.render_work.set(RenderWork::default());
        state.schedule_file_body()?;
        let memory = loading_follow_memory()?;
        let started = std::time::Instant::now();
        let mut first_layouts = Vec::new();
        let mut preserved = Vec::new();
        for (index, file) in files.iter().enumerate() {
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                return Err(invalid_text(
                    "progressive fixture expected the existing body request",
                ));
            };
            assert_eq!(owner.file_identity.0, file.path);
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 1,
                    result: Ok(file.clone()),
                })
                .unwrap();
            state.apply_file_bodies()?;
            state.draw_rows()?;
            let current: Vec<_> = state
                .layouts
                .borrow()
                .iter()
                .filter(|run| run.file == 0)
                .map(|run| run.layout.as_raw() as usize)
                .collect();
            if index == 0 {
                first_layouts = current;
            } else {
                preserved.push(current == first_layouts);
            }
            let work = state.render_work.get();
            let memory = loading_follow_memory()?;
            println!("loading-follow-arrival index={index} work={work:?} private_bytes={} working_bytes={}", memory.private, memory.working);
        }
        let after = loading_follow_memory()?;
        let work = state.render_work.get();
        let source_bytes: usize = files
            .iter()
            .map(|file| file.old.text().len() + file.new.text().len())
            .sum();
        println!(
            "loading-follow-workload files={} logical_rows={} runs={} document_bytes={} source_bytes={source_bytes} elapsed_us={} viewport_px=640x200 dpi=120 mode=all-files/split/all-lines work={work:?} preserved={preserved:?} private_before={} private_after={} working_before={} working_after={}",
            files.len(), files.iter().map(|file| file.rows.len()).sum::<usize>(),
            state.layouts.borrow().len(), state.visible.lock().unwrap().text.len(),
            started.elapsed().as_micros(), memory.private, after.private, memory.working, after.working,
        );
        assert_eq!(
            (work.tokenizations, work.token_bytes, preserved),
            (files.len() * 2, source_bytes, vec![true; files.len() - 1]),
            "progressive arrivals must retain unchanged native file layouts and tokenize each new body once"
        );
        Ok(())
    }

    fn loading_follow_load_current(
        state: &State,
        requests: &Receiver<SourceLiveCommand>,
    ) -> windows::core::Result<()> {
        state.all_files.set(true);
        state.begin_document()?;
        state.rebuild_file_tree()?;
        state.schedule_file_body()?;
        let files = state.files.borrow().clone();
        for file in files {
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                return Err(invalid_text(
                    "hidden fixture expected an exact file body request",
                ));
            };
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 1,
                    result: Ok(file),
                })
                .unwrap();
            state.apply_file_bodies()?;
            state.draw_rows()?;
        }
        Ok(())
    }

    fn loading_follow_ack(
        state: &State,
        requests: &Receiver<SourceLiveCommand>,
    ) -> windows::core::Result<()> {
        let SourceLiveCommand::Select {
            index,
            generation,
            file_identity,
            source_identity,
            binding_revision,
            inventory_revision,
        } = requests.try_recv().unwrap()
        else {
            return Err(invalid_text(
                "visible ownership must use the existing authoritative Select",
            ));
        };
        let file = state.document.borrow().slots[index].body.clone().unwrap();
        let mut files = state.files.borrow().clone();
        files[index] = file.clone();
        let adopt = SourceViewerAdopt {
            actions_enabled: true,
            navigation_row: None,
            merge_files: Vec::new(),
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
        };
        let Some(LiveBridge::Sources(runtime)) = state.live.as_ref() else {
            return Err(invalid_text("source fixture lost its runtime"));
        };
        runtime.pending.lock().unwrap().push_back(adopt);
        state.apply_live_adopt()?;
        let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap() else {
            return Err(invalid_text(
                "selected owner requires existing content-epoch confirmation",
            ));
        };
        assert_eq!(owner.file_identity, state.document_identity(index).unwrap());
        reply
            .send(FileBodyReply {
                owner,
                content_generation: 1,
                result: Ok(file),
            })
            .unwrap();
        state.apply_file_bodies()?;
        Ok(())
    }

    #[test]
    fn loading_follow_visible_owner_selects_exact_sidebar_and_actor_target(
    ) -> windows::core::Result<()> {
        let mut fixture = loading_follow_fixture(w!("SodaHiddenVisibleOwner"))?;
        let state = &mut fixture.state;
        for file in state.files.borrow_mut().iter_mut() {
            file.path = "same.rs".into();
        }
        let requests = loading_follow_runtime(state);
        *state.live_identities.borrow_mut() = vec![
            ("same.rs".into(), "left".into()),
            ("same.rs".into(), "right".into()),
        ];
        state
            .live_active
            .replace(Some(("same.rs".into(), "left".into())));
        loading_follow_load_current(state, &requests)?;
        let layout = state.layouts.borrow()[0].layout.clone();
        let snapshot = state.visible.lock().unwrap();
        let text = snapshot.text.as_ptr();
        let rows = snapshot.rows.as_ptr();
        drop(snapshot);
        let work = state.render_work.get();
        for index in [1, 0] {
            let position = state.sections.borrow()[index].top.ceil() as i32;
            state.set_scroll(position)?;
            state.draw_rows()?;
            println!(
                "loading-follow-owner expected={index} selected={} active={:?} pending={:?}",
                state.selected.get(),
                state.live_active.borrow(),
                state.pending_focus.borrow()
            );
            assert_eq!(
                (state.selected.get(), state.action_owner().map(|owner| owner.changelist)),
                (index, None),
                "visible exact file+CL becomes selected while stale actions wait for authoritative adoption"
            );
            loading_follow_ack(state, &requests)?;
            state.draw_rows()?;
            let owner = state.action_owner().unwrap();
            assert_eq!(
                (owner.file, owner.changelist),
                state.document_identity(index).unwrap()
            );
            assert_eq!(state.scroll_y.get(), position);
            assert_eq!(state.layouts.borrow()[0].layout.as_raw(), layout.as_raw());
            let snapshot = state.visible.lock().unwrap();
            assert_eq!(
                (snapshot.text.as_ptr(), snapshot.rows.as_ptr()),
                (text, rows)
            );
            drop(snapshot);
            assert_eq!(
                RenderWork {
                    painted_rows: work.painted_rows,
                    ..state.render_work.get()
                },
                work
            );
            // SAFETY: The caret query is confined to this invisible fixture's real tree.
            let caret = unsafe {
                SendMessageW(
                    state.tree,
                    windows::Win32::UI::Controls::TVM_GETNEXTITEM,
                    Some(WPARAM(windows::Win32::UI::Controls::TVGN_CARET as usize)),
                    None,
                )
            };
            assert_eq!(caret.0, state.tree_items.borrow()[index].0);
        }
        Ok(())
    }

    #[test]
    fn loading_follow_change_buttons_and_keyboard_use_the_visible_viewport(
    ) -> windows::core::Result<()> {
        let fixture = loading_follow_fixture(w!("SodaHiddenVisibleChanges"))?;
        let state = &fixture.state;
        for (file, rows) in state.files.borrow_mut().iter_mut().zip([[5, 35], [9, 49]]) {
            for row in rows {
                file.rows[row].kind = RowKind::Insert;
            }
        }
        state.set_file_scope(true)?;
        state.draw_rows()?;
        let top = |file, row| {
            state
                .visible
                .lock()
                .unwrap()
                .rows
                .iter()
                .find(|position| position.file == file && position.row_index == row)
                .map(|position| position.top.floor() as i32)
                .unwrap()
        };
        state.set_scroll(top(1, 20))?;
        state.draw_rows()?;
        let expected = top(1, 49);
        // SAFETY: This is the actual toolbar WM_COMMAND route on the owned hidden frame.
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(NEXT_CHANGE_COMMAND)),
                Some(LPARAM(state.toolbar.0 as isize)),
            );
        }
        assert_eq!(
            (state.selected.get(), state.scroll_y.get()), (1, expected),
            "next must dispatch to the immediate changed section of the visible file, not the stale clicked file"
        );
        assert_eq!(state.error.borrow().as_ref(), None);
        state.set_scroll(top(1, 20))?;
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(PREVIOUS_CHANGE_COMMAND)),
                Some(LPARAM(state.toolbar.0 as isize)),
            );
        }
        assert_eq!((state.selected.get(), state.scroll_y.get()), (1, top(1, 9)));
        let message = MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_F7.0 as usize),
            ..Default::default()
        };
        // SAFETY: The shortcut receives a local MSG, not physical keyboard input or focus.
        assert!(unsafe { shell::shortcut(&message, state.frame) });
        assert_eq!(state.scroll_y.get(), expected);
        assert_eq!(state.change_destinations()?, (Some(9), None));
        let before = state.render_work.get();
        state.split.set(false);
        state.all_lines.set(false);
        state.replace_presentation()?;
        state.draw_rows()?;
        state.set_scroll(top(1, 9) + 1)?;
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(NEXT_CHANGE_COMMAND)),
                Some(LPARAM(state.toolbar.0 as isize)),
            );
        }
        assert_eq!(
            (state.selected.get(), state.scroll_y.get()),
            (1, top(1, 49))
        );
        assert_eq!(
            state.render_work.get().navigation_scans,
            before.navigation_scans
        );
        Ok(())
    }

    #[test]
    fn loading_follow_content_epoch_change_requires_a_fresh_source() -> windows::core::Result<()> {
        let mut fixture = loading_follow_fixture(w!("SodaHiddenFollowEpoch"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        let request = state.document.borrow().request;
        state.pending_focus.replace(state.document_identity(0));
        state.schedule_file_body()?;
        let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap() else {
            return Err(invalid_text(
                "epoch test requires the existing exact body command",
            ));
        };
        reply
            .send(FileBodyReply {
                owner,
                content_generation: 2,
                result: Err("source changed during selection".into()),
            })
            .unwrap();
        state.apply_file_bodies()?;
        state.draw_rows()?;
        assert_eq!(
            state.live_source_error.borrow().as_deref(),
            Some("Source content changed. Refresh the source before using file actions.")
        );
        assert_eq!(state.document.borrow().request, request + 1);
        assert!(state.action_edit_text(state.action_label)?.starts_with(
            "Source error: Source content changed. Refresh the source before using file actions."
        ));
        Ok(())
    }

    #[test]
    fn loading_follow_aggregate_status_distinguishes_loaded_notices_and_errors(
    ) -> windows::core::Result<()> {
        let mut fixture = loading_follow_fixture(w!("SodaHiddenAggregateBodies"))?;
        let state = &mut fixture.state;
        let template = state.files.borrow()[0].clone();
        let mut files = vec![template; 4];
        for (index, file) in files.iter_mut().enumerate() {
            file.path = format!("body-{index}.rs");
        }
        files[0].old = TextSnapshot::new(String::new());
        files[0].new = TextSnapshot::new(String::new());
        files[0].rows.clear();
        files[1].notice = Some("Binary file: source text is unavailable.".into());
        *state.files.borrow_mut() = files.clone();
        let requests = loading_follow_runtime(state);
        state.all_files.set(true);
        state.begin_document()?;
        state.schedule_file_body()?;
        for (index, file) in files.into_iter().enumerate() {
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                return Err(invalid_text(
                    "aggregate status requires sequential source body replies",
                ));
            };
            let result = if index == 2 {
                Err("provider refused body-2.rs".into())
            } else {
                Ok(file)
            };
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 1,
                    result,
                })
                .unwrap();
            state.apply_file_bodies()?;
            state.draw_rows()?;
            let expected = [(1, 3, 0), (2, 2, 0), (2, 1, 1), (3, 0, 1)][index];
            assert!(state
                .action_edit_text(state.action_label)?
                .contains(&format!(
                    "Files: {}/4 ready, {} loading, {} failed.",
                    expected.0, expected.1, expected.2
                )));
        }
        let snapshot = state.visible.lock().unwrap();
        assert!(snapshot
            .text
            .contains("Binary file: source text is unavailable."));
        assert!(snapshot
            .text
            .contains("Source error: provider refused body-2.rs"));
        assert_eq!(
            state.document.borrow().slots[0]
                .body
                .as_ref()
                .unwrap()
                .new
                .text(),
            ""
        );
        Ok(())
    }

    #[test]
    fn loading_follow_fold_reuse_keeps_complete_native_line_boundaries() -> windows::core::Result<()>
    {
        let mut fixture = loading_follow_fixture(w!("SodaHiddenCachedFileLines"))?;
        let state = &mut fixture.state;
        let label = format!(
            "{}\r\n",
            "\t\u{6f22}\u{5b57}\u{1f600} wrapped source across measured columns. ".repeat(3)
        );
        for file in state.files.borrow_mut().iter_mut() {
            file.old = TextSnapshot::new(label.repeat(file.rows.len()));
            file.new = file.old.clone();
            for (index, row) in file.rows.iter_mut().enumerate() {
                for span in [&mut row.old, &mut row.new].into_iter().flatten() {
                    span.start = Utf8Offset(index * label.len());
                    span.end = Utf8Offset((index + 1) * label.len());
                }
            }
            file.rows[39].kind = RowKind::Insert;
        }
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        for split in [true, false] {
            state.split.set(split);
            state.all_lines.set(false);
            state.replace_presentation()?;
            state.draw_rows()?;
            let retained: Vec<_> = state
                .layouts
                .borrow()
                .iter()
                .filter(|run| run.file == 1)
                .map(|run| run.layout.clone())
                .collect();
            let before = state.render_work.get();
            println!(
                "loading-follow-fold split={split} folds={:?} before={before:?}",
                state
                    .fold_bounds
                    .borrow()
                    .iter()
                    .map(|fold| (fold.file, fold.range.clone()))
                    .collect::<Vec<_>>()
            );
            state.expand_fold(0)?;
            state.draw_rows()?;
            let current: Vec<_> = state
                .layouts
                .borrow()
                .iter()
                .filter(|run| run.file == 1)
                .map(|run| run.layout.clone())
                .collect();
            assert_eq!(
                current.iter().map(Interface::as_raw).collect::<Vec<_>>(),
                retained.iter().map(Interface::as_raw).collect::<Vec<_>>()
            );
            println!(
                "loading-follow-fold after={:?} expanded={:?}",
                state.render_work.get(),
                state
                    .section_folds
                    .borrow()
                    .iter()
                    .map(|fold| fold.expanded.clone())
                    .collect::<Vec<_>>()
            );
            assert!(state.render_work.get().layouts > before.layouts);
            let snapshot = state.visible.lock().unwrap();
            let layouts = state.layouts.borrow();
            let bodies: Vec<_> = layouts
                .iter()
                .map(|run| TextSnapshot::new(run.text.text()[run.body..].to_owned()))
                .collect();
            let runs: Vec<_> = layouts
                .iter()
                .zip(&bodies)
                .map(|(run, body)| (run.start + run.body, &run.layout, body))
                .collect();
            assert_eq!(
                snapshot.lines.to_vec(),
                native_line_boundaries(&snapshot.text, &runs)?
            );
            assert!(snapshot.lines.len() > snapshot.rows.len() + 1);
            drop(snapshot);
            state.section_folds.borrow_mut().clear();
        }
        Ok(())
    }

    #[test]
    fn loading_follow_sidebar_visibility_and_buttons_survive_source_adoption(
    ) -> windows::core::Result<()> {
        let mut fixture = loading_follow_fixture(w!("SodaHiddenSidebarFollow"))?;
        let state = &mut fixture.state;
        let template = state.files.borrow()[0].clone();
        *state.files.borrow_mut() = (0..24)
            .map(|index| {
                let mut file = template.clone();
                file.path = format!("file-{index:02}.rs");
                file.rows[9].kind = RowKind::Insert;
                file.rows[49].kind = RowKind::Insert;
                file
            })
            .collect();
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        let items = state.tree_items.borrow().clone();
        state.capture_tree_viewport()?;
        let before = state.tree_viewport.get().unwrap();
        state.select_sidebar_owner(1)?;
        state.capture_tree_viewport()?;
        let after = state.tree_viewport.get().unwrap();
        assert_eq!(
            (after.first.0, after.horizontal, after.top),
            (before.first.0, before.horizontal, before.top)
        );
        let position = |file, row| {
            state
                .visible
                .lock()
                .unwrap()
                .rows
                .iter()
                .find(|position| position.file == file && position.row_index == row)
                .unwrap()
                .top
                .floor() as i32
        };
        state.set_scroll(position(23, 20))?;
        state.draw_rows()?;
        loading_follow_ack(state, &requests)?;
        state.draw_rows()?;
        let rect = state.tree_item_rect(items[23])?;
        let mut client = RECT::default();
        // SAFETY: All queries and commands target this hidden fixture's native controls.
        unsafe {
            GetClientRect(state.tree, &mut client)?;
        }
        assert!(rect.top >= client.top && rect.bottom <= client.bottom);
        assert_eq!(*state.tree_items.borrow(), items);
        state.capture_tree_viewport()?;
        let before = state.tree_viewport.get().unwrap();
        unsafe {
            SendMessageW(
                state.tree,
                windows::Win32::UI::Controls::TVM_SELECTITEM,
                Some(WPARAM(windows::Win32::UI::Controls::TVGN_CARET as usize)),
                Some(LPARAM(items[22].0)),
            );
        }
        loading_follow_ack(state, &requests)?;
        state.draw_rows()?;
        state.capture_tree_viewport()?;
        let after = state.tree_viewport.get().unwrap();
        assert_eq!(
            (after.first.0, after.horizontal, after.top),
            (before.first.0, before.horizontal, before.top)
        );
        assert_eq!(
            (state.selected.get(), state.action_owner().unwrap().file),
            (22, "file-22.rs".into())
        );
        state.set_scroll(position(22, 20))?;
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
        assert_eq!(
            (
                enabled(PREVIOUS_CHANGE_COMMAND),
                enabled(NEXT_CHANGE_COMMAND)
            ),
            (true, true)
        );
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(NEXT_CHANGE_COMMAND)),
                Some(LPARAM(state.toolbar.0 as isize)),
            );
        }
        assert_eq!(
            (state.scroll_y.get(), state.selected.get()),
            (position(22, 49), 22)
        );
        assert_eq!(
            (
                enabled(PREVIOUS_CHANGE_COMMAND),
                enabled(NEXT_CHANGE_COMMAND)
            ),
            (true, true)
        );
        assert_eq!(state.error.borrow().as_ref(), None);
        Ok(())
    }

    #[test]
    fn loading_follow_retained_native_layouts_share_one_current_cache() -> windows::core::Result<()>
    {
        let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenRetainedNativeOwners"))?;
        let state = &fixture.state;
        cached_scroll_source_workload(state);
        let before_work = state.render_work.get();
        let before = loading_follow_memory()?;
        state.draw_rows()?;
        let full = loading_follow_memory()?;
        let mut paint =
            Rc::try_unwrap(state.measured_paint.replace(None).unwrap()).map_err(|_| {
                invalid_text("retained native measurement cache has an unexpected owner")
            })?;
        assert!(Rc::ptr_eq(&state.layouts.borrow(), &paint.layouts));
        let source_layouts = paint.layouts.len();
        let text_pointer = state.visible.lock().unwrap().text.as_ptr();
        state.layouts.replace(Rc::default());
        paint.layouts = Rc::default();
        let after_sources = loading_follow_memory()?;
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
        let after_gutters = loading_follow_memory()?;
        let created = state.render_work.get().layouts - before_work.layouts;
        assert!(source_layouts > 0 && gutters > 0 && source_layouts + gutters <= created);
        assert_eq!(state.visible.lock().unwrap().text.as_ptr(), text_pointer);
        println!("loading-follow-retained source_layouts={source_layouts} gutter_layouts={gutters} created_layouts={created} private_before={} private_full={} private_after_source_layout_release={} private_after_gutter_release={} document_bytes={}",
            before.private, full.private, after_sources.private, after_gutters.private,
            state.visible.lock().unwrap().text.len());
        Ok(())
    }

    #[test]
    fn loading_follow_same_epoch_refresh_publishes_reconfirmed_source() -> windows::core::Result<()>
    {
        let mut fixture = loading_follow_fixture(w!("SodaHiddenReconfirmedBodies"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        let body = state.document.borrow().slots[0].body.clone().unwrap();
        let work = state.render_work.get();
        let text = state.visible.lock().unwrap().text.clone();
        state.begin_document()?;
        state.replace_presentation()?;
        state.draw_rows()?;
        assert_eq!(state.visible.lock().unwrap().text, text);
        state.schedule_file_body()?;
        let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap() else {
            return Err(invalid_text(
                "refresh requires current source-content proof",
            ));
        };
        reply
            .send(FileBodyReply {
                owner,
                content_generation: 1,
                result: Ok(body),
            })
            .unwrap();
        state.apply_file_bodies()?;
        state.draw_rows()?;
        assert_eq!(state.render_work.get().documents, work.documents + 1);
        assert!(state.visible.lock().unwrap().text.contains("line"));
        assert!(state
            .action_edit_text(state.action_label)?
            .contains("Files: 2/2 ready, 0 loading, 0 failed."));
        Ok(())
    }

    #[test]
    fn refresh_keeps_visible_source_and_scroll_while_reconfirming_bodies(
    ) -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenRefreshViewport"))?;
        let state = &mut fixture.state;
        cached_scroll_source_workload(state);
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        let bodies = state.files.borrow().clone();
        let position = state.sections.borrow()[1].top.ceil() as i32 / 2;
        state.set_scroll(position)?;
        state.draw_rows()?;
        let before_text = state.visible.lock().unwrap().text.clone();
        let before_scroll = state.scroll_y.get();
        let before_owner = state.document_identity(state.selected.get());
        let key = MSG {
            hwnd: state.pane,
            message: WM_KEYDOWN,
            wParam: WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_F5.0 as usize),
            ..Default::default()
        };
        if !unsafe { shell::shortcut(&key, state.frame) }
            || !matches!(requests.try_recv(), Ok(SourceLiveCommand::Refresh))
        {
            return Err(invalid_text(
                "refresh fixture did not reach the native F5 command",
            ));
        }
        let selected = state.selected.get();
        let adopt = scroll_reset_rca_adopt(
            state,
            SourceLiveCommand::Select {
                index: selected,
                generation: state.live_generation.get() + 1,
                file_identity: state.document_identity(selected),
                source_identity: state.live_source_identity.borrow().clone(),
                binding_revision: state.live_binding_revision.get(),
                inventory_revision: state.live_inventory_revision.get(),
            },
            &bodies,
        );
        scroll_reset_rca_queue(state, adopt);
        state.apply_live_adopt()?;
        state.draw_rows()?;
        let queued: Vec<_> = requests
            .try_iter()
            .map(|command| match command {
                SourceLiveCommand::Select { index, .. } => format!("Select({index})"),
                SourceLiveCommand::LoadFileBody { owner, .. } => {
                    format!(
                        "LoadFileBody({}, request={})",
                        owner.file_identity.0, owner.document_request
                    )
                }
                _ => "other command".to_owned(),
            })
            .collect();
        let after = state.visible.lock().unwrap();
        println!(
            "refresh-viewport before_bytes={} after_bytes={} scroll={}->{} selected={} queued={queued:?} status={:?}",
            before_text.len(), after.text.len(), before_scroll, state.scroll_y.get(),
            state.selected.get(), state.action_edit_text(state.action_label)?,
        );
        assert!(
            after.text == before_text
                && state.scroll_y.get() == before_scroll
                && state.document_identity(state.selected.get()) == before_owner,
            "F5 must retain the displayed source and viewport while its unchanged inventory is revalidated"
        );
        Ok(())
    }

    #[test]
    fn refresh_inventory_revision_keeps_preview_until_each_current_body_arrives(
    ) -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenRefreshInventory"))?;
        let state = &mut fixture.state;
        cached_scroll_source_workload(state);
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let top = (state.sections.borrow()[1].top * state.dpi_y.get() as f32 / 96.0).ceil() as i32;
        state.set_scroll(top + state.page_height.get() / 2)?;
        state.draw_rows()?;
        loading_follow_ack(state, &requests)?;
        state.draw_rows()?;
        let bodies: Vec<_> = state
            .document
            .borrow()
            .slots
            .iter()
            .map(|slot| slot.body.clone().unwrap())
            .collect();
        let text = state.visible.lock().unwrap().text.clone();
        let scroll = state.scroll_y.get();
        let identity = state.document_identity(state.selected.get());
        let work = state.render_work.get();
        let selection = SourceSelection {
            start: SourcePoint {
                identity: state.document_identity(0).unwrap(),
                offset: 0,
            },
            end: SourcePoint {
                identity: state.document_identity(bodies.len() - 1).unwrap(),
                offset: bodies.last().unwrap().new.text().len(),
            },
            side: true,
        };
        let expected_copy = bodies
            .iter()
            .map(|file| file.new.text())
            .collect::<String>();
        let key = MSG {
            hwnd: state.pane,
            message: WM_KEYDOWN,
            wParam: WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_F5.0 as usize),
            ..Default::default()
        };
        if !unsafe { shell::shortcut(&key, state.frame) }
            || !matches!(requests.try_recv(), Ok(SourceLiveCommand::Refresh))
        {
            return Err(invalid_text("inventory refresh did not dispatch actual F5"));
        }
        let selected = state.selected.get();
        // commit_prepared_refresh can advance inventory authority without changing file identities.
        let inventory_revision = state.live_inventory_revision.get() + 1;
        let adopt = scroll_reset_rca_adopt(
            state,
            SourceLiveCommand::Select {
                index: selected,
                generation: state.live_generation.get() + 1,
                file_identity: state.document_identity(selected),
                source_identity: state.live_source_identity.borrow().clone(),
                binding_revision: state.live_binding_revision.get(),
                inventory_revision,
            },
            &bodies,
        );
        scroll_reset_rca_queue(state, adopt);
        state.apply_live_adopt()?;
        state.draw_rows()?;
        let sample = || {
            (
                state.visible.lock().unwrap().text == text,
                state.scroll_y.get() == scroll,
                state.document_identity(state.selected.get()) == identity,
                state.render_work.get().layouts - work.layouts,
            )
        };
        let mut observations = vec![sample()];
        let mut confirmations = Vec::new();
        if observations[0] == (true, true, true, 0) {
            for _ in &bodies {
                let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
                else {
                    panic!("new inventory authority must request every current body");
                };
                let index = state.file_index(&owner.file_identity).unwrap();
                if owner.inventory_revision != inventory_revision {
                    panic!("body revalidation must use the new inventory authority");
                }
                reply
                    .send(FileBodyReply {
                        owner,
                        content_generation: 1,
                        result: Ok(bodies[index].clone()),
                    })
                    .unwrap();
                state.apply_file_bodies()?;
                state.draw_rows()?;
                observations.push(sample());
                confirmations.push(
                    state
                        .document
                        .borrow()
                        .slots
                        .iter()
                        .filter(|slot| slot.confirmed)
                        .count(),
                );
            }
        }
        println!("refresh-inventory bytes={}->{} scroll={scroll}->{} observations={observations:?} confirmations={confirmations:?}",
            text.len(), state.visible.lock().unwrap().text.len(), state.scroll_y.get());
        assert!(
            observations == vec![(true, true, true, 0); bodies.len() + 1]
                && confirmations == (1..=bodies.len()).collect::<Vec<_>>()
                && state.copy_source_selection(&selection) == Ok(expected_copy),
            "F5 inventory authority changes must retain exact preview, scroll and layouts while every body independently reconfirms"
        );
        Ok(())
    }

    #[test]
    fn refresh_inventory_adoption_keeps_the_published_header_before_repaint(
    ) -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenRefreshHeader"))?;
        let state = &mut fixture.state;
        cached_scroll_source_workload(state);
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let identity = state.sections.borrow()[1].identity.clone();
        let top = (state.sections.borrow()[1].top * state.dpi_y.get() as f32 / 96.0).ceil() as i32;
        state.set_scroll(top + state.page_height.get() / 2)?;
        state.draw_rows()?;
        loading_follow_ack(state, &requests)?;
        state.draw_rows()?;
        let bodies: Vec<_> = state
            .document
            .borrow()
            .slots
            .iter()
            .map(|slot| slot.body.clone().unwrap())
            .collect();
        let expected = (
            identity.0.clone(),
            format!("{}\nRead-only diff", identity.0),
        );
        let sample = || -> windows::core::Result<_> {
            Ok((
                state.painted_file_title(),
                state.action_edit_text(state.chrome.header)?,
            ))
        };
        assert_eq!(sample()?, expected);
        let scroll = state.scroll_y.get();
        let work = state.render_work.get();
        let key = MSG {
            hwnd: state.pane,
            message: WM_KEYDOWN,
            wParam: WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_F5.0 as usize),
            ..Default::default()
        };
        if !unsafe { shell::shortcut(&key, state.frame) }
            || !matches!(requests.try_recv(), Ok(SourceLiveCommand::Refresh))
        {
            return Err(invalid_text("header refresh did not dispatch actual F5"));
        }
        let mut headers = vec![sample()?];
        let selected = state.selected.get();
        let adopt = scroll_reset_rca_adopt(
            state,
            SourceLiveCommand::Select {
                index: selected,
                generation: state.live_generation.get() + 1,
                file_identity: state.document_identity(selected),
                source_identity: state.live_source_identity.borrow().clone(),
                binding_revision: state.live_binding_revision.get(),
                inventory_revision: state.live_inventory_revision.get() + 1,
            },
            &bodies,
        );
        scroll_reset_rca_queue(state, adopt);
        state.apply_live_adopt()?;
        headers.push(sample()?);
        state.draw_rows()?;
        headers.push(sample()?);
        println!(
            "refresh-header boundaries={headers:?} scroll={scroll}->{} new_layouts={}",
            state.scroll_y.get(),
            state.render_work.get().layouts - work.layouts
        );
        assert_eq!(
            headers,
            vec![expected; 3],
            "F5 must keep the published file header at dispatch, adoption and repaint"
        );
        assert_eq!(state.scroll_y.get(), scroll);
        assert_eq!(state.render_work.get().layouts, work.layouts);
        Ok(())
    }

    fn refresh_adopt_current(
        state: &State,
        requests: &Receiver<SourceLiveCommand>,
        bodies: &[TextFile],
    ) -> windows::core::Result<()> {
        let key = MSG {
            hwnd: state.pane,
            message: WM_KEYDOWN,
            wParam: WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_F5.0 as usize),
            ..Default::default()
        };
        if !unsafe { shell::shortcut(&key, state.frame) }
            || !matches!(requests.try_recv(), Ok(SourceLiveCommand::Refresh))
        {
            return Err(invalid_text(
                "refresh did not dispatch the native F5 source command",
            ));
        }
        let selected = state.selected.get();
        let adopt = scroll_reset_rca_adopt(
            state,
            SourceLiveCommand::Select {
                index: selected,
                generation: state.live_generation.get() + 1,
                file_identity: state.document_identity(selected),
                source_identity: state.live_source_identity.borrow().clone(),
                binding_revision: state.live_binding_revision.get(),
                inventory_revision: state.live_inventory_revision.get(),
            },
            bodies,
        );
        scroll_reset_rca_queue(state, adopt);
        state.apply_live_adopt()
    }

    #[test]
    fn refresh_repeated_epoch_revalidation_keeps_late_file_and_warm_layouts(
    ) -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenRefreshCompletion"))?;
        let state = &mut fixture.state;
        cached_scroll_source_workload(state);
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let top = (state.sections.borrow()[1].top * state.dpi_y.get() as f32 / 96.0).ceil() as i32;
        state.set_scroll(top + state.page_height.get() / 2)?;
        state.draw_rows()?;
        loading_follow_ack(state, &requests)?;
        state.draw_rows()?;
        let bodies: Vec<_> = state
            .document
            .borrow()
            .slots
            .iter()
            .map(|slot| slot.body.clone().unwrap())
            .collect();
        let text = state.visible.lock().unwrap().text.clone();
        let scroll = state.scroll_y.get();
        let identity = state.document_identity(state.selected.get());
        let work = state.render_work.get();
        let selection = SourceSelection {
            start: SourcePoint {
                identity: state.document_identity(0).unwrap(),
                offset: 0,
            },
            end: SourcePoint {
                identity: state.document_identity(1).unwrap(),
                offset: bodies[1].new.text().len(),
            },
            side: true,
        };
        let expected_copy = bodies
            .iter()
            .map(|file| file.new.text())
            .collect::<String>();
        let epochs = [2, 3];
        let mut observations = Vec::new();
        let mut completed = 0;
        'refresh: for epoch in epochs {
            refresh_adopt_current(state, &requests, &bodies)?;
            state.draw_rows()?;
            observations.push((
                state.visible.lock().unwrap().text == text,
                state.scroll_y.get() == scroll,
                state.document_identity(state.selected.get()) == identity,
                state.render_work.get().layouts - work.layouts,
                state.action_owner().is_none(),
            ));
            for _ in &bodies {
                let command = requests.try_recv().unwrap();
                let SourceLiveCommand::LoadFileBody { owner, reply } = command else {
                    panic!("refresh must continue exact-identity body revalidation");
                };
                let index = state.file_index(&owner.file_identity).unwrap();
                reply
                    .send(FileBodyReply {
                        owner,
                        content_generation: epoch,
                        result: Ok(bodies[index].clone()),
                    })
                    .unwrap();
                state.apply_file_bodies()?;
                state.draw_rows()?;
                let stable = state.visible.lock().unwrap().text == text
                    && state.scroll_y.get() == scroll
                    && state.document_identity(state.selected.get()) == identity;
                observations.push((
                    stable,
                    stable,
                    stable,
                    state.render_work.get().layouts - work.layouts,
                    state.action_owner().is_some(),
                ));
                if !stable {
                    break 'refresh;
                }
            }
            completed += usize::from(
                state.copy_source_selection(&selection) == Ok(expected_copy.clone())
                    && state
                        .document
                        .borrow()
                        .slots
                        .iter()
                        .all(|slot| slot.confirmed),
            );
        }
        println!("refresh-completion rounds={completed} observations={observations:?}");
        assert!(
            completed == epochs.len()
                && observations.iter().all(|observation| *observation == (true, true, true, 0, true)),
            "repeated F5 must keep the late file, unchanged layout and pending/current authority through every body reply"
        );
        Ok(())
    }

    #[test]
    fn refresh_pending_preview_reports_revalidation_and_recovers_current_source(
    ) -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenRefreshAuthority"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let bodies = state.files.borrow().clone();
        let identity = state.document_identity(0).unwrap();
        let selection = SourceSelection {
            start: SourcePoint {
                identity: identity.clone(),
                offset: 0,
            },
            end: SourcePoint {
                identity,
                offset: bodies[0].new.text().len(),
            },
            side: true,
        };
        refresh_adopt_current(state, &requests, &bodies)?;
        state.draw_rows()?;
        let pending_status = state.action_edit_text(state.action_label)?;
        let pending_copy = state.copy_source_selection(&selection);
        let pending_owner = state.action_owner();
        for file in &bodies {
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                panic!("pending refresh must obtain current source proof");
            };
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 2,
                    result: Ok(file.clone()),
                })
                .unwrap();
            state.apply_file_bodies()?;
            state.draw_rows()?;
        }
        println!(
            "refresh-authority pending_status={pending_status:?} pending_copy={pending_copy:?}"
        );
        assert!(
            pending_status.starts_with("Revalidating source...")
                && pending_copy.is_err_and(|error| error.contains("Loading file body:"))
                && pending_owner.is_none()
                && state.copy_source_selection(&selection) == Ok(bodies[0].new.text().to_owned())
                && state.action_owner().map(|owner| owner.new_content) == Some(bodies[0].new.text().to_owned())
                && state.action_edit_text(state.action_label)?.starts_with("Ready\nFiles: 2/2 ready, 0 loading, 0 failed."),
            "a retained preview must report pending authority and recover exact current copy/actions after body confirmation"
        );
        Ok(())
    }

    #[test]
    fn refresh_rapid_pending_body_replies_recover_only_the_current_request(
    ) -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenRapidRefresh"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let bodies = state.files.borrow().clone();
        let text = state.visible.lock().unwrap().text.clone();
        let scroll = state.scroll_y.get();
        refresh_adopt_current(state, &requests, &bodies)?;
        state.draw_rows()?;
        let first_stable =
            state.visible.lock().unwrap().text == text && state.scroll_y.get() == scroll;
        let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap() else {
            panic!("first refresh must request source confirmation");
        };
        let stale_request = owner.document_request;
        refresh_adopt_current(state, &requests, &bodies)?;
        state.draw_rows()?;
        let second_stable =
            state.visible.lock().unwrap().text == text && state.scroll_y.get() == scroll;
        let current_request = state.document.borrow().request;
        reply
            .send(FileBodyReply {
                owner,
                content_generation: 2,
                result: Ok(bodies[0].clone()),
            })
            .unwrap();
        state.apply_file_bodies()?;
        let mut current = true;
        for file in &bodies {
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                panic!("superseded refresh must continue the current body request");
            };
            current &= owner.document_request == current_request;
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 3,
                    result: Ok(file.clone()),
                })
                .unwrap();
            state.apply_file_bodies()?;
            state.draw_rows()?;
            current &= state.visible.lock().unwrap().text == text && state.scroll_y.get() == scroll;
        }
        let rejected = format!("native file body rejected: stale request={stale_request}");
        assert!(
            first_stable && second_stable && current
                && current_request > stale_request
                && fixture.diagnostics.borrow().iter().any(|line| line.starts_with(&rejected))
                && state.document.borrow().epoch == Some(3)
                && state.document.borrow().slots.iter().all(|slot| slot.confirmed)
                && state.action_owner().map(|owner| owner.new_content) == Some(bodies[0].new.text().to_owned()),
            "rapid F5 must retain its preview, reject the old reply and recover current source authority"
        );
        Ok(())
    }

    #[test]
    fn refresh_changed_source_and_failed_body_keep_exact_current_authority(
    ) -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenChangedRefresh"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.resize(state.frame)?;
        state.draw_rows()?;
        let mut bodies = state.files.borrow().clone();
        let source = "fn refreshed_source() {}\n";
        bodies[0].old = TextSnapshot::new(String::new());
        bodies[0].new = TextSnapshot::new(source.to_owned());
        bodies[0].rows = vec![soda_ui_contract::DisplayRow {
            kind: RowKind::Insert,
            old: None,
            new: Some(soda_ui_contract::SourceLine {
                number: 1,
                start: Utf8Offset(0),
                end: Utf8Offset(source.len()),
            }),
        }];
        refresh_adopt_current(state, &requests, &bodies)?;
        for (index, file) in bodies.iter().enumerate() {
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                panic!("changed refresh must confirm exact current bodies");
            };
            let result = if index == 0 {
                Ok(file.clone())
            } else {
                Err("provider refused current body".into())
            };
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 2,
                    result,
                })
                .unwrap();
            state.apply_file_bodies()?;
            state.draw_rows()?;
        }
        let identity = state.document_identity(0).unwrap();
        let selection = SourceSelection {
            start: SourcePoint {
                identity: identity.clone(),
                offset: 0,
            },
            end: SourcePoint {
                identity,
                offset: source.len(),
            },
            side: true,
        };
        assert!(
            state.copy_source_selection(&selection) == Ok(source.to_owned())
                && state.action_owner().map(|owner| owner.new_content) == Some(source.to_owned())
                && state.presentation_files()[1].notice.as_deref() == Some("Source error: provider refused current body")
                && state.visible.lock().unwrap().text.contains("refreshed_source")
                && state.visible.lock().unwrap().text.contains("Source error: provider refused current body")
                && state.action_edit_text(state.action_label)?.contains("Files: 1/2 ready, 0 loading, 1 failed."),
            "a refreshed source must replace its preview and expose a body failure without granting that failed body authority"
        );
        Ok(())
    }

    #[test]
    fn refresh_dispatch_immediately_publishes_pending_authority_without_rebuilding(
    ) -> windows::core::Result<()> {
        let mut fixture = status_closure_fixture(w!("SodaHiddenRefreshDispatch"))?;
        let state = &mut fixture.state;
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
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
            dispatched && command
                && pending_status.starts_with("Revalidating source...\nFiles: 0/2 ready, 2 loading, 0 failed.")
                && state.action_owner().is_none()
                && state.visible.lock().unwrap().text == text
                && state.render_work.get().layouts == work.layouts
                && state.render_work.get().documents == work.documents,
            "F5 must publish pending authority immediately without waiting for an actor reply or rebuilding the document"
        );
        Ok(())
    }

    #[test]
    fn loading_follow_filtered_sidebar_keeps_truthful_action_ownership() -> windows::core::Result<()>
    {
        let fixture = loading_follow_fixture(w!("SodaHiddenFilteredOwner"))?;
        let state = &fixture.state;
        state.set_file_scope(true)?;
        state.draw_rows()?;
        // SAFETY: The filter belongs to this hidden frame and does not alter desktop focus.
        unsafe {
            SetWindowTextW(state.chrome.search, w!("preserved"))?;
        }
        state.rebuild_file_tree()?;
        let position = state.sections.borrow()[1].top.ceil() as i32;
        state.set_scroll(position)?;
        state.draw_rows()?;
        assert_eq!(
            (state.selected.get(), state.action_owner().unwrap().file),
            (1, "other.txt".into())
        );
        assert!(state
            .action_edit_text(state.action_label)?
            .contains("Visible file is outside the sidebar filter: other.txt"));
        let caret = unsafe {
            SendMessageW(
                state.tree,
                windows::Win32::UI::Controls::TVM_GETNEXTITEM,
                Some(WPARAM(windows::Win32::UI::Controls::TVGN_CARET as usize)),
                None,
            )
        };
        assert_eq!((state.selected.get(), caret.0), (1, 0));
        assert_eq!(state.action_edit_text(state.chrome.search)?, "preserved");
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
        let source_bytes: usize = state
            .files
            .borrow()
            .iter()
            .map(|file| file.old.text().len() + file.new.text().len())
            .sum();
        assert!(cold.layouts >= state.layouts.borrow().len());
        assert_eq!(cold.tokenizations, state.files.borrow().len() * 2);
        assert_eq!(cold.token_bytes, source_bytes);
        assert_eq!(cold.source_projections, 1);
        assert_eq!(cold.documents, 1);
        let snapshot = state.visible.lock().unwrap();
        let text = snapshot.text.as_ptr();
        let rows = snapshot.rows.as_ptr();
        let bodies = snapshot.bodies.as_ptr();
        let lines = snapshot.lines.as_ptr();
        let second_start = snapshot.text.find("File: Cargo.lock").unwrap();
        drop(snapshot);
        let second = (state.sections.borrow()[1].top * 120.0 / 96.0).ceil() as i32;
        for (position, owner, expected_start) in [
            (second, "Cargo.lock", second_start),
            (0, "rust/src/main.rs", 0),
        ] {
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
            let (start, end) = snapshot.range.unwrap();
            assert_eq!(start, expected_start);
            assert!(snapshot.text[start..end].starts_with(&format!("File: {owner}")));
            drop(snapshot);
            assert_eq!(state.painted_file_title(), owner);
            println!("cached-scroll-counters cold={cold:?} before={before:?} after={after:?}");
        }
        Ok(())
    }

    #[test]
    fn cached_scroll_preserves_selection_actions_and_indexed_change_navigation(
    ) -> windows::core::Result<()> {
        let mut fixture = cached_scroll_hidden_fixture(w!("SodaHiddenCacheOwnership"))?;
        let state = &mut fixture.state;
        // SAFETY: This invisible child is owned only by the hidden test frame.
        state.action_label = unsafe {
            CreateWindowExW(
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
            )?
        };
        // SAFETY: The caption control is another invisible child of this fixture.
        state.chrome.header = unsafe {
            CreateWindowExW(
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
            )?
        };
        assert!(!state.all_files.get(), "Single file stays the default");
        state.files.borrow_mut()[0].path = "first.rs".into();
        state.files.borrow_mut()[1].path = "selected.rs".into();
        state.files.borrow_mut()[1].rows[19].kind = RowKind::Insert;
        state.files.borrow_mut()[1].rows[49].kind = RowKind::Delete;
        state
            .live_active
            .replace(Some(("selected.rs".into(), String::new())));
        state.set_file_scope(true)?;
        state.draw_rows()?;
        assert_eq!(
            state.action_edit_text(state.chrome.header)?,
            "first.rs\nRead-only diff"
        );
        let caption = state.header_caption.borrow().as_ref().unwrap().as_ptr();
        state.sync_file_header()?;
        assert_eq!(
            state.header_caption.borrow().as_ref().unwrap().as_ptr(),
            caption
        );
        let owner = state.action_owner().unwrap();
        let body = *state
            .visible
            .lock()
            .unwrap()
            .bodies
            .iter()
            .find(|body| body.file == 0 && body.side)
            .unwrap();
        state.select(body.start, body.start + 4, true)?;
        let selection = state.source_selection.borrow().clone().unwrap();
        assert_eq!(state.copy_source_selection(&selection).unwrap(), "line");
        let before = state.render_work.get();
        let layout = state.layouts.borrow()[0].layout.clone();
        assert_eq!(state.change_destinations()?, (None, None));
        let change_top = state
            .visible
            .lock()
            .unwrap()
            .rows
            .iter()
            .find(|row| row.file == 1 && row.row_index == 19)
            .unwrap()
            .top;
        let position = change_top.floor() as i32 + 1;
        state.set_scroll(position)?;
        state.draw_rows()?;
        assert_eq!(
            state.action_edit_text(state.chrome.header)?,
            "selected.rs\nRead-only diff"
        );
        assert_eq!(state.change_destinations()?, (Some(19), Some(49)));
        assert_eq!(state.layouts.borrow()[0].layout.as_raw(), layout.as_raw());
        assert_eq!(
            RenderWork {
                painted_rows: before.painted_rows,
                ..state.render_work.get()
            },
            before,
        );
        assert_eq!(state.selected.get(), 1);
        assert_eq!(
            state.action_owner().as_ref(),
            Some(&NativeActionOwner {
                file: "selected.rs".into(),
                ..owner
            })
        );
        assert_eq!(
            state
                .source_selection
                .borrow()
                .as_ref()
                .unwrap()
                .start
                .identity,
            selection.start.identity
        );
        assert_eq!(state.copy_source_selection(&selection).unwrap(), "line");
        state.all_files.set(false);
        state.replace_presentation()?;
        state.draw_rows()?;
        assert_eq!(state.painted_file_title(), "selected.rs");
        assert_eq!(state.selected.get(), 1);
        assert!(state
            .visible
            .lock()
            .unwrap()
            .rows
            .iter()
            .all(|row| row.file == 1));
        Ok(())
    }

    #[test]
    fn cached_scroll_user_input_follows_each_visible_file() -> windows::core::Result<()> {
        let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenCacheUserScrollOwnership"))?;
        let state = &fixture.state;
        state.files.borrow_mut()[0].path = "first.rs".into();
        state.files.borrow_mut()[1].path = "second.rs".into();
        state.set_file_scope(true)?;
        state.draw_rows()?;
        assert_eq!(state.selected.get(), 0);

        let second_file_top = state.sections.borrow()[1].top;
        state.set_scroll(second_file_top.ceil() as i32)?;

        assert_eq!(
            state.selected.get(),
            1,
            "user scroll must follow the newly visible file: scroll={} requested={} max={} second_top={} active={:?}",
            state.scroll_y.get(),
            second_file_top.ceil() as i32,
            state.max_scroll(),
            state.sections.borrow()[1].top,
            state.live_active.borrow(),
        );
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
        state.set_file_scope(true)?;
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
                    state.files.borrow_mut()[0].notice = Some("Loading exact file body".into());
                    state.replace_presentation()?;
                }
                6 => {
                    state.files.borrow_mut()[0].notice = None;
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
            assert_eq!(state.sections.borrow()[0].identity.0, "first.rs");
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
        let sources = [
            ("rust/src/main.rs", include_str!("../../src/main.rs")),
            ("Cargo.lock", include_str!("../../../Cargo.lock")),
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
                    old: TextSnapshot::new(source.to_owned()),
                    new: TextSnapshot::new(source.to_owned()),
                    notice: None,
                    rows,
                }
            })
            .collect();
        state.all_files.set(true);
        state.scroll_y.set(0);
        state.dpi_x.set(120);
        state.dpi_y.set(120);
        state.presentation.set(state.presentation.get() + 1);
    }

    fn cached_scroll_hidden_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
        let mut fixture = recovery_fixture_visibility(name, false)?;
        let state = &mut fixture.state;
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
            SendMessageW(
                state.toolbar,
                TB_BUTTONSTRUCTSIZE,
                Some(WPARAM(std::mem::size_of::<TBBUTTON>())),
                None,
            );
            let buttons: Vec<TBBUTTON> = shell::TOOLBAR
                .iter()
                .filter(|(id, _)| *id != 0)
                .map(|(id, _)| TBBUTTON {
                    idCommand: *id as i32,
                    fsState: TBSTATE_ENABLED as u8,
                    fsStyle: BTNS_BUTTON as u8,
                    ..Default::default()
                })
                .collect();
            if SendMessageW(
                state.toolbar,
                TB_ADDBUTTONSW,
                Some(WPARAM(buttons.len())),
                Some(LPARAM(buttons.as_ptr() as isize)),
            )
            .0 == 0
            {
                return Err(invalid_text("hidden cache fixture toolbar setup failed"));
            }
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
        let logical_rows: usize = state
            .files
            .borrow()
            .iter()
            .map(|file| file.rows.len())
            .sum();
        let positions = [
            (state.sections.borrow()[1].top * 120.0 / 96.0).ceil() as i32,
            0,
        ];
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
                "cached-scroll-workload files=2 logical_rows={logical_rows} measured_runs={} document_bytes={document_size} viewport_px=640x200 dpi=120 mode=all-files/split/all-lines cold_us={} scroll_us={} position={} range={:?} reused={same}",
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
    fn cached_scroll_owner_draw_caption_uses_the_visible_file_not_the_action_target(
    ) -> windows::core::Result<()> {
        let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenCaptionGuard"))?;
        let state = &fixture.state;
        state.files.borrow_mut()[0].path = "top-visible.rs".into();
        state.files.borrow_mut()[1].path = "selected-action.rs".into();
        state.all_files.set(true);
        state.scroll_y.set(0);
        state.presentation.set(state.presentation.get() + 1);
        state.draw_rows()?;
        let second = state.sections.borrow()[1].top.ceil() as i32;
        let mut titles = vec![state.painted_file_title()];
        for position in [second, 0] {
            state.set_scroll(position)?;
            state.draw_rows()?;
            titles.push(state.painted_file_title());
        }
        assert_eq!(
            titles,
            ["top-visible.rs", "selected-action.rs", "top-visible.rs"],
            "WM_DRAWITEM's actual title producer must follow measured viewport ownership"
        );
        assert_eq!(state.selected.get(), 0);
        assert_eq!(
            state.files.borrow()[state.selected.get()].path,
            "top-visible.rs"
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
                .find(|run| run.file == 1 && run.side == side && run.selectable)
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
    fn change_buttons_wait_for_confirmed_current_source() -> windows::core::Result<()> {
        let mut fixture = loading_follow_fixture(w!("SodaHiddenChangeSourceGate"))?;
        let state = &mut fixture.state;
        for file in state.files.borrow_mut().iter_mut() {
            for row in &mut file.rows {
                row.kind = RowKind::Context;
            }
            file.rows[9].kind = RowKind::Insert;
        }
        state.files.borrow_mut()[0].rows[49].kind = RowKind::Insert;
        let requests = loading_follow_runtime(state);
        state.all_files.set(true);
        state.begin_document()?;
        state.rebuild_file_tree()?;
        state.schedule_file_body()?;
        state.draw_rows()?;
        state.navigate_change(true)?;
        assert_eq!(
            state.selected.get(),
            0,
            "a loading presentation must retain its file until source rows are confirmed"
        );
        let files = state.files.borrow().clone();
        for file in files {
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                panic!("expected the existing single-flight body load");
            };
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 1,
                    result: Ok(file),
                })
                .unwrap();
            state.apply_file_bodies()?;
            state.draw_rows()?;
        }
        state
            .selected_change
            .set(state.files.borrow()[0].change_rows().last());
        state.navigate_change(true)?;
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (1, Some(9))
        );
        loading_follow_ack(state, &requests)?;
        state.draw_rows()?;
        state.navigate_change(false)?;
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (0, Some(49))
        );
        Ok(())
    }

    #[test]
    fn change_buttons_cross_files_in_both_scopes_without_wrapping() -> Result<(), String> {
        for all_files in [false, true] {
            with_renderer(|state| {
                state.files.borrow_mut()[1].rows[59].kind = RowKind::Insert;
                state.all_lines.set(true);
                state.set_file_scope(all_files)?;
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
                    String::from_utf16_lossy(
                        &text[..text.iter().position(|unit| *unit == 0).unwrap()],
                    )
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
                    .action_edit_text(state.chrome.header)?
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
        }
        Ok(())
    }

    #[test]
    fn change_buttons_land_backward_after_live_adoption_and_yield_to_explicit_navigation(
    ) -> Result<(), String> {
        for line in [None, Some(70)] {
            let (runtime, requests) = continuous_source_runtime(0);
            with_source_renderer(Some(runtime), |state| {
                state.files.borrow_mut()[0].rows[59].kind = RowKind::Insert;
                let bodies = state.files.borrow().clone();
                state.rebuild_file_tree()?;
                state.all_lines.set(true);
                state.focus_file(1, false)?;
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
            state.focus_file(0, false)?;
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
            state.focus_file(1, false)?;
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
            let (runtime, requests) = continuous_source_runtime(0);
            with_source_renderer(Some(runtime), |state| {
                let bodies = state.files.borrow().clone();
                state.all_lines.set(true);
                // SAFETY: Resize only the fixture's owned frame on its UI thread.
                unsafe {
                    MoveWindow(state.frame, 0, 0, 1200, 400, false)?;
                }
                state.focus_file(1, false)?;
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

    fn continuous_source_runtime(selected: usize) -> (SourceRuntime, Receiver<SourceLiveCommand>) {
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

    fn continuous_confirm_test_bodies(
        state: &State,
        requests: &Receiver<SourceLiveCommand>,
    ) -> windows::core::Result<()> {
        let count = state.files.borrow().len();
        for _ in 0..count {
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                return Err(invalid_text("expected an exact file body request"));
            };
            let index = state
                .file_index(&owner.file_identity)
                .ok_or_else(unavailable)?;
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 7,
                    result: Ok(state.files.borrow()[index].clone()),
                })
                .map_err(|error| invalid_text(error.to_string()))?;
            state.apply_file_bodies()?;
        }
        state.draw_rows()?;
        Ok(())
    }

    fn continuous_test_source_point(state: &State, row: usize) -> LPARAM {
        let layouts = state.layouts.borrow();
        let run = layouts
            .iter()
            .filter(|run| run.file == 0 && run.selectable && run.side)
            .nth(row)
            .unwrap();
        let x = (run.x * state.dpi_x.get() as f32 / 96.0).round() as i32;
        let y = ((run.y + run.height / 2.0) * state.dpi_y.get() as f32 / 96.0).round() as i32
            - state.scroll_y.get();
        LPARAM((x | y << 16) as isize)
    }

    #[test]
    fn continuous_unavailable_section_input_retains_the_explicit_file_target() -> Result<(), String>
    {
        with_renderer(|state| {
            state.files.borrow_mut()[1].notice = Some("Source body unavailable: fixture".into());
            state.set_file_scope(true)?;
            state.focus_file(1, false)?;
            state.draw_rows()?;
            state.navigate_header(1)?;
            state.draw_rows()?;
            let (x, y) = state
                .layouts
                .borrow()
                .iter()
                .find(|run| run.file == 1 && run.text.text().contains("Source body unavailable:"))
                .map(|run| (run.x, run.y + run.height / 2.0))
                .unwrap();
            let x = (x * state.dpi_x.get() as f32 / 96.0).round() as i32;
            let y = (y * state.dpi_y.get() as f32 / 96.0).round() as i32 - state.scroll_y.get();
            let point = LPARAM((x | y << 16) as isize);
            state.pointer(WM_LBUTTONDOWN, WPARAM(0), point)?;
            state.pointer(WM_LBUTTONUP, WPARAM(0), point)?;
            assert_eq!(
                state.files.borrow()[state.selected.get()].path,
                "src/other.rs",
                "an unavailable section cannot borrow a neighboring source body and retarget explicit file actions"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_loading_notice_input_keeps_the_source_owned_document_live() -> Result<(), String>
    {
        let (runtime, _requests) = continuous_source_runtime(0);
        with_source_renderer(Some(runtime), |state| {
            state.set_file_scope(true)?;
            state.draw_rows()?;
            let (x, y) = state
                .layouts
                .borrow()
                .iter()
                .find(|run| run.text.text().contains("Loading file body:"))
                .map(|run| (run.x, run.y + run.height / 2.0))
                .unwrap();
            let x = (x * state.dpi_x.get() as f32 / 96.0).round() as i32;
            let y = (y * state.dpi_y.get() as f32 / 96.0).round() as i32;
            assert_eq!(
                state
                    .pointer(WM_LBUTTONDOWN, WPARAM(0), LPARAM((x | y << 16) as isize))
                    .map_err(|error| error.code().0),
                Ok(()),
                "a loading notice is an owned non-source input target, not a fatal source hit"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_drag_suspends_during_loading_and_resumes_the_same_source_epoch(
    ) -> Result<(), String> {
        let (runtime, requests) = continuous_source_runtime(0);
        with_source_renderer(Some(runtime), |state| {
            state.set_file_scope(true)?;
            continuous_confirm_test_bodies(state, &requests)?;
            let first = continuous_test_source_point(state, 0);
            state.pointer(WM_LBUTTONDOWN, WPARAM(0), first)?;
            state.begin_document()?;
            state.schedule_file_body()?;
            state.replace_presentation()?;
            state.draw_rows()?;
            let suspended = state
                .pointer(WM_MOUSEMOVE, WPARAM(MK_LBUTTON.0 as usize), first)
                .map_err(|error| error.code().0);
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                return Err(invalid_text("expected the source epoch handshake"));
            };
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 7,
                    result: Ok(state.files.borrow()[0].clone()),
                })
                .map_err(|error| invalid_text(error.to_string()))?;
            state.apply_file_bodies()?;
            state.draw_rows()?;
            let second = continuous_test_source_point(state, 1);
            state.pointer(WM_MOUSEMOVE, WPARAM(MK_LBUTTON.0 as usize), second)?;
            state.pointer(WM_LBUTTONUP, WPARAM(0), second)?;
            assert_eq!(
                suspended,
                Ok(()),
                "a captured drag waits safely through a truthful loading document and can resume after same-epoch proof"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_drag_cancels_visibly_when_epoch_changes_before_first_movement(
    ) -> Result<(), String> {
        let (runtime, requests) = continuous_source_runtime(0);
        with_source_renderer(Some(runtime), |state| {
            state.set_file_scope(true)?;
            continuous_confirm_test_bodies(state, &requests)?;
            state.pointer(
                WM_LBUTTONDOWN,
                WPARAM(0),
                continuous_test_source_point(state, 0),
            )?;
            state.begin_document()?;
            state.schedule_file_body()?;
            state.replace_presentation()?;
            state.draw_rows()?;
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                return Err(invalid_text("expected the changed source epoch handshake"));
            };
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 8,
                    result: Ok(state.files.borrow()[0].clone()),
                })
                .map_err(|error| invalid_text(error.to_string()))?;
            state.apply_file_bodies()?;
            assert_eq!(
                state.action_status_message.borrow().as_deref(),
                Some("Selection cleared: the source content changed."),
                "source epoch rejection visibly cancels a button-down anchor even before it has a nonempty selection"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_retired_body_keeps_truthful_loading_until_the_current_reply() -> Result<(), String>
    {
        let (runtime, requests) = continuous_source_runtime(0);
        with_source_renderer(Some(runtime), |state| {
            state.set_file_scope(true)?;
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                return Err(invalid_text("expected the initial body request"));
            };
            state.set_file_scope(false)?;
            state.set_file_scope(true)?;
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 7,
                    result: Ok(state.files.borrow()[0].clone()),
                })
                .map_err(|error| invalid_text(error.to_string()))?;
            state.apply_file_bodies()?;
            let loading = state.presentation_files()[0].notice.clone();
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                return Err(invalid_text(
                    "expected the current request after retirement drained",
                ));
            };
            let source = state.files.borrow()[0].clone();
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 7,
                    result: Ok(source.clone()),
                })
                .map_err(|error| invalid_text(error.to_string()))?;
            state.apply_file_bodies()?;
            assert_eq!(
                (loading.as_deref(), state.presentation_files()[0].new.text().to_owned()),
                (Some("Loading file body: src/demo.rs [default]"), source.new.text().to_owned()),
                "a retired reply leaves a truthful loading state until exact current ownership is proved"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_held_review_keeps_its_scroll_owner_and_refuses_new_file_context(
    ) -> Result<(), String> {
        let (runtime, requests) = continuous_source_runtime(0);
        with_source_renderer(Some(runtime), |state| {
            state.set_file_scope(true)?;
            continuous_confirm_test_bodies(state, &requests)?;
            let owner = state.action_owner().ok_or_else(unavailable)?;
            state.review.owner.replace(Some(owner.clone()));
            state.review.open.set(true);
            // SAFETY: The owned edit control copies the fixture draft during synchronous dispatch.
            unsafe {
                SetWindowTextW(state.review.input, w!("owned draft for src/demo.rs"))?;
            }
            state.set_scroll(state.max_scroll())?;
            state
                .review
                .reply
                .send(NativeContextReply {
                    owner: owner.clone(),
                    result: Ok(soda_ui_contract::NativeContextView {
                        text: "held review for src/demo.rs".into(),
                        threads: vec![("owned-thread-a".into(), "Source A".into())],
                    }),
                    mutation: false,
                    applied: false,
                    composer: true,
                })
                .map_err(|error| invalid_text(error.to_string()))?;
            state.apply_review_results()?;
            let scrolled = state.action_edit_text(state.review.text)?;
            state.focus_file(1, false)?;
            state
                .review
                .reply
                .send(NativeContextReply {
                    owner,
                    result: Ok(soda_ui_contract::NativeContextView {
                        text: "stale review for src/demo.rs".into(),
                        threads: vec![("owned-thread-a".into(), "Source A".into())],
                    }),
                    mutation: false,
                    applied: false,
                    composer: true,
                })
                .map_err(|error| invalid_text(error.to_string()))?;
            state.apply_review_results()?;
            assert_eq!(
                (
                    scrolled.as_str(),
                    state.action_edit_text(state.review.text)?,
                    state.action_edit_text(state.review.input)?,
                ),
                (
                    "held review for src/demo.rs",
                    "Review context changed. Select Review notes to reload.".to_owned(),
                    "owned draft for src/demo.rs".to_owned(),
                ),
                "scroll does not retarget a held review, while explicit new focus receives the stale-context refusal"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_delayed_preceding_body_preserves_header_selection_and_action_owner(
    ) -> Result<(), String> {
        let (runtime, requests) = continuous_source_runtime(1);
        with_source_renderer(Some(runtime), |state| {
            state.focus_file(1, false)?;
            state.set_file_scope(true)?;
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                return Err(invalid_text("expected the selected-file epoch handshake"));
            };
            assert_eq!(
                owner.file_identity,
                ("src/other.rs".to_owned(), "default".to_owned()),
                "the first body request must match the explicitly focused source"
            );
            let focused = state.files.borrow()[1].clone();
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 7,
                    result: Ok(focused.clone()),
                })
                .map_err(|error| invalid_text(error.to_string()))?;
            state.apply_file_bodies()?;
            state.draw_rows()?;
            assert!(
                state.files.borrow()[1].notice.is_none(),
                "the focused source body must be confirmed before select-all"
            );
            let selected_source = || {
                state.source_selection.borrow().as_ref().map(|selection| {
                    (
                        selection.start.identity.clone(),
                        selection.end.identity.clone(),
                    )
                })
            };
            let expected_source = ("src/other.rs".to_owned(), "default".to_owned());
            assert_eq!(
                state.selected.get(),
                1,
                "the explicit file focus must remain selected after its body reply"
            );
            state.select_all()?;
            assert_eq!(
                selected_source(),
                Some((expected_source.clone(), expected_source.clone())),
                "select-all must establish the focused source selection"
            );
            state.navigate_header(1)?;
            state.draw_rows()?;
            assert_eq!(
                selected_source(),
                Some((expected_source.clone(), expected_source.clone())),
                "header navigation must preserve the focused source selection"
            );
            let header_position = || {
                let top = state
                    .sections
                    .borrow()
                    .iter()
                    .find(|section| section.file == 1)
                    .unwrap()
                    .top;
                (top * state.dpi_y.get() as f32 / 96.0).round() as i32 - state.scroll_y.get()
            };
            let before = header_position();
            let action = state
                .action_owner()
                .map(|owner| (owner.file, owner.changelist, owner.generation));
            let SourceLiveCommand::LoadFileBody { owner, reply } = requests.try_recv().unwrap()
            else {
                return Err(invalid_text("expected canonical offscreen body loading"));
            };
            let preceding = state.files.borrow()[0].clone();
            reply
                .send(FileBodyReply {
                    owner,
                    content_generation: 7,
                    result: Ok(preceding),
                })
                .map_err(|error| invalid_text(error.to_string()))?;
            state.apply_file_bodies()?;
            state.draw_rows()?;
            assert_eq!(
                selected_source(),
                Some((expected_source.clone(), expected_source.clone())),
                "an unrelated preceding-body reply must preserve the focused source selection"
            );
            put_clipboard(state.pane, "clipboard before delayed-body copy")?;
            state.copy_selection()?;
            assert_eq!(
                (
                    state.files.borrow()[state.selected.get()].path.clone(),
                    state.action_owner().map(|owner| (owner.file, owner.changelist, owner.generation)),
                    header_position(),
                    continuous_clipboard_text(state.pane)?,
                ),
                ("src/other.rs".to_owned(), action, before, focused.new.text().to_owned()),
                "delayed preceding source body preserves the target header, exact source selection and action owner"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_document_contains_ordered_measured_file_headers() -> Result<(), String> {
        with_renderer(|state| {
            // SAFETY: The owned frame receives its native file-scope command on this STA.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::ALL_FILES)),
                    None,
                );
            }
            state.draw_rows()?;
            let text = state.visible.lock().unwrap().text.clone();
            assert_eq!(
                text.lines()
                    .filter(|line| line.starts_with("File: "))
                    .collect::<Vec<_>>(),
                vec!["File: src/demo.rs", "File: src/other.rs"],
                "All files must publish headers in the one measured native document"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_file_navigation_waits_for_its_published_header() -> Result<(), String> {
        with_renderer(|state| {
            state.set_file_scope(true)?;
            // SAFETY: The owned frame receives its existing All lines command on this STA.
            unsafe {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::ALL)), None);
            }
            state.draw_rows()?;
            state.focus_file(1, false)?;
            state.set_scroll(0)?;
            state.draw_rows()?;
            state
                .pending_navigation
                .replace(Some(PendingNavigationApply {
                    generation: state.live_generation.get(),
                    command_id: "continuous-header-target".into(),
                    line: None,
                    row: None,
                    source_identity: None,
                    file_identity: None,
                    binding_revision: None,
                    inventory_revision: None,
                }));
            state.complete_pending_navigation()?;
            let pending = state
                .pending_navigation
                .borrow()
                .as_ref()
                .map(|pending| pending.command_id.clone());
            state.draw_rows()?;
            let visible = state.visible.lock().unwrap();
            let header = visible.text.find("File: src/other.rs").unwrap();
            assert_eq!(
                (
                    pending.as_deref(),
                    visible
                        .range
                        .is_some_and(|(start, end)| header >= start && header < end),
                ),
                (Some("continuous-header-target"), true),
                "file navigation remains pending until the correct header is published in view"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_toolbar_navigation_and_availability_follow_owned_renderer_state(
    ) -> Result<(), String> {
        with_renderer(|state| {
            use windows::Win32::UI::Controls::{TBSTATE_ENABLED, TB_GETSTATE};
            use windows::Win32::UI::WindowsAndMessaging::{
                GetMenu, GetMenuState, MF_BYCOMMAND, MF_GRAYED,
            };

            let toolbar_enabled = |command| unsafe {
                SendMessageW(state.toolbar, TB_GETSTATE, Some(WPARAM(command)), None).0
                    & TBSTATE_ENABLED as isize
                    != 0
            };
            let menu_enabled = |command| unsafe {
                GetMenuState(GetMenu(state.frame), command as u32, MF_BYCOMMAND) & MF_GRAYED.0 == 0
            };
            state.publish_command_state()?;
            assert_eq!(
                (
                    toolbar_enabled(PREVIOUS_FILE_COMMAND),
                    toolbar_enabled(NEXT_FILE_COMMAND),
                    menu_enabled(COPY_COMMAND),
                ),
                (false, true, false),
                "the first file enables only forward navigation and disables Copy"
            );

            // SAFETY: Exercise the same owned-frame command route used by the native toolbar.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(NEXT_FILE_COMMAND)),
                    None,
                );
                UpdateWindow(state.pane).ok()?;
            }
            assert_eq!(state.selected.get(), 1);
            assert_eq!(
                (
                    toolbar_enabled(PREVIOUS_FILE_COMMAND),
                    toolbar_enabled(NEXT_FILE_COMMAND),
                    menu_enabled(COPY_COMMAND),
                ),
                (true, false, false),
                "file navigation updates the actual toolbar edge states"
            );

            state.select_all()?;
            assert!(
                menu_enabled(COPY_COMMAND),
                "the actual menu enables Copy after native source selection"
            );
            // SAFETY: The owned frame receives its existing previous-file command on this STA.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(PREVIOUS_FILE_COMMAND)),
                    None,
                );
                UpdateWindow(state.pane).ok()?;
            }
            assert_eq!(state.selected.get(), 0);
            assert!(
                !menu_enabled(COPY_COMMAND),
                "changing files retires source selection and disables Copy"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_native_header_hit_returns_its_display_text_position() -> Result<(), String> {
        with_renderer(|state| {
            state.set_file_scope(true)?;
            state.draw_rows()?;
            let header = state
                .layouts
                .borrow()
                .iter()
                .find(|run| !run.selectable)
                .map(|run| (run.x, run.y, run.height))
                .unwrap();
            let mut point = windows::Win32::Foundation::POINT {
                x: (header.0 * state.dpi_x.get() as f32 / 96.0).round() as i32,
                y: ((header.1 + header.2 / 2.0) * state.dpi_y.get() as f32 / 96.0).round() as i32,
            };
            // SAFETY: Convert the owned pane's stack-local client point for the native hit request.
            unsafe {
                windows::Win32::Graphics::Gdi::ClientToScreen(state.pane, &mut point).ok()?;
            }
            let TextReply::Hit(position) = state.text_request(&TextRequest {
                presentation: state.presentation.get(),
                kind: TextRequestKind::Hit((point.x, point.y)),
                result: RefCell::new(None),
            })?
            else {
                return Err(invalid_text(
                    "native header hit returned an unrelated reply",
                ));
            };
            let visible = state.visible.lock().unwrap();
            let start = visible.text[..position]
                .rfind('\n')
                .map_or(0, |index| index + 1);
            let end = visible.text[position..]
                .find('\n')
                .map_or(visible.text.len(), |index| position + index);
            assert_eq!(
                &visible.text[start..end],
                "File: src/demo.rs",
                "native header hit owns the displayed header, not the nearest source row"
            );
            Ok(())
        })
    }

    fn continuous_clipboard_text(pane: HWND) -> windows::core::Result<String> {
        // SAFETY: The clipboard remains open while its global allocation is locked and read.
        unsafe {
            OpenClipboard(Some(pane))?;
            let handle = match windows::Win32::System::DataExchange::GetClipboardData(13) {
                Ok(handle) => handle,
                Err(error) => {
                    CloseClipboard()?;
                    return Err(error);
                }
            };
            let memory = HGLOBAL(handle.0);
            let buffer = GlobalLock(memory).cast::<u16>();
            if buffer.is_null() {
                CloseClipboard()?;
                return Err(windows::core::Error::from_thread());
            }
            let size = windows::Win32::System::Memory::GlobalSize(memory) / 2;
            let data = std::slice::from_raw_parts(buffer, size);
            let text = data
                .iter()
                .position(|unit| *unit == 0)
                .ok_or_else(|| invalid_text("clipboard has no terminator"))
                .and_then(|end| {
                    String::from_utf16(&data[..end]).map_err(|e| invalid_text(e.to_string()))
                });
            windows::Win32::Foundation::SetLastError(windows::Win32::Foundation::WIN32_ERROR(0));
            let unlocked = GlobalUnlock(memory);
            let error = windows::Win32::Foundation::GetLastError();
            CloseClipboard()?;
            if error.0 != 0 {
                unlocked?;
            }
            text
        }
    }

    #[test]
    fn continuous_cross_file_copy_includes_exact_hidden_source_chunks() -> Result<(), String> {
        with_renderer(|state| {
            // SAFETY: The owned frame receives its native file-scope command on this STA.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::ALL_FILES)),
                    None,
                );
            }
            state.draw_rows()?;
            let (start, end, expected) = {
                let layouts = state.layouts.borrow();
                let first = layouts
                    .iter()
                    .find(|run| run.file == 0 && run.side && run.selectable)
                    .unwrap();
                let last = layouts
                    .iter()
                    .rev()
                    .find(|run| run.file == 1 && run.side && run.selectable)
                    .unwrap();
                let first_source = first.source_start.unwrap();
                let last_source = last.source_start.unwrap() + last.text.text().len() - last.body;
                let files = state.files.borrow();
                (
                    first.start + first.body,
                    last.start + last.text.text().len(),
                    format!(
                        "{}{}",
                        &files[0].new.text()[first_source..],
                        &files[1].new.text()[..last_source]
                    ),
                )
            };
            state.text_request(&TextRequest {
                presentation: state.presentation.get(),
                kind: TextRequestKind::Select(start, end),
                result: RefCell::new(None),
            })?;
            state.copy_selection()?;
            assert_eq!(
                continuous_clipboard_text(state.pane)?,
                expected,
                "cross-file source copy includes hidden context and exact CRLF with no header or separator"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_copy_refuses_atomically_then_copies_exact_empty_and_unterminated_sources(
    ) -> Result<(), String> {
        with_renderer(|state| {
            *state.files.borrow_mut() = [
                ("src/first.rs", "α\r\nend", None),
                (
                    "src/empty.rs",
                    "",
                    Some("Source error: fixture body unavailable"),
                ),
                ("src/last.rs", "😀\r\nfinish", None),
            ]
            .into_iter()
            .map(|(path, text, notice)| TextFile {
                path: path.into(),
                notice: notice.map(str::to_owned),
                old: TextSnapshot::new(String::new()),
                new: TextSnapshot::new(text.to_owned()),
                rows: Vec::new(),
            })
            .collect();
            state.set_file_scope(true)?;
            state.source_selection.replace(Some(SourceSelection {
                start: SourcePoint {
                    identity: ("src/first.rs".into(), String::new()),
                    offset: 0,
                },
                end: SourcePoint {
                    identity: ("src/last.rs".into(), String::new()),
                    offset: "😀\r\nfinish".len(),
                },
                side: true,
            }));
            put_clipboard(state.pane, "owned clipboard sentinel")?;
            state.copy_selection()?;
            let refused = continuous_clipboard_text(state.pane)?;
            let status = state.action_status_message.borrow().clone();
            state.files.borrow_mut()[1].notice = None;
            state.copy_selection()?;
            assert_eq!(
                (refused.as_str(), status.as_deref(), continuous_clipboard_text(state.pane)?),
                (
                    "owned clipboard sentinel",
                    Some("Copy refused: src/empty.rs: Source error: fixture body unavailable"),
                    "α\r\nend😀\r\nfinish".to_owned(),
                ),
                "unavailable intermediate source refuses visibly and atomically before exact source recovery"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_header_input_focuses_its_exact_file_and_single_scope_target() -> Result<(), String>
    {
        with_renderer(|state| {
            // SAFETY: The owned frame receives its native file-scope command on this STA.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::ALL_FILES)),
                    None,
                );
            }
            state.draw_rows()?;
            let top = state.sections.borrow()[1].top;
            state.set_scroll((top * state.dpi_y.get() as f32 / 96.0).round() as i32)?;
            state.draw_rows()?;
            let y = ((top + diff_layout::TEXT_PADDING) * state.dpi_y.get() as f32 / 96.0).round()
                as i32
                - state.scroll_y.get();
            let x = ((diff_layout::OVERVIEW_GUTTER + diff_layout::TEXT_PADDING)
                * state.dpi_x.get() as f32
                / 96.0)
                .round() as i32;
            state.pointer(WM_LBUTTONDOWN, WPARAM(0), LPARAM((x | y << 16) as isize))?;
            state.pointer(WM_LBUTTONUP, WPARAM(0), LPARAM((x | y << 16) as isize))?;
            // SAFETY: The owned frame receives its native Single file command on this STA.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::SINGLE_FILE)),
                    None,
                );
            }
            state.draw_rows()?;
            assert_eq!(
                state.files.borrow()[state.selected.get()].path,
                "src/other.rs",
                "a file header owns explicit focus and the return-to-Single file target"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_select_all_copies_only_the_focused_file_source_side() -> Result<(), String> {
        with_renderer(|state| {
            // SAFETY: The owned frame receives its native file-scope command on this STA.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::ALL_FILES)),
                    None,
                );
            }
            state.draw_rows()?;
            state.focus_file(1, false)?;
            state.draw_rows()?;
            put_clipboard(state.pane, "clipboard before focused source selection")?;
            state.select_all()?;
            state.copy_selection()?;
            assert_eq!(
                continuous_clipboard_text(state.pane)?,
                state.files.borrow()[1].new.text(),
                "Ctrl+A is the exact focused-file source side, not the aggregate document"
            );
            Ok(())
        })
    }

    #[test]
    fn cached_word_marks_follow_their_source_after_an_earlier_fold_expands(
    ) -> windows::core::Result<()> {
        use soda_ui_contract::{DisplayRow, SourceLine};

        let mut fixture = loading_follow_fixture(w!("SodaCachedWordMarks"))?;
        let state = &mut fixture.state;
        {
            let mut files = state.files.borrow_mut();
            files[0].rows[39].kind = RowKind::Insert;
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
        let requests = loading_follow_runtime(state);
        loading_follow_load_current(state, &requests)?;
        state.split.set(false);
        state.all_lines.set(false);
        state.replace_presentation()?;
        state.draw_rows()?;
        state.expand_fold(0)?;
        state.draw_rows()?;
        let layouts = state.layouts.borrow();
        let mut actual = Vec::new();
        let mut expected = Vec::new();
        for (side, word) in [(false, "17"), (true, "12")] {
            let run = layouts
                .iter()
                .find(|run| run.file == 1 && run.side == side && run.selectable)
                .unwrap();
            for range in &run.changed_words {
                actual.extend(
                    run.rectangles(range.start, range.end)?
                        .iter()
                        .map(|hit| (hit.left, hit.top, hit.width, hit.height)),
                );
            }
            let start = run.start + run.body + run.text.text()[run.body..].find(word).unwrap();
            expected.extend(
                run.rectangles(start, start + word.len())?
                    .iter()
                    .map(|hit| (hit.left, hit.top, hit.width, hit.height)),
            );
        }
        assert_eq!(actual, expected);
        Ok(())
    }

    #[test]
    fn unified_line_ending_context_keeps_old_source_selection() -> Result<(), String> {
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
            state.set_file_scope(true)?;
            // SAFETY: Commands target the fixture's owned frame on its STA.
            unsafe {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::SPLIT)), None);
            }
            state.draw_rows()?;
            state.active_side.set(false);
            state.select_all()?;
            // SAFETY: The same frame owns the current source selection.
            unsafe {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::UNIFIED)), None);
            }
            state.draw_rows()?;
            state.copy_selection()?;
            assert_eq!(
                (
                    state
                        .visible
                        .lock()
                        .unwrap()
                        .selection
                        .map(|selection| selection.side),
                    continuous_clipboard_text(state.pane)?,
                ),
                (Some(false), "same\n".to_owned())
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_old_source_selection_reprojects_shared_context_in_unified_view(
    ) -> Result<(), String> {
        with_renderer(|state| {
            state.set_file_scope(true)?;
            // SAFETY: Both mode commands are synchronous messages to the owned frame on its STA.
            unsafe {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::SPLIT)), None);
            }
            state.draw_rows()?;
            state.active_side.set(false);
            state.select_all()?;
            // SAFETY: The owned frame changes only its existing column mode on this STA.
            unsafe {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::UNIFIED)), None);
            }
            state.draw_rows()?;
            state.copy_selection()?;
            assert_eq!(
                (
                    state.visible.lock().unwrap().selection.map(|selection| selection.side),
                    continuous_clipboard_text(state.pane)?,
                ),
                (Some(false), state.files.borrow()[0].old.text().to_owned()),
                "same-content Unified layout reprojects shared old context and preserves exact old source copy"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_pointer_selection_and_unpressed_move_preserve_exact_unicode_source(
    ) -> Result<(), String> {
        with_renderer(|state| {
            state.set_file_scope(true)?;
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
                                run.file == 0
                                    && run.side == side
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
                        .source_selection
                        .borrow()
                        .clone()
                        .ok_or_else(|| invalid_text("source selection was not retained"))?;
                    assert_eq!(
                        selection.side, side,
                        "pointer selection must remain bound to its source column"
                    );
                    assert_eq!(
                        state.copy_source_selection(&selection),
                        Ok(span.to_owned()),
                        "pointer selection must preserve exact Unicode source in side {side}, reverse {reverse}"
                    );
                    state.pointer(WM_MOUSEMOVE, WPARAM(0), packed(first))?;
                    let current = state.source_selection.borrow().clone().ok_or_else(|| {
                        invalid_text("unpressed move cleared the source selection")
                    })?;
                    assert_eq!(
                        (
                            &current.start.identity,
                            current.start.offset,
                            &current.end.identity,
                            current.end.offset,
                            current.side,
                        ),
                        (
                            &selection.start.identity,
                            selection.start.offset,
                            &selection.end.identity,
                            selection.end.offset,
                            selection.side,
                        ),
                        "an unpressed pointer move must retain the exact source endpoints"
                    );
                    assert_eq!(
                        state.copy_source_selection(&current),
                        Ok(span.to_owned()),
                        "an unpressed pointer move must preserve the exact source selection in side {side}, reverse {reverse}"
                    );
                }
            }
            Ok(())
        })
    }

    #[test]
    fn continuous_click_in_unmeasured_main_area_is_not_fatal() -> Result<(), String> {
        with_renderer(|state| {
            state.files.borrow_mut().clear();
            state.layouts.replace(Rc::default());
            state.sections.borrow_mut().clear();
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
    fn continuous_source_rectangles_clip_and_restore_after_scroll() -> Result<(), String> {
        with_renderer(|state| {
            state.set_file_scope(true)?;
            state.draw_rows()?;
            let (start, end) = {
                let visible = state.visible.lock().unwrap();
                let body = visible
                    .bodies
                    .iter()
                    .find(|body| body.file == 0 && body.side)
                    .ok_or_else(|| invalid_text("visible source body is missing"))?;
                (body.start, body.start + "let ".len())
            };
            state.select(start, end, true)?;
            state.draw_rows()?;
            let presentation = state.presentation.get();
            let rectangles = |state: &State| -> windows::core::Result<Vec<f64>> {
                let TextReply::Rectangles(rectangles) = state.text_request(&TextRequest {
                    presentation,
                    kind: TextRequestKind::Rectangles(start, end),
                    result: RefCell::new(None),
                })?
                else {
                    return Err(unsupported());
                };
                Ok(rectangles)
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
            assert!(initial.chunks_exact(4).all(|rect| {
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
            let selection = state
                .source_selection
                .borrow()
                .clone()
                .ok_or_else(|| invalid_text("source selection was lost during scroll"))?;
            assert_eq!(
                state.copy_source_selection(&selection),
                Ok("\tlet".to_owned()),
                "scroll restoration must preserve exact selected source"
            );
            Ok(())
        })
    }

    #[test]
    fn continuous_sidebar_drag_preserves_selection_and_dpi_scale() -> Result<(), String> {
        with_renderer(|state| {
            state.set_file_scope(true)?;
            state.draw_rows()?;
            let (start, end) = {
                let visible = state.visible.lock().unwrap();
                let body = visible
                    .bodies
                    .iter()
                    .find(|body| body.file == 0 && body.side)
                    .ok_or_else(|| invalid_text("visible source body is missing"))?;
                (body.start, body.start + "\tlet".len())
            };
            state.select(start, end, true)?;
            state.draw_rows()?;
            let selection = state
                .source_selection
                .borrow()
                .clone()
                .ok_or_else(|| invalid_text("source selection was not retained"))?;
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
            assert_eq!(
                state.copy_source_selection(&selection),
                Ok("\tlet".to_owned()),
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
            assert_eq!(
                state.copy_source_selection(&selection),
                Ok("\tlet".to_owned()),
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
    fn continuous_change_navigation_uses_the_focused_file_row_not_the_first_duplicate(
    ) -> Result<(), String> {
        with_renderer(|state| {
            // SAFETY: The owned frame receives only its existing scope and context commands on this STA.
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::ALL_FILES)),
                    None,
                );
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::ALL)), None);
            }
            state.draw_rows()?;
            state.focus_file(1, false)?;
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
            // SAFETY: The owned clipboard allocation is length-checked while locked and released before comparison.
            unsafe {
                OpenClipboard(Some(state.pane))?;
                let handle = windows::Win32::System::DataExchange::GetClipboardData(13)?;
                let memory = HGLOBAL(handle.0);
                let buffer = GlobalLock(memory).cast::<u16>();
                if buffer.is_null() {
                    CloseClipboard()?;
                    return Err(windows::core::Error::from_thread());
                }
                let count = source.encode_utf16().count();
                assert!(windows::Win32::System::Memory::GlobalSize(memory) >= (count + 1) * 2);
                let copied = String::from_utf16(std::slice::from_raw_parts(buffer, count))
                    .map_err(|e| invalid_text(e.to_string()))?;
                windows::Win32::Foundation::SetLastError(windows::Win32::Foundation::WIN32_ERROR(
                    0,
                ));
                let unlocked = GlobalUnlock(memory);
                let unlock_error = windows::Win32::Foundation::GetLastError();
                CloseClipboard()?;
                if unlock_error.0 != 0 {
                    unlocked?;
                }
                assert_eq!(copied, source);
            }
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
            SendMessageW(
                state.toolbar,
                TB_BUTTONSTRUCTSIZE,
                Some(WPARAM(std::mem::size_of::<TBBUTTON>())),
                None,
            );
            let buttons: Vec<TBBUTTON> = shell::TOOLBAR
                .iter()
                .filter(|(id, _)| *id != 0)
                .map(|(id, _)| TBBUTTON {
                    idCommand: *id as i32,
                    fsState: TBSTATE_ENABLED as u8,
                    fsStyle: BTNS_BUTTON as u8,
                    ..Default::default()
                })
                .collect();
            assert_ne!(
                SendMessageW(
                    state.toolbar,
                    TB_ADDBUTTONSW,
                    Some(WPARAM(buttons.len())),
                    Some(LPARAM(buttons.as_ptr() as isize))
                )
                .0,
                0
            );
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
        assert!(recovery_events.chunks_exact(2).all(|episode| {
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
                source_details: true,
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
                source_details: true,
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
    fn native_word_boundaries_accept_measured_143286_utf16_workload() -> windows::core::Result<()> {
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
            .nth(1005)
            .ok_or_else(|| invalid_text("measured Word fixture line 1006 was missing"))?;
        assert_eq!(source.len(), 143_286);
        assert_eq!(source.encode_utf16().count(), 143_286);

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
}
