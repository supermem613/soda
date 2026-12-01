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

    fn push_menu_label(&mut self, label: std::rc::Rc<MenuLabel>) {
        self.menu_labels.push(label);
    }

    pub unsafe fn menu_surface(&self, menu: HMENU, color: COLORREF) -> windows::core::Result<()> {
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
                let icon =
                    CreateIconFromResourceEx(image, true, 0x00030000, size, size, LR_DEFAULTCOLOR)?;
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
    chrome.push_menu_label(data);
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

unsafe fn draw_copy_icon(dc: HDC, rect: &RECT, color: COLORREF, background: COLORREF, scale: f32) {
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
            let pill_w =
                (badge_ext.cx + (10.0 * scale).round() as i32).max((18.0 * scale).round() as i32);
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

mod chrome_draw;
pub(super) use chrome_draw::*;
