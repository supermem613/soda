use crossterm::event::{KeyCode, KeyEvent};
use soda_ui_contract::{
    build_three_pane_preview, find_chunk_span_at_row, ConflictDraft, NativeActionContext,
    NativeActionResult, NativeContextAction, NativeFileAction, NativeInlineNotesSnapshot,
    NativeNoteRange, NativeNoteSide, NativeStagedPick, TextFile, ThreePanePreview, VisualRow,
};

use crate::review_export::{ReviewAnchor, ReviewTaskStatus};
use crate::review_native_session::SourceIdentity;
use crate::review_tdiff::sanitize_terminal_text;
use crate::review_tdiff_interactive::app::{
    project_offline_notes, source_picker_item, PendingConfirmAction, SourcePickerItem, TdiffApp,
    TdiffModal,
};

impl TdiffApp {
    pub(super) fn open_source_picker(&mut self) {
        if self.captured_files.is_some() {
            self.set_error("soda: captured input has no history sources.");
            return;
        }
        if let Err(error) = self.session.refresh_history_catalogue() {
            self.set_error(error.to_string());
            return;
        }
        let snapshot = self.session.snapshot();
        if !snapshot.history_selector && snapshot.sources.is_empty() {
            self.set_error("soda: no history sources available for this view.");
            return;
        }
        let mut items = vec![SourcePickerItem {
            identity: SourceIdentity::WorkingSet,
            label: "Working Set (pending changes)".to_owned(),
            detail: "live".to_owned(),
        }];
        let mut selected = 0;
        for source in &snapshot.sources {
            let item = source_picker_item(source);
            if snapshot.source_identity == item.identity {
                selected = items.len();
            }
            items.push(item);
        }
        self.modal = Some(TdiffModal::SourcePicker { items, selected });
        self.dirty = true;
    }

    pub(super) fn open_assign_picker(&mut self) {
        let context = match self.inspect_actions_or_error() {
            Some(ctx) => ctx,
            None => return,
        };
        let choices = if context.available_changelists.is_empty() {
            vec!["default".to_owned()]
        } else {
            context.available_changelists.clone()
        };
        let selected = choices
            .iter()
            .position(|cl| cl != &context.changelist)
            .unwrap_or(0);
        self.modal = Some(TdiffModal::AssignPicker {
            context: Box::new(context),
            choices,
            selected,
            custom_input: String::new(),
            editing_custom: false,
        });
        self.dirty = true;
    }

    pub(super) fn open_chunk_picker(&mut self) {
        let context = match self.inspect_actions_or_error() {
            Some(ctx) => ctx,
            None => return,
        };
        let choices = if context.available_changelists.is_empty() {
            vec!["default".to_owned()]
        } else {
            context.available_changelists.clone()
        };
        let selected = choices
            .iter()
            .position(|cl| cl != &context.changelist)
            .unwrap_or(0);
        let default_line = self.cursor_new_line_number().unwrap_or(1).to_string();
        self.modal = Some(TdiffModal::ChunkPicker {
            context: Box::new(context),
            choices,
            selected,
            custom_input: String::new(),
            line_input: default_line,
            focus_field: 0,
        });
        self.dirty = true;
    }

    pub(super) fn open_confirm_file_action(&mut self, action: NativeFileAction) {
        let context = match self.inspect_actions_or_error() {
            Some(ctx) => ctx,
            None => return,
        };
        let (title, body) = match &action {
            NativeFileAction::Revert => (
                "Confirm Revert File".to_owned(),
                format!("Revert all local changes in {}?", context.file),
            ),
            NativeFileAction::RevertChangelist => (
                "Confirm Revert Changelist".to_owned(),
                format!(
                    "Revert changelist '{}' ({} file(s))?",
                    context.changelist,
                    context.changelist_files.len()
                ),
            ),
            NativeFileAction::SubmitChangelist => (
                "Confirm Submit Changelist".to_owned(),
                format!(
                    "Submit changelist '{}' ({} file(s))?",
                    context.changelist,
                    context.changelist_files.len()
                ),
            ),
            _ => (
                "Confirm Action".to_owned(),
                "Apply review action?".to_owned(),
            ),
        };
        self.modal = Some(TdiffModal::Confirm {
            title,
            body,
            pending: PendingConfirmAction::FileAction {
                context: Box::new(context),
                action,
            },
        });
        self.dirty = true;
    }

