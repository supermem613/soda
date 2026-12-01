use super::*;

pub(in crate::window) unsafe fn control_color(dc: HDC, surface: bool, palette: Palette) -> isize {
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

pub(super) unsafe fn menu_label<'a>(data: usize) -> &'a MenuLabel {
    // SAFETY: The frame retains Chrome's stable label allocation through menu destruction.
    unsafe { &*(data as *const MenuLabel) }
}

pub(in crate::window) unsafe fn menu_character(
    menu: HMENU,
    key: u16,
) -> windows::core::Result<LRESULT> {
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

pub(super) unsafe fn with_menu_font<T>(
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

pub(in crate::window) unsafe fn measure_menu(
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

pub(in crate::window) unsafe fn draw_menu(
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
            rect.left +=
                ((data.leading_inset_dips * windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) + 48)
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

pub(in crate::window) unsafe fn draw_menu_border(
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
pub(in crate::window) unsafe fn populate_toolbar(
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
                return Err(super::super::invalid_text(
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
                return Err(super::super::invalid_text(
                    "native toolbar button allocation failed",
                ));
            }
        }
        Ok(())
    }
}

pub(in crate::window) unsafe fn layout_toolbar(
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
                super::super::invalid_text("native toolbar lacks its theme/flexible-space boundary")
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
                super::super::invalid_text("native icon size exceeds its Win32 coordinate range")
            })?;
        if SendMessageW(
            toolbar,
            TB_SETBUTTONSIZE,
            None,
            Some(LPARAM(((icon_width as isize) << 16) | icon_width as isize)),
        )
        .0 == 0
        {
            return Err(super::super::invalid_text(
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
                return Err(super::super::invalid_text("native icon layout failed"));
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
            return Err(super::super::invalid_text(
                "native reviewed icon layout failed",
            ));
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
                super::super::invalid_text("native copy-all icon exceeds its coordinate range")
            })?,
            fsStyle: BTNS_SHOWTEXT as u8,
            ..Default::default()
        };
        if SendMessageW(
            toolbar,
            TB_SETBUTTONINFOW,
            Some(WPARAM(super::super::COPY_ALL_NOTES_COMMAND)),
            Some(LPARAM(&copy_all_button as *const _ as isize)),
        )
        .0 == 0
        {
            return Err(super::super::invalid_text(
                "native copy-all label measurement failed",
            ));
        }
        // Measure the whole counter so large change counts keep their space.
        let counter = TBBUTTONINFOW {
            cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
            dwMask: TBIF_SIZE | TBIF_STYLE,
            cx: u16::try_from(position_size.cx + i32::from(icon_width) / 2).map_err(|_| {
                super::super::invalid_text("native change position exceeds its coordinate range")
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
            return Err(super::super::invalid_text(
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
                Err(super::super::invalid_text(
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
                Err(super::super::invalid_text(
                    "native toolbar measurement failed",
                ))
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
            return Err(super::super::invalid_text(
                "native toolbar flexible space reset failed",
            ));
        }
        for command in [
            REVIEWED,
            super::super::COPY_ALL_NOTES_COMMAND,
            super::super::PREVIOUS_CHANGE_COMMAND,
            CHANGE_POSITION,
            super::super::NEXT_CHANGE_COMMAND,
            super::super::PREVIOUS_FILE_COMMAND,
            super::super::NEXT_FILE_COMMAND,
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
                    super::super::PREVIOUS_FILE_COMMAND
                        | super::super::NEXT_FILE_COMMAND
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
                super::super::PREVIOUS_CHANGE_COMMAND,
                CHANGE_POSITION,
                super::super::NEXT_CHANGE_COMMAND,
            ] {
                set_hidden(command, true)?;
            }
        }
        if measure(TOOLBAR.len() - 1)?.right > client.right {
            set_hidden(super::super::COPY_ALL_NOTES_COMMAND, true)?;
        }
        if measure(TOOLBAR.len() - 1)?.right > client.right {
            set_hidden(REVIEWED, true)?;
        }
        let minimum_width = measure(TOOLBAR.len() - 1)?.right;
        let size = (client.right - minimum_width).max(0);
        space.cx = u16::try_from(size).map_err(|_| {
            super::super::invalid_text("native toolbar width exceeds its Win32 coordinate range")
        })?;
        if SendMessageW(
            toolbar,
            TB_SETBUTTONINFOW,
            Some(WPARAM(spacer)),
            Some(LPARAM(&space as *const _ as isize)),
        )
        .0 == 0
        {
            return Err(super::super::invalid_text("native toolbar layout failed"));
        }
        Ok(minimum_width)
    }
}

pub(super) fn blend_color(from: COLORREF, to: COLORREF, factor: f32) -> COLORREF {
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

pub(in crate::window) fn refresh_pulse_colors(
    theme: Theme,
    phase: u8,
) -> (COLORREF, COLORREF, COLORREF) {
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

pub(in crate::window) struct ToolbarDrawState<'a> {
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

pub(in crate::window) unsafe fn toolbar_draw(
    draw: &NMCUSTOMDRAW,
    state: ToolbarDrawState<'_>,
) -> isize {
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
        let copy_all_active =
            command == super::super::COPY_ALL_NOTES_COMMAND && open_note_count > 0;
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
            let font = HFONT(SendMessageW(draw.hdr.hwndFrom, WM_GETFONT, None, None).0 as *mut _);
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
        if command == super::super::COPY_ALL_NOTES_COMMAND {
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

pub(in crate::window) fn is_icon(command: usize) -> bool {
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
            | super::super::PREVIOUS_FILE_COMMAND
            | super::super::NEXT_FILE_COMMAND
            | super::super::PREVIOUS_CHANGE_COMMAND
            | super::super::NEXT_CHANGE_COMMAND
    )
}

pub(super) const MENU_CHECK: usize = usize::MAX;
pub(super) const FILE_ICON: usize = usize::MAX - 1;
pub(super) const FOLDER_ICON: usize = usize::MAX - 2;
pub(super) const BRANCH_ICON: usize = usize::MAX - 3;
pub(in crate::window) const SEARCH_ICON: usize = usize::MAX - 4;

pub(in crate::window) unsafe fn application_icon() -> windows::core::Result<HICON> {
    let image = icon_image(include_bytes!("../../../assets/app-dark.ico"), 32)?;
    // SAFETY: The bundled ICO owns these bytes. The caller owns the returned icon.
    unsafe { CreateIconFromResourceEx(image, true, 0x00030000, 32, 32, LR_DEFAULTCOLOR) }
}

pub(super) fn icon_asset(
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
        return Err(super::super::invalid_text(
            "native icon palette has no bundled image",
        ));
    };
    macro_rules! asset {
        ($name:literal) => {
            [
                include_bytes!(concat!("../../../assets/", $name, "-dark.ico")).as_slice(),
                include_bytes!(concat!("../../../assets/", $name, "-light.ico")).as_slice(),
                include_bytes!(concat!("../../../assets/", $name, "-muted-dark.ico")).as_slice(),
                include_bytes!(concat!("../../../assets/", $name, "-muted-light.ico")).as_slice(),
            ][tone]
        };
    }
    Ok(match command {
        CHANGES => asset!("changes"),
        ALL => asset!("all-lines"),
        UNIFIED => asset!("unified"),
        SPLIT => asset!("split"),
        super::super::PREVIOUS_CHANGE_COMMAND => asset!("arrow-up"),
        super::super::NEXT_CHANGE_COMMAND => asset!("arrow-down"),
        super::super::PREVIOUS_FILE_COMMAND => asset!("arrow-left"),
        super::super::NEXT_FILE_COMMAND => asset!("arrow-right"),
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
        _ => {
            return Err(super::super::invalid_text(
                "native command has no bundled icon",
            ))
        }
    })
}

pub(super) fn icon_image(asset: &[u8], size: i32) -> windows::core::Result<&[u8]> {
    let invalid = || super::super::invalid_text("native bundled ICO directory is invalid");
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
        let length = u32::from_le_bytes(entry[8..12].try_into().map_err(|_| invalid())?) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().map_err(|_| invalid())?) as usize;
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

pub(in crate::window) unsafe fn draw_icon(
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

pub(in crate::window) fn shortcut_command(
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
        0xdc if ctrl => super::super::SPLIT_COMMAND,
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
                super::super::PREVIOUS_CHANGE_COMMAND
            } else {
                super::super::NEXT_CHANGE_COMMAND
            }
        }
        key if key == VK_UP.0 as usize && alt => super::super::PREVIOUS_FILE_COMMAND,
        key if key == VK_DOWN.0 as usize && alt => super::super::NEXT_FILE_COMMAND,
        key if key == VK_LEFT.0 as usize && alt => PREVIOUS_SOURCE,
        key if key == VK_RIGHT.0 as usize && alt => NEXT_SOURCE,
        _ => return None,
    };
    Some(command)
}

pub(in crate::window) unsafe fn shortcut(message: &MSG, frame: HWND) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    // SAFETY: The publishing STA dispatches its live MSG to its owned frame without retaining pointers.
    unsafe {
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        let alt = GetKeyState(VK_MENU.0 as i32) < 0;
        let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
        let Some(command) = shortcut_command(message.message, message.wParam.0, ctrl, alt, shift)
        else {
            return false;
        };
        SendMessageW(frame, WM_COMMAND, Some(WPARAM(command)), Some(LPARAM(0)));
        true
    }
}
