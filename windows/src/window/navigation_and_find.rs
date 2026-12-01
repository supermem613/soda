use super::*;

impl State {
    pub(super) fn navigate_file(&self, forward: bool) -> windows::core::Result<()> {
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

    pub(super) fn land_first_change(&self) -> windows::core::Result<bool> {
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

    pub(super) fn change_destinations(
        &self,
    ) -> windows::core::Result<(Option<usize>, Option<usize>)> {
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

    pub(super) fn navigate_change(&self, forward: bool) -> windows::core::Result<()> {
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

    pub(super) fn install_find_input_subclass(&self) {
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

    pub(super) fn is_find_control(&self, hwnd: HWND) -> bool {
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

    pub(super) fn handle_find_escape(&self, message: &MSG) -> bool {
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

    pub(super) fn selected_single_line_for_find(&self) -> windows::core::Result<Option<String>> {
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

    pub(super) fn first_visible_row_index(&self) -> Option<usize> {
        let paint = self.measured_paint.borrow();
        let paint = paint.as_ref()?;
        let offset = self.scroll_y.get() as f32 * 96.0 / self.dpi_y.get() as f32;
        let first = paint.rows.partition_point(|row| row.bottom <= offset);
        paint.rows[first..].iter().find_map(|row| match row.kind {
            RowPaintKind::Source { row_index, .. } => Some(row_index),
            _ => None,
        })
    }

    pub(super) fn sync_find_controls(&self) -> windows::core::Result<()> {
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

    pub(super) fn sync_find_matches_for_presentation(&self) -> windows::core::Result<()> {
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

    pub(super) fn open_find_bar(&self) -> windows::core::Result<()> {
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

    pub(super) fn close_find_bar(&self) -> windows::core::Result<()> {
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

    pub(super) fn on_find_query_changed(&self) -> windows::core::Result<()> {
        if self.suppress_find_input_change.get() || self.chrome.find_input.is_invalid() {
            return Ok(());
        }
        let query = self.action_edit_text(self.chrome.find_input)?;
        self.find.borrow_mut().query = query;
        self.recompute_find(true)
    }

    pub(super) fn toggle_find_case(&self) -> windows::core::Result<()> {
        {
            let mut find = self.find.borrow_mut();
            find.case_sensitive = !find.case_sensitive;
        }
        self.recompute_find(true)
    }

    pub(super) fn recompute_find(&self, jump_to_match: bool) -> windows::core::Result<()> {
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

    pub(super) fn navigate_find(&self, forward: bool) -> windows::core::Result<()> {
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

    pub(super) fn jump_to_active_find_match(&self) -> windows::core::Result<()> {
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

    pub(super) fn change_targets(&self) -> windows::core::Result<ChangeTargets> {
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

    pub(super) fn source_row_at_screen_point(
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

    pub(super) fn mutable_file_available(&self) -> (bool, bool) {
        let mutable_source = self.live.is_some()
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

    pub(super) fn context_menu(&self, position: LPARAM) -> windows::core::Result<()> {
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

    pub(super) fn tree_context_menu(&self, position: LPARAM) -> windows::core::Result<()> {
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

    pub(super) fn layout_search_actions(&self) -> windows::core::Result<()> {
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

    pub(super) fn install_tooltips(
        &self,
        cleanup: Rc<RefCell<Option<String>>>,
    ) -> windows::core::Result<()> {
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

    pub(super) fn toolbar_tooltip(&self, command: usize) -> windows::core::Result<String> {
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

    pub(super) fn control_tooltip(&self, command: usize) -> windows::core::Result<String> {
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

    pub(super) fn describe_tooltip(&self, lparam: LPARAM) -> windows::core::Result<()> {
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
}