    pub(super) fn open_confirm_revert_chunk(&mut self) {
        let context = match self.inspect_actions_or_error() {
            Some(ctx) => ctx,
            None => return,
        };
        let Some(file) = self.files.get(self.selected_index) else {
            return;
        };
        let effective = TextFile {
            path: file.path.clone(),
            status: file.status,
            notice: file.notice.clone(),
            old: file.old.clone(),
            new: file.new.clone(),
            rows: self.cache.effective_rows.clone(),
        };
        let Some(row_idx) = self.visual_to_file_row(self.cursor_row) else {
            self.set_error("Move cursor onto a changed chunk to revert it.");
            return;
        };
        let Some(span) = find_chunk_span_at_row(&effective, row_idx) else {
            self.set_error("Cursor is on an unchanged context line; move onto a changed hunk.");
            return;
        };
        self.modal = Some(TdiffModal::Confirm {
            title: "Confirm Revert Chunk".to_owned(),
            body: format!(
                "Revert chunk in {} (old lines {}..{}, new lines {}..{})?",
                context.file,
                span.old_start + 1,
                span.old_end,
                span.new_start + 1,
                span.new_end,
            ),
            pending: PendingConfirmAction::FileAction {
                context: Box::new(context),
                action: NativeFileAction::RevertChunk {
                    old_start: span.old_start,
                    old_end: span.old_end,
                    new_start: span.new_start,
                    new_end: span.new_end,
                },
            },
        });
        self.dirty = true;
    }

    pub(super) fn open_confirm_merge_tx(&mut self, is_continue: bool) {
        let Some(tx) = self.merge_transaction.clone() else {
            self.set_error("No active merge transaction.");
            return;
        };
        let (title, body, action) = if is_continue {
            (
                "Continue Merge Transaction".to_owned(),
                format!(
                    "Continue merge for {} (remaining conflicts: {})?",
                    tx.target_ref, tx.remaining_conflicts
                ),
                NativeFileAction::ContinueMerge {
                    transaction_id: tx.id,
                },
            )
        } else {
            (
                "Abort Merge Transaction".to_owned(),
                format!("Abort active merge transaction for {}?", tx.target_ref),
                NativeFileAction::AbortMerge {
                    transaction_id: tx.id,
                },
            )
        };
        self.modal = Some(TdiffModal::Confirm {
            title,
            body,
            pending: PendingConfirmAction::MergeTransaction { action },
        });
        self.dirty = true;
    }

    pub(super) fn open_blame(&mut self, old: bool) {
        if self.captured_files.is_some() {
            self.set_error("soda: captured source has no repository attribution.");
            return;
        }
        let Some(file) = self.files.get(self.selected_index) else {
            return;
        };
        let old_text = file.old.text().to_owned();
        let new_text = file.new.text().to_owned();
        match self
            .session
            .review_context(&old_text, &new_text, NativeContextAction::Blame { old })
        {
            Ok(view) => {
                let side = if old { "Old" } else { "New" };
                let lines = view
                    .text
                    .replace("\r\n", "\n")
                    .lines()
                    .map(sanitize_terminal_text)
                    .collect();
                self.modal = Some(TdiffModal::Blame {
                    title: format!("Blame ({side}) — {}", file.path),
                    lines,
                    scroll: 0,
                });
                self.dirty = true;
            }
            Err(error) => self.set_error(error.to_string()),
        }
    }

    pub(super) fn open_conflict_resolver(&mut self) {
        let context = match self.inspect_actions_or_error() {
            Some(ctx) => ctx,
            None => return,
        };
        let Some(staged) = context.staged_conflict.clone() else {
            self.set_error("Selected file has no active merge conflict.");
            return;
        };
        let draft = ConflictDraft::new(
            context.file.clone(),
            context.changelist.clone(),
            context.revision.clone(),
            *staged,
        );
        let chunk_index = if context.merge_chunks.is_empty() {
            None
        } else {
            Some(0)
        };
        let chunk_id = chunk_index
            .and_then(|idx| context.merge_chunks.get(idx))
            .map(|chunk| chunk.id.as_str());
        let preview = build_three_pane_preview(&context, None, chunk_id).unwrap_or_else(|msg| {
            ThreePanePreview {
                heading: context.file.clone(),
                ours: msg.clone(),
                base: String::new(),
                theirs: String::new(),
                selected: msg,
            }
        });
        self.modal = Some(TdiffModal::ConflictResolver {
            context: Box::new(context),
            draft: Box::new(draft),
            chunk_index,
            preview,
            preview_scroll: 0,
        });
        self.dirty = true;
    }

