use super::*;

impl State {
    pub(super) fn has_action_owner(&self) -> bool {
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

    pub(super) fn action_owner(&self) -> Option<NativeActionOwner> {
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

    pub(super) fn review_text(&self, text: &str) -> windows::core::Result<()> {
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

    pub(super) fn sync_inline_edit_position(&self) -> windows::core::Result<()> {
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

    pub(super) fn send_review(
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

    pub(super) fn open_blame_drawer(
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

    pub(super) fn close_blame_drawer(&self) -> windows::core::Result<()> {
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

    pub(super) fn open_inline_composer_for_line(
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

    pub(super) fn open_inline_composer_for_range(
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

    pub(super) fn open_inline_reply_composer(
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

    pub(super) fn open_inline_composer_for_selection(&self) -> windows::core::Result<()> {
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

    pub(super) fn close_inline_composer(&self) -> windows::core::Result<()> {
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

    pub(super) fn submit_inline_composer(&self) -> windows::core::Result<()> {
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

    pub(super) fn dispatch_inline_hit(&self, action: InlineHitAction) -> windows::core::Result<()> {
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

    pub(super) fn revert_chunk_at_context_row(&self) -> windows::core::Result<()> {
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

    pub(super) fn apply_review_results(&self) -> windows::core::Result<()> {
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

    pub(super) fn inspect_actions(&self) -> windows::core::Result<()> {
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
        if let (Some(live), Some(owner)) = (self.live.as_ref(), self.action_owner()) {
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

    pub(super) fn set_action_status(&self, text: &str) -> windows::core::Result<()> {
        self.action_status_message.replace(Some(text.to_owned()));
        self.publish_shell_status()?;
        self.resize(self.frame)?;
        (self.diagnostic)(&format!("native action: {text}")).map_err(invalid_text)
    }

    pub(super) fn status_height(&self, width: i32) -> windows::core::Result<i32> {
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

    pub(super) fn measure_status_message(
        &self,
        width: i32,
        text: &str,
    ) -> windows::core::Result<i32> {
        self.record_render_work(|work| work.status_layouts += 1);
        unsafe { shell::status_message_height(self.action_label, width, text) }
    }

    pub(super) fn footer_presentation(&self) -> windows::core::Result<shell::FooterPresentation> {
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

    pub(super) fn publish_shell_status(&self) -> windows::core::Result<()> {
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

    pub(super) fn apply_action_results(&self) -> windows::core::Result<()> {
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

    pub(super) fn run_merge_transaction_command(
        &self,
        is_continue: bool,
    ) -> windows::core::Result<()> {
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

    pub(super) fn open_file_action(&self, prompt: NativeActionPrompt) -> windows::core::Result<()> {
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

    pub(super) fn show_file_action(&self) -> windows::core::Result<()> {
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

    pub(super) fn has_dirty_conflict_draft(&self) -> bool {
        self.conflict_draft
            .borrow()
            .as_ref()
            .is_some_and(crate::conflict_draft::ConflictDraft::is_dirty)
    }

    pub(super) fn confirm_discard_dirty_conflict_draft(&self, action_label: &str) -> bool {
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

    pub(super) fn sync_stage_button_state(&self) {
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

    pub(super) fn set_merge_preview_text(
        &self,
        text: &str,
        editable: bool,
    ) -> windows::core::Result<()> {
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

    pub(super) fn toggle_manual_merge_edit(&self) -> windows::core::Result<()> {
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

    pub(super) fn stage_merge_pick(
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

    pub(super) fn undo_merge_draft(&self) -> windows::core::Result<()> {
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

    pub(super) fn discard_merge_draft(&self) -> windows::core::Result<()> {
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

    pub(super) fn close_action_input(&self) -> windows::core::Result<bool> {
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

    pub(super) fn close_action_input_force(&self) -> windows::core::Result<()> {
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

    pub(super) fn add_merge_choice(&self, combo: HWND, label: &str) -> windows::core::Result<()> {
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

    pub(super) fn selected_merge_target(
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

    pub(super) fn publish_three_pane_preview(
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

    pub(super) fn update_merge_preview(&self) -> windows::core::Result<()> {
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

    pub(super) fn action_edit_text(&self, control: HWND) -> windows::core::Result<String> {
        // SAFETY: The owned EDIT string is copied into a length-sized UTF-16 buffer.
        unsafe {
            let length = GetWindowTextLengthW(control);
            let mut value = vec![0u16; length as usize + 1];
            let copied = GetWindowTextW(control, &mut value);
            String::from_utf16(&value[..copied as usize])
                .map_err(|error| invalid_text(error.to_string()))
        }
    }

    pub(super) fn apply_file_action(&self) -> windows::core::Result<()> {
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
}
