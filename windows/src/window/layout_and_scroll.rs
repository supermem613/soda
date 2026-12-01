use super::*;

impl State {
    pub(super) fn document_identity(&self, index: usize) -> Option<(String, String)> {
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

    pub(super) fn document_owner(&self) -> DocumentOwner {
        DocumentOwner {
            source: self.live_source_identity.borrow().clone(),
            binding: self.live_binding_revision.get(),
            inventory: self.live_inventory_revision.get(),
        }
    }

    pub(super) fn focus_file(&self, index: usize) -> windows::core::Result<()> {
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

    pub(super) fn source_navigation_target(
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

    pub(super) fn visual_rows_for(&self, index: usize, file: &TextFile) -> Vec<VisualRow> {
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

    pub(super) fn expand_fold(&self, index: usize) -> windows::core::Result<()> {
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

    pub(super) fn fold_key(&self, key: u16) -> windows::core::Result<()> {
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

    pub(super) fn apply_theme(&self) -> windows::core::Result<()> {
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

    pub(super) fn start_refresh_spinner(&self) -> windows::core::Result<()> {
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

    pub(super) fn advance_refresh_spinner(&self) -> windows::core::Result<()> {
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

    pub(super) fn stop_refresh_spinner(&self) -> windows::core::Result<()> {
        if !self.refresh_loading.replace(false) {
            return Ok(());
        }
        unsafe {
            let _ = KillTimer(Some(self.frame), REFRESH_SPINNER_TIMER_ID);
            InvalidateRect(Some(self.toolbar), None, false).ok()?;
        }
        Ok(())
    }

    pub(super) fn record_normal_rect(&self) {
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

    pub(super) fn persist_placement(&self, placement: WindowPlacement) {
        if let Some(save) = self.placement_saver.as_ref() {
            if let Err(error) = save(placement) {
                let _ = (self.diagnostic)(&format!(
                    "native vdiff window placement save failed: {error}"
                ));
            }
        }
    }

    pub(super) fn reset_window_position(&self) -> windows::core::Result<()> {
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

    pub(super) fn source_command_enabled(&self, command: usize) -> bool {
        match command {
            shell::REFRESH => self.live.is_some() && !self.live_loading.get(),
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

    pub(super) fn navigate_source(&self, forward: bool) -> windows::core::Result<()> {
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

    pub(super) fn update_control_font(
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

    pub(super) fn max_scroll(&self) -> i32 {
        (self.content_height.get() - self.page_height.get()).max(0)
    }

    pub(super) fn set_scroll(&self, position: i32) -> windows::core::Result<()> {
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

    pub(super) fn update_scrollbar(&self) -> windows::core::Result<()> {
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

    pub(super) fn scroll_command(&self, command: u16) -> windows::core::Result<()> {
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

    pub(super) fn wheel(&self, delta: i32) -> windows::core::Result<()> {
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

    pub(super) fn resize(&self, frame: HWND) -> windows::core::Result<()> {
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

    pub(super) fn measurement_file(
        &self,
        previous: Option<&MeasuredPaint>,
    ) -> Option<Rc<TextFile>> {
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
    pub(super) fn visible_text(&self) -> String {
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

    pub(super) fn sidebar_pointer(
        &self,
        message: u32,
        lparam: LPARAM,
    ) -> windows::core::Result<()> {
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
}