    pub(super) fn open_note_compose(&mut self) {
        if self.selected_file().is_none() {
            return;
        }
        let range = self.cursor_note_range();
        self.modal = Some(TdiffModal::NoteCompose {
            range,
            body: String::new(),
        });
        self.dirty = true;
    }

    pub(super) fn open_note_reply(&mut self) {
        let threads = self.selected_file_threads();
        let Some(thread) = threads
            .get(self.selected_thread)
            .or_else(|| threads.first())
        else {
            self.set_error("No note threads on this file yet. Press n to add one.");
            return;
        };
        self.modal = Some(TdiffModal::NoteReply {
            thread_id: thread.id.clone(),
            body: String::new(),
        });
        self.dirty = true;
    }

    pub(super) fn resolve_selected_thread(&mut self) {
        let threads = self.selected_file_threads();
        let Some(thread_id) = threads
            .get(self.selected_thread)
            .or_else(|| threads.first())
            .map(|thread| thread.id.clone())
        else {
            self.set_error("No thread selected to resolve.");
            return;
        };
        if self.captured_files.is_some() {
            match self.captured_comments.set_status(
                &thread_id,
                ReviewTaskStatus::Resolved,
                None,
                "human",
            ) {
                Ok(_) => {
                    self.notes_snapshot = project_offline_notes(&self.captured_comments);
                    self.rebuild_tree_and_summaries();
                    self.rebuild_diff_cache();
                    self.set_status(format!("Resolved thread {thread_id}"));
                }
                Err(error) => self.set_error(error),
            }
            return;
        }
        self.apply_context_action(
            NativeContextAction::ResolveThread {
                thread: thread_id.clone(),
                message: None,
            },
            &format!("Resolved thread {thread_id}"),
        );
    }

    pub(super) fn abandon_selected_thread(&mut self) {
        let threads = self.selected_file_threads();
        let Some(thread_id) = threads
            .get(self.selected_thread)
            .or_else(|| threads.first())
            .map(|thread| thread.id.clone())
        else {
            self.set_error("No thread selected to abandon.");
            return;
        };
        if self.captured_files.is_some() {
            match self.captured_comments.set_status(
                &thread_id,
                ReviewTaskStatus::Abandoned,
                None,
                "human",
            ) {
                Ok(_) => {
                    self.notes_snapshot = project_offline_notes(&self.captured_comments);
                    self.rebuild_tree_and_summaries();
                    self.rebuild_diff_cache();
                    self.set_status(format!("Abandoned thread {thread_id}"));
                }
                Err(error) => self.set_error(error),
            }
            return;
        }
        self.apply_context_action(
            NativeContextAction::AbandonThread {
                thread: thread_id.clone(),
                reason: None,
            },
            &format!("Abandoned thread {thread_id}"),
        );
    }

    pub(super) fn export_unresolved_notes(&mut self) {
        if self.captured_files.is_some() {
            let count = self.captured_comments.open_count();
            self.set_status(format!("Unresolved notes: {count} (captured session)"));
            return;
        }
        let Some(file) = self.files.get(self.selected_index) else {
            return;
        };
        let old_text = file.old.text().to_owned();
        let new_text = file.new.text().to_owned();
        match self
            .session
            .review_context(&old_text, &new_text, NativeContextAction::CopyAllNotes)
        {
            Ok(view) => {
                let first_line = view.text.lines().next().unwrap_or("Exported notes");
                self.set_status(first_line.to_owned());
            }
            Err(error) => self.set_error(error.to_string()),
        }
    }

    fn apply_context_action(&mut self, action: NativeContextAction, success_message: &str) {
        let Some(file) = self.files.get(self.selected_index) else {
            return;
        };
        let old_text = file.old.text().to_owned();
        let new_text = file.new.text().to_owned();
        match self.session.review_context(&old_text, &new_text, action) {
            Ok(view) => {
                self.notes_snapshot = NativeInlineNotesSnapshot {
                    inline_threads: view.inline_threads,
                    open_note_count: view.open_note_count,
                    file_open_counts: view.file_open_counts,
                };
                self.rebuild_tree_and_summaries();
                self.rebuild_diff_cache();
                self.set_status(success_message.to_owned());
            }
            Err(error) => self.set_error(error.to_string()),
        }
    }

    fn inspect_actions_or_error(&mut self) -> Option<NativeActionContext> {
        if self.captured_files.is_some() {
            self.set_error("soda: captured input is read-only.");
            return None;
        }
        match self.session.inspect_file_actions() {
            Ok(context) => Some(context),
            Err(error) => {
                self.set_error(error.to_string());
                None
            }
        }
    }

    fn cursor_new_line_number(&self) -> Option<u64> {
        let visual = self.cache.visual_rows.get(self.cursor_row)?;
        match visual {
            VisualRow::Source {
                new: Some((_, line)),
                ..
            } => u64::try_from(line.number).ok(),
            VisualRow::Source {
                old: Some((_, line)),
                ..
            } => u64::try_from(line.number).ok(),
            _ => None,
        }
    }

    fn cursor_note_range(&self) -> NativeNoteRange {
        if let Some(VisualRow::Source { old, new }) = self.cache.visual_rows.get(self.cursor_row) {
            if let Some((_, line)) = new {
                let num = u64::try_from(line.number).unwrap_or(1);
                return NativeNoteRange {
                    side: NativeNoteSide::New,
                    start_line: num,
                    end_line: num,
                };
            }
            if let Some((_, line)) = old {
                let num = u64::try_from(line.number).unwrap_or(1);
                return NativeNoteRange {
                    side: NativeNoteSide::Old,
                    start_line: num,
                    end_line: num,
                };
            }
        }
        NativeNoteRange {
            side: NativeNoteSide::New,
            start_line: 1,
            end_line: 1,
        }
    }

    pub(super) fn handle_modal_key(&mut self, key: KeyEvent) {
        let Some(modal) = self.modal.take() else {
            return;
        };
        match modal {
            TdiffModal::SourcePicker {
                items,
                mut selected,
            } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {}
                KeyCode::Up | KeyCode::Char('k') => {
                    selected = selected.saturating_sub(1);
                    self.modal = Some(TdiffModal::SourcePicker { items, selected });
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if !items.is_empty() {
                        selected = (selected + 1).min(items.len() - 1);
                    }
                    self.modal = Some(TdiffModal::SourcePicker { items, selected });
                }
                KeyCode::Enter => {
                    if let Some(choice) = items.get(selected) {
                        let outcome = match &choice.identity {
                            SourceIdentity::Sidequest { name } => {
                                self.session.select_sidequest_source(name)
                            }
                            SourceIdentity::History { oid } => {
                                self.session.select_history_source(oid)
                            }
                            SourceIdentity::WorkingSet => {
                                self.session.restore_history_working_set()
                            }
                            SourceIdentity::Unspecified => return,
                        };
                        match outcome {
                            Ok(()) => {
                                if let Err(error) = self.sync_from_session() {
                                    self.set_error(error);
                                } else {
                                    self.expand_all_directories();
                                    self.set_status(format!("Switched source: {}", choice.label));
                                }
                            }
                            Err(error) => self.set_error(error.to_string()),
                        }
                    }
                }
                _ => self.modal = Some(TdiffModal::SourcePicker { items, selected }),
            },

            TdiffModal::AssignPicker {
                context,
                choices,
                mut selected,
                mut custom_input,
                mut editing_custom,
            } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Tab => {
                    editing_custom = !editing_custom;
                    self.modal = Some(TdiffModal::AssignPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        editing_custom,
                    });
                }
                KeyCode::Up if !editing_custom => {
                    selected = selected.saturating_sub(1);
                    self.modal = Some(TdiffModal::AssignPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        editing_custom,
                    });
                }
                KeyCode::Down if !editing_custom => {
                    if !choices.is_empty() {
                        selected = (selected + 1).min(choices.len() - 1);
                    }
                    self.modal = Some(TdiffModal::AssignPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        editing_custom,
                    });
                }
                KeyCode::Backspace if editing_custom => {
                    custom_input.pop();
                    self.modal = Some(TdiffModal::AssignPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        editing_custom,
                    });
                }
                KeyCode::Char(ch) if editing_custom => {
                    custom_input.push(ch);
                    self.modal = Some(TdiffModal::AssignPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        editing_custom,
                    });
                }
                KeyCode::Enter => {
                    let target_cl = if editing_custom && !custom_input.trim().is_empty() {
                        custom_input.trim().to_owned()
                    } else {
                        choices
                            .get(selected)
                            .cloned()
                            .unwrap_or_else(|| "default".to_owned())
                    };
                    let file = context.file.clone();
                    let action = NativeFileAction::Assign {
                        changelist: target_cl,
                        files: vec![file],
                    };
                    self.execute_native_action(&context, action);
                }
                _ => {
                    self.modal = Some(TdiffModal::AssignPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        editing_custom,
                    });
                }
            },

            TdiffModal::ChunkPicker {
                context,
                choices,
                mut selected,
                mut custom_input,
                mut line_input,
                mut focus_field,
            } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Tab => {
                    focus_field = (focus_field + 1) % 3;
                    self.modal = Some(TdiffModal::ChunkPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        line_input,
                        focus_field,
                    });
                }
                KeyCode::Up if focus_field == 0 => {
                    selected = selected.saturating_sub(1);
                    self.modal = Some(TdiffModal::ChunkPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        line_input,
                        focus_field,
                    });
                }
                KeyCode::Down if focus_field == 0 => {
                    if !choices.is_empty() {
                        selected = (selected + 1).min(choices.len() - 1);
                    }
                    self.modal = Some(TdiffModal::ChunkPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        line_input,
                        focus_field,
                    });
                }
                KeyCode::Backspace if focus_field == 1 => {
                    custom_input.pop();
                    self.modal = Some(TdiffModal::ChunkPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        line_input,
                        focus_field,
                    });
                }
                KeyCode::Char(ch) if focus_field == 1 => {
                    custom_input.push(ch);
                    self.modal = Some(TdiffModal::ChunkPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        line_input,
                        focus_field,
                    });
                }
                KeyCode::Backspace if focus_field == 2 => {
                    line_input.pop();
                    self.modal = Some(TdiffModal::ChunkPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        line_input,
                        focus_field,
                    });
                }
                KeyCode::Char(ch) if focus_field == 2 && ch.is_ascii_digit() => {
                    line_input.push(ch);
                    self.modal = Some(TdiffModal::ChunkPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        line_input,
                        focus_field,
                    });
                }
                KeyCode::Enter => {
                    let target_cl = if !custom_input.trim().is_empty() {
                        custom_input.trim().to_owned()
                    } else {
                        choices
                            .get(selected)
                            .cloned()
                            .unwrap_or_else(|| "default".to_owned())
                    };
                    match line_input.trim().parse::<u64>() {
                        Ok(line) if line > 0 => {
                            let action = NativeFileAction::Chunk {
                                changelist: target_cl,
                                line,
                            };
                            self.execute_native_action(&context, action);
                        }
                        _ => self.set_error("soda: chunk line must be a positive integer."),
                    }
                }
                _ => {
                    self.modal = Some(TdiffModal::ChunkPicker {
                        context,
                        choices,
                        selected,
                        custom_input,
                        line_input,
                        focus_field,
                    });
                }
            },

            TdiffModal::Confirm {
                title,
                body,
                pending,
            } => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => match pending {
                    PendingConfirmAction::FileAction { context, action } => {
                        self.execute_native_action(&context, action);
                    }
                    PendingConfirmAction::MergeTransaction { action } => {
                        let result = self.session.apply_merge_transaction_action(action);
                        self.handle_action_result(result);
                    }
                },
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                    self.set_status("Cancelled");
                }
                _ => {
                    self.modal = Some(TdiffModal::Confirm {
                        title,
                        body,
                        pending,
                    });
                }
            },

            TdiffModal::Blame {
                title,
                lines,
                mut scroll,
            } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {}
                KeyCode::Down | KeyCode::Char('j') => {
                    scroll = (scroll + 1).min(lines.len().saturating_sub(1));
                    self.modal = Some(TdiffModal::Blame {
                        title,
                        lines,
                        scroll,
                    });
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    scroll = scroll.saturating_sub(1);
                    self.modal = Some(TdiffModal::Blame {
                        title,
                        lines,
                        scroll,
                    });
                }
                KeyCode::PageDown => {
                    scroll = (scroll + 15).min(lines.len().saturating_sub(1));
                    self.modal = Some(TdiffModal::Blame {
                        title,
                        lines,
                        scroll,
                    });
                }
                KeyCode::PageUp => {
                    scroll = scroll.saturating_sub(15);
                    self.modal = Some(TdiffModal::Blame {
                        title,
                        lines,
                        scroll,
                    });
                }
                _ => {
                    self.modal = Some(TdiffModal::Blame {
                        title,
                        lines,
                        scroll,
                    });
                }
            },

            TdiffModal::NoteCompose { range, mut body } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Backspace => {
                    body.pop();
                    self.modal = Some(TdiffModal::NoteCompose { range, body });
                }
                KeyCode::Char(ch) => {
                    body.push(ch);
                    self.modal = Some(TdiffModal::NoteCompose { range, body });
                }
                KeyCode::Enter => {
                    let trimmed = body.trim().to_owned();
                    if trimmed.is_empty() {
                        self.set_error("Note body cannot be empty.");
                        return;
                    }
                    if self.captured_files.is_some() {
                        if let Some(file) = self.selected_file() {
                            let path = file.path.clone();
                            let anchor = ReviewAnchor {
                                file: path,
                                side: Some(
                                    match range.side {
                                        NativeNoteSide::Old => "old",
                                        NativeNoteSide::New => "new",
                                    }
                                    .to_owned(),
                                ),
                                line: Some(range.start_line),
                                start_line: Some(range.start_line),
                                end_line: Some(range.end_line),
                            };
                            if let Ok(task) = self.captured_comments.create_thread(
                                &trimmed,
                                "human",
                                Some(anchor),
                            ) {
                                self.notes_snapshot =
                                    project_offline_notes(&self.captured_comments);
                                self.rebuild_tree_and_summaries();
                                self.rebuild_diff_cache();
                                self.thread_drawer_open = true;
                                self.set_status(format!("Posted note {}", task.task_id));
                            }
                        }
                    } else {
                        self.apply_context_action(
                            NativeContextAction::PostRangeNote {
                                body: trimmed,
                                range,
                            },
                            "Posted inline note",
                        );
                        self.thread_drawer_open = true;
                    }
                }
                _ => self.modal = Some(TdiffModal::NoteCompose { range, body }),
            },

            TdiffModal::NoteReply {
                thread_id,
                mut body,
            } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Backspace => {
                    body.pop();
                    self.modal = Some(TdiffModal::NoteReply { thread_id, body });
                }
                KeyCode::Char(ch) => {
                    body.push(ch);
                    self.modal = Some(TdiffModal::NoteReply { thread_id, body });
                }
                KeyCode::Enter => {
                    let trimmed = body.trim().to_owned();
                    if trimmed.is_empty() {
                        self.set_error("Reply body cannot be empty.");
                        return;
                    }
                    if self.captured_files.is_some() {
                        match self.captured_comments.reply(&thread_id, &trimmed, "human") {
                            Ok(_) => {
                                self.notes_snapshot =
                                    project_offline_notes(&self.captured_comments);
                                self.rebuild_diff_cache();
                                self.set_status(format!("Replied to {thread_id}"));
                            }
                            Err(error) => self.set_error(error),
                        }
                    } else {
                        self.apply_context_action(
                            NativeContextAction::Reply {
                                thread: thread_id.clone(),
                                body: trimmed,
                            },
                            &format!("Replied to {thread_id}"),
                        );
                    }
                }
                _ => self.modal = Some(TdiffModal::NoteReply { thread_id, body }),
            },

            TdiffModal::ConflictResolver {
                context,
                mut draft,
                mut chunk_index,
                mut preview,
                mut preview_scroll,
            } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    if let Some(warning) = draft.dirty_close_warning() {
                        self.set_status(format!("Discarded draft ({warning})"));
                    }
                }
                KeyCode::Tab | KeyCode::Char('n') => {
                    if !context.merge_chunks.is_empty() {
                        chunk_index = Some(match chunk_index {
                            Some(idx) => (idx + 1) % context.merge_chunks.len(),
                            None => 0,
                        });
                        let id = chunk_index
                            .and_then(|idx| context.merge_chunks.get(idx))
                            .map(|chunk| chunk.id.as_str());
                        if let Ok(next_preview) = build_three_pane_preview(&context, None, id) {
                            preview = next_preview;
                        }
                        preview_scroll = 0;
                    }
                    self.modal = Some(TdiffModal::ConflictResolver {
                        context,
                        draft,
                        chunk_index,
                        preview,
                        preview_scroll,
                    });
                }
                KeyCode::Char('0') => {
                    chunk_index = None;
                    if let Ok(next_preview) = build_three_pane_preview(&context, None, None) {
                        preview = next_preview;
                    }
                    preview_scroll = 0;
                    self.modal = Some(TdiffModal::ConflictResolver {
                        context,
                        draft,
                        chunk_index,
                        preview,
                        preview_scroll,
                    });
                }
                KeyCode::Char('1'..='5') => {
                    let pick = match key.code {
                        KeyCode::Char('1') => NativeStagedPick::Ours,
                        KeyCode::Char('2') => NativeStagedPick::Theirs,
                        KeyCode::Char('3') => NativeStagedPick::Base,
                        KeyCode::Char('4') => NativeStagedPick::BothOursFirst,
                        _ => NativeStagedPick::BothTheirsFirst,
                    };
                    let staged = if let Some(chunk_id) = chunk_index
                        .and_then(|idx| context.merge_chunks.get(idx))
                        .map(|chunk| chunk.id.as_str())
                    {
                        draft.stage_chunk(chunk_id, pick)
                    } else {
                        draft.stage_whole_file(pick)
                    };
                    match staged {
                        Ok(msg) => self.set_status(msg),
                        Err(error) => self.set_error(error),
                    }
                    self.modal = Some(TdiffModal::ConflictResolver {
                        context,
                        draft,
                        chunk_index,
                        preview,
                        preview_scroll,
                    });
                }
                KeyCode::Char('u') => {
                    if draft.undo() {
                        self.set_status("Undid last conflict pick");
                    }
                    self.modal = Some(TdiffModal::ConflictResolver {
                        context,
                        draft,
                        chunk_index,
                        preview,
                        preview_scroll,
                    });
                }
                KeyCode::Char('D') => {
                    draft.discard();
                    self.set_status("Cleared staged conflict picks");
                    self.modal = Some(TdiffModal::ConflictResolver {
                        context,
                        draft,
                        chunk_index,
                        preview,
                        preview_scroll,
                    });
                }
                KeyCode::Down => {
                    preview_scroll = preview_scroll.saturating_add(1);
                    self.modal = Some(TdiffModal::ConflictResolver {
                        context,
                        draft,
                        chunk_index,
                        preview,
                        preview_scroll,
                    });
                }
                KeyCode::Up => {
                    preview_scroll = preview_scroll.saturating_sub(1);
                    self.modal = Some(TdiffModal::ConflictResolver {
                        context,
                        draft,
                        chunk_index,
                        preview,
                        preview_scroll,
                    });
                }
                KeyCode::Enter | KeyCode::Char('A') => {
                    let live_guard = context
                        .staged_conflict
                        .as_deref()
                        .map(|staged| &staged.guard);
                    match draft.build_apply_action(&context.revision, live_guard) {
                        Ok(action) => {
                            self.execute_native_action(&context, action);
                        }
                        Err(error) => {
                            self.set_error(error);
                            self.modal = Some(TdiffModal::ConflictResolver {
                                context,
                                draft,
                                chunk_index,
                                preview,
                                preview_scroll,
                            });
                        }
                    }
                }
                _ => {
                    self.modal = Some(TdiffModal::ConflictResolver {
                        context,
                        draft,
                        chunk_index,
                        preview,
                        preview_scroll,
                    });
                }
            },

            TdiffModal::Help { mut scroll } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::F(1) => {}
                KeyCode::Down | KeyCode::Char('j') => {
                    scroll = scroll.saturating_add(1);
                    self.modal = Some(TdiffModal::Help { scroll });
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    scroll = scroll.saturating_sub(1);
                    self.modal = Some(TdiffModal::Help { scroll });
                }
                _ => self.modal = Some(TdiffModal::Help { scroll }),
            },
        }
    }

    fn execute_native_action(&mut self, context: &NativeActionContext, action: NativeFileAction) {
        let result = self.session.apply_file_action(context, action);
        self.handle_action_result(result);
    }

    fn handle_action_result(&mut self, result: NativeActionResult) {
        match result {
            NativeActionResult::Available(_) => {
                self.dirty = true;
            }
            NativeActionResult::Applied(message) => {
                if let Err(error) = self.sync_from_session() {
                    self.set_error(format!("{message}; sync failed: {error}"));
                } else {
                    self.set_status(message);
                }
            }
            NativeActionResult::AppliedRefreshError(message) => {
                let _ = self.sync_from_session();
                self.set_error(message);
            }
            NativeActionResult::Refused(message) | NativeActionResult::Failed(message) => {
                self.set_error(message);
            }
        }
    }
}
