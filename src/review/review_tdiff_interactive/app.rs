use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui_core::layout::Rect;
use serde_json::{json, Value};
use soda_ui_contract::{
    anchor_inline_threads, layout_rows, syntax_tokens, whitespace_comparison, word_highlights,
    ChangeBand, ConflictDraft, DisplayRow, FindState, NativeActionContext, NativeFileAction,
    NativeInlineNotesSnapshot, NativeInlineThread, NativeMergeTransaction, NativeNoteRange,
    NativeNoteSide, Overview, ReviewedDiffOptions, ReviewedTracker, RowKind, TextFile,
    ThreePanePreview, Token, VisualRow, CONTEXT_RADIUS, SIDEQUEST_REVIEW_DETAIL,
};

use crate::review_captured::resolve_offline_review_source;
use crate::review_display::project_captured_files;
use crate::review_export::{OfflineCommentStore, ReviewTask, ReviewTaskStatus};
use crate::review_file_navigation::{create_review_file_identifier, ReviewPathTreeFlatRow};
use crate::review_live_watch::{
    watch_review_path, ReviewLiveMode, ReviewLiveSession, ReviewLiveSnapshot, ReviewWatchHandle,
    ReviewWatchReceiveError, REVIEW_WATCH_DEBOUNCE,
};
use crate::review_native_session::{
    live_watch_refresh_required, project_live_files, to_contract_source_identity,
    NativeReviewSession, SourceIdentity as NativeSourceIdentity,
};
use crate::review_providers::VdiffSource;
use crate::review_records::normalize_vdiff_records;
use crate::review_tdiff::parse_request;

use super::{ReviewFileNavigation, ReviewSelection};

/// Keyboard focus target inside the TUI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FocusPane {
    Files,
    Diff,
}

/// Color theme selection for the TUI renderer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TdiffTheme {
    Dark,
    Light,
}

impl TdiffTheme {
    pub fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// Hit-test rectangles recorded during the most recent frame render for mouse interaction.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LayoutRegions {
    pub sidebar: Rect,
    pub diff: Rect,
    pub overview: Rect,
    pub thread_drawer: Rect,
}

/// Computed diff presentation cache for the currently selected file.
#[derive(Clone, Debug, Default)]
pub struct DiffCache {
    pub effective_rows: Vec<DisplayRow>,
    pub visual_rows: Vec<VisualRow>,
    pub word_highlights: Vec<Vec<Range<usize>>>,
    pub old_tokens: Vec<Token>,
    pub new_tokens: Vec<Token>,
    pub change_bands: Vec<ChangeBand>,
    pub hunk_visual_rows: Vec<usize>,
    pub inline_anchors: Vec<(usize, usize)>,
}

/// Source entry shown in the Source/History picker modal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourcePickerItem {
    pub identity: NativeSourceIdentity,
    pub label: String,
    pub detail: String,
}

/// Pending confirmation payload executed when the user confirms a destructive or commit action.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PendingConfirmAction {
    FileAction {
        context: Box<NativeActionContext>,
        action: NativeFileAction,
    },
    MergeTransaction {
        action: NativeFileAction,
    },
}

/// Active modal dialog overlay rendered on top of the main layout.
#[derive(Clone, Debug)]
pub enum TdiffModal {
    SourcePicker {
        items: Vec<SourcePickerItem>,
        selected: usize,
    },
    AssignPicker {
        context: Box<NativeActionContext>,
        choices: Vec<String>,
        selected: usize,
        custom_input: String,
        editing_custom: bool,
    },
    ChunkPicker {
        context: Box<NativeActionContext>,
        choices: Vec<String>,
        selected: usize,
        custom_input: String,
        line_input: String,
        focus_field: u8,
    },
    Confirm {
        title: String,
        body: String,
        pending: PendingConfirmAction,
    },
    Blame {
        title: String,
        lines: Vec<String>,
        scroll: usize,
    },
    NoteCompose {
        range: NativeNoteRange,
        body: String,
    },
    NoteReply {
        thread_id: String,
        body: String,
    },
    ConflictResolver {
        context: Box<NativeActionContext>,
        draft: Box<ConflictDraft>,
        chunk_index: Option<usize>,
        preview: ThreePanePreview,
        preview_scroll: usize,
    },
    Help {
        scroll: usize,
    },
}

/// Cached sidebar entry metadata derived from `NativeReviewSession` and `TextFile`s.
#[derive(Clone, Debug)]
pub struct FileEntrySummary {
    pub path: String,
    pub cl: String,
    pub action: String,
    pub additions: usize,
    pub deletions: usize,
    pub conflicted: bool,
    pub open_notes: usize,
    pub reviewed: bool,
}

/// Full interactive TUI application state shared between live `crossterm` and `TestBackend` tests.
pub struct TdiffApp {
    pub(super) session: NativeReviewSession,
    pub(super) captured_files: Option<Vec<TextFile>>,
    pub(super) captured_comments: OfflineCommentStore,
    source_label: String,
    pub(super) files: Vec<TextFile>,
    file_identities: Vec<(String, String)>,
    pub(super) selected_index: usize,
    tree_records: Vec<Value>,
    selection: ReviewSelection,
    navigation: ReviewFileNavigation,
    summaries: Vec<FileEntrySummary>,
    reviewed: ReviewedTracker,
    pub(super) notes_snapshot: NativeInlineNotesSnapshot,
    pub(super) merge_transaction: Option<NativeMergeTransaction>,
    conflicted_paths: BTreeSet<String>,

    /// Diff display preferences matching `sd vdiff`.
    pub split: bool,
    pub all_lines: bool,
    pub ignore_whitespace: bool,
    pub show_whitespace: bool,
    pub theme: TdiffTheme,
    pub sidebar_visible: bool,
    pub focus: FocusPane,

    /// Navigation & scroll state inside the diff pane.
    pub cursor_row: usize,
    pub scroll_y: usize,
    pub scroll_x: usize,
    last_diff_height: usize,
    pub sidebar_scroll: usize,
    expanded_folds: BTreeMap<(String, String), Vec<Range<usize>>>,
    pub(super) cache: DiffCache,

    /// Docked bars & thread drawer.
    pub filter_open: bool,
    pub filter_input: String,
    pub find: FindState,
    pub thread_drawer_open: bool,
    pub selected_thread: usize,

    /// Active modal dialog.
    pub modal: Option<TdiffModal>,

    /// Live watch & status feedback.
    live: ReviewLiveSession,
    watcher: Option<ReviewWatchHandle>,
    pub status: String,
    pub status_is_error: bool,
    pub should_exit: bool,
    pub(super) dirty: bool,
    regions: LayoutRegions,
}

impl TdiffApp {
    /// Opens a live or captured `sd tdiff` session using the exact CLI arguments.
    pub fn open(
        args: &[String],
        working_dir: &Path,
        stdin_text: Option<&str>,
    ) -> Result<Self, String> {
        let request = parse_request(args).map_err(|error| error.to_string())?;
        if request.source.stdin || request.source.from_diff.is_some() {
            let captured = resolve_offline_review_source(
                "tdiff",
                None,
                &request.source,
                stdin_text,
                working_dir,
            )
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "soda: no captured diff was supplied.".to_owned())?;
            let normalized = normalize_vdiff_records(&captured.records, None);
            let vdiff_records = normalized
                .iter()
                .filter_map(|value| value.as_object().cloned())
                .collect::<Vec<_>>();
            let session = NativeReviewSession::captured(vdiff_records);
            let projected = project_captured_files(&normalized);
            return Ok(Self::from_captured_session(
                session,
                projected,
                "captured input".to_owned(),
            ));
        }

        let mut session =
            NativeReviewSession::open_live(working_dir, args).map_err(|error| error.to_string())?;
        session
            .prepare_initial_presentation()
            .map_err(|error| error.to_string())?;
        let label = source_label_from_session(&session);
        Self::from_live_session(session, label)
    }

    /// Constructs a TUI state backed by an already-opened live `NativeReviewSession`.
    pub fn from_live_session(
        session: NativeReviewSession,
        source_label: String,
    ) -> Result<Self, String> {
        let mut live = ReviewLiveSession::new();
        live.set_enabled(session.repo_root().is_some());
        let mut app = Self {
            session,
            captured_files: None,
            captured_comments: OfflineCommentStore::new(),
            source_label,
            files: Vec::new(),
            file_identities: Vec::new(),
            selected_index: 0,
            tree_records: Vec::new(),
            selection: ReviewSelection::default(),
            navigation: ReviewFileNavigation::default(),
            summaries: Vec::new(),
            reviewed: ReviewedTracker::default(),
            notes_snapshot: NativeInlineNotesSnapshot::default(),
            merge_transaction: None,
            conflicted_paths: BTreeSet::new(),
            split: true,
            all_lines: false,
            ignore_whitespace: false,
            show_whitespace: false,
            theme: TdiffTheme::Dark,
            sidebar_visible: true,
            focus: FocusPane::Diff,
            cursor_row: 0,
            scroll_y: 0,
            scroll_x: 0,
            last_diff_height: 24,
            sidebar_scroll: 0,
            expanded_folds: BTreeMap::new(),
            cache: DiffCache::default(),
            filter_open: false,
            filter_input: String::new(),
            find: FindState::default(),
            thread_drawer_open: false,
            selected_thread: 0,
            modal: None,
            live,
            watcher: None,
            status: "Ready — press ? for help".to_owned(),
            status_is_error: false,
            should_exit: false,
            dirty: true,
            regions: LayoutRegions::default(),
        };
        app.sync_from_session()?;
        app.expand_all_directories();
        if app.live.snapshot().mode == ReviewLiveMode::On {
            app.start_watcher();
        }
        Ok(app)
    }

    /// Constructs a TUI state from typed captured `TextFile` values (for tests and offline callers).
    pub fn from_captured_files(files: Vec<TextFile>, source_label: String) -> Self {
        let session = NativeReviewSession::captured(Vec::new());
        Self::from_captured_session(session, files, source_label)
    }

    fn from_captured_session(
        session: NativeReviewSession,
        projected: Vec<TextFile>,
        source_label: String,
    ) -> Self {
        let mut app = Self {
            session,
            captured_files: Some(projected),
            captured_comments: OfflineCommentStore::new(),
            source_label,
            files: Vec::new(),
            file_identities: Vec::new(),
            selected_index: 0,
            tree_records: Vec::new(),
            selection: ReviewSelection::default(),
            navigation: ReviewFileNavigation::default(),
            summaries: Vec::new(),
            reviewed: ReviewedTracker::default(),
            notes_snapshot: NativeInlineNotesSnapshot::default(),
            merge_transaction: None,
            conflicted_paths: BTreeSet::new(),
            split: true,
            all_lines: false,
            ignore_whitespace: false,
            show_whitespace: false,
            theme: TdiffTheme::Dark,
            sidebar_visible: true,
            focus: FocusPane::Diff,
            cursor_row: 0,
            scroll_y: 0,
            scroll_x: 0,
            last_diff_height: 24,
            sidebar_scroll: 0,
            expanded_folds: BTreeMap::new(),
            cache: DiffCache::default(),
            filter_open: false,
            filter_input: String::new(),
            find: FindState::default(),
            thread_drawer_open: false,
            selected_thread: 0,
            modal: None,
            live: ReviewLiveSession::new(),
            watcher: None,
            status: "Captured diff (read-only) — press ? for help".to_owned(),
            status_is_error: false,
            should_exit: false,
            dirty: true,
            regions: LayoutRegions::default(),
        };
        let _ = app.sync_from_session();
        app.expand_all_directories();
        app
    }

    /// Expands all directory prefixes currently present in the file sidebar tree.
    pub fn expand_all_directories(&mut self) {
        let mut dir_paths = BTreeSet::new();
        for file in &self.files {
            let normalized = file.normalized_path();
            let mut prefix = String::new();
            let segments: Vec<&str> = normalized.split('/').collect();
            for segment in segments.iter().take(segments.len().saturating_sub(1)) {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(segment);
                dir_paths.insert(prefix.clone());
            }
        }
        for dir in dir_paths {
            self.navigation.expand_directory_path(&dir);
        }
        self.dirty = true;
    }

    pub fn source_label(&self) -> &str {
        &self.source_label
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    pub fn set_regions(&mut self, regions: LayoutRegions) {
        self.regions = regions;
    }

    pub fn set_last_diff_height(&mut self, height: usize) {
        self.last_diff_height = height;
    }

    pub fn live_snapshot(&self) -> ReviewLiveSnapshot {
        self.live.snapshot()
    }

    pub fn files(&self) -> &[TextFile] {
        &self.files
    }

    pub fn file_identities(&self) -> &[(String, String)] {
        &self.file_identities
    }

    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn selected_file(&self) -> Option<&TextFile> {
        self.files.get(self.selected_index)
    }

    pub fn selected_identity(&self) -> Option<&(String, String)> {
        self.file_identities.get(self.selected_index)
    }

    pub fn summaries(&self) -> &[FileEntrySummary] {
        &self.summaries
    }

    pub fn cache(&self) -> &DiffCache {
        &self.cache
    }

    pub fn notes_snapshot(&self) -> &NativeInlineNotesSnapshot {
        &self.notes_snapshot
    }

    pub fn merge_transaction(&self) -> Option<&NativeMergeTransaction> {
        self.merge_transaction.as_ref()
    }

    pub fn navigation(&self) -> &ReviewFileNavigation {
        &self.navigation
    }

    pub fn selection(&self) -> &ReviewSelection {
        &self.selection
    }

    pub fn tree_records(&self) -> &[Value] {
        &self.tree_records
    }

    pub fn is_selected_conflicted(&self) -> bool {
        self.selected_file()
            .is_some_and(|file| self.conflicted_paths.contains(&file.path))
    }

    pub fn is_selected_reviewed(&self) -> bool {
        self.summaries
            .get(self.selected_index)
            .is_some_and(|summary| summary.reviewed)
    }

    pub fn supports_actions(&self) -> bool {
        self.captured_files.is_none() && self.session.supports_actions()
    }

    pub fn reviewed_options(&self) -> ReviewedDiffOptions {
        ReviewedDiffOptions {
            all_lines: self.all_lines,
            ignore_whitespace: self.ignore_whitespace,
            show_whitespace: self.show_whitespace,
        }
    }

    pub fn selected_file_threads(&self) -> Vec<&NativeInlineThread> {
        let Some(file) = self.selected_file() else {
            return Vec::new();
        };
        self.notes_snapshot
            .inline_threads
            .iter()
            .filter(|thread| thread.file == file.path)
            .collect()
    }

    /// Synchronizes projected files, sidebar metadata, notes, merge state, and diff cache.
    pub fn sync_from_session(&mut self) -> Result<(), String> {
        if let Some(captured) = self.captured_files.as_ref() {
            self.files = captured.clone();
            let snapshot = self.session.snapshot();
            self.file_identities = if snapshot.files.len() == self.files.len() {
                snapshot
                    .files
                    .iter()
                    .map(|item| (item.path.clone(), item.cl.clone()))
                    .collect()
            } else {
                self.files
                    .iter()
                    .map(|file| (file.path.clone(), "default".to_owned()))
                    .collect()
            };
            if self.selected_index >= self.files.len() {
                self.selected_index = 0;
            }
            self.merge_transaction = None;
            self.conflicted_paths.clear();
            self.notes_snapshot = project_offline_notes(&self.captured_comments);
        } else {
            let (files, selected, identities) = project_live_files(&mut self.session)?;
            self.files = files;
            self.selected_index = selected;
            self.file_identities = identities;
            self.source_label = source_label_from_session(&self.session);
            self.merge_transaction = self.session.merge_transaction();
            self.conflicted_paths = self
                .session
                .merge_file_actions()
                .into_iter()
                .filter(|item| item.has_unresolved_chunks)
                .map(|item| item.file)
                .collect();
            self.notes_snapshot = self.session.inline_notes_snapshot();
        }
        self.rebuild_tree_and_summaries();
        self.rebuild_diff_cache();
        self.dirty = true;
        Ok(())
    }

    pub(super) fn rebuild_tree_and_summaries(&mut self) {
        let snapshot = self.session.snapshot();
        let source_identity = to_contract_source_identity(&snapshot.source_identity);
        let reviewed_flags = self.reviewed.file_flags(
            &source_identity,
            &self.files,
            &self.file_identities,
            self.reviewed_options(),
        );
        let open_by_file: BTreeMap<&str, usize> = self
            .notes_snapshot
            .file_open_counts
            .iter()
            .map(|(path, count)| (path.as_str(), *count))
            .collect();

        self.summaries.clear();
        self.tree_records.clear();
        for (index, file) in self.files.iter().enumerate() {
            let cl = self
                .file_identities
                .get(index)
                .map_or("default", |(_, cl)| cl.as_str());
            let action = snapshot
                .files
                .get(index)
                .map_or("edit", |item| item.action.as_str());
            let (additions, deletions) = count_row_stats(&file.rows);
            let conflicted = self.conflicted_paths.contains(&file.path);
            let open_notes = open_by_file.get(file.path.as_str()).copied().unwrap_or(0);
            let reviewed = reviewed_flags.get(index).copied().unwrap_or(false);
            self.summaries.push(FileEntrySummary {
                path: file.path.clone(),
                cl: cl.to_owned(),
                action: action.to_owned(),
                additions,
                deletions,
                conflicted,
                open_notes,
                reviewed,
            });
            self.tree_records.push(json!({
                "kind": "file",
                "path": file.path,
                "cl": cl,
                "action": action,
                "additions": additions,
                "deletions": deletions,
            }));
        }
        if let Some(record) = self.tree_records.get(self.selected_index) {
            let id = create_review_file_identifier(record);
            let _ = self.selection.select_key(&id, &self.tree_records);
        } else {
            let _ = self.selection.reconcile(&self.tree_records);
        }
    }

    /// Recomputes `diff_layout` rows, word highlights, syntax tokens, overview bands, and Find matches.
    pub fn rebuild_diff_cache(&mut self) {
        let Some(file) = self.files.get(self.selected_index) else {
            self.cache = DiffCache::default();
            self.cursor_row = 0;
            self.scroll_y = 0;
            self.find.recompute(None, self.split, None);
            return;
        };

        let effective_rows = if self.ignore_whitespace {
            whitespace_comparison(file)
        } else {
            file.rows.clone()
        };

        let effective_file = TextFile {
            path: file.path.clone(),
            status: file.status,
            notice: file.notice.clone(),
            old: file.old.clone(),
            new: file.new.clone(),
            rows: effective_rows.clone(),
        };

        let expanded = self
            .file_identities
            .get(self.selected_index)
            .and_then(|key| self.expanded_folds.get(key))
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let visual_rows = layout_rows(&effective_file, self.all_lines, expanded, self.split);
        let word_highlights = word_highlights(&effective_file);
        let old_tokens = syntax_tokens(&file.path, file.old.text());
        let new_tokens = syntax_tokens(&file.path, file.new.text());

        let mut change_bands = Vec::new();
        let mut hunk_visual_rows = Vec::new();
        let mut in_hunk = false;
        for (visual_idx, visual_row) in visual_rows.iter().enumerate() {
            let row_kind = visual_row_kind(visual_row, &effective_rows);
            if row_kind != RowKind::Context {
                if !in_hunk {
                    hunk_visual_rows.push(visual_idx);
                    in_hunk = true;
                }
                change_bands.push(ChangeBand {
                    row: visual_idx,
                    top: visual_idx as f32,
                    bottom: (visual_idx + 1) as f32,
                    kind: row_kind,
                });
            } else {
                in_hunk = false;
            }
        }

        let file_threads: Vec<NativeInlineThread> = self
            .notes_snapshot
            .inline_threads
            .iter()
            .filter(|thread| thread.file == file.path)
            .cloned()
            .collect();
        let inline_anchors = anchor_inline_threads(&visual_rows, &file_threads);

        self.cache = DiffCache {
            effective_rows,
            visual_rows,
            word_highlights,
            old_tokens,
            new_tokens,
            change_bands,
            hunk_visual_rows,
            inline_anchors,
        };

        if self.cache.visual_rows.is_empty() {
            self.cursor_row = 0;
            self.scroll_y = 0;
        } else {
            let max_row = self.cache.visual_rows.len() - 1;
            self.cursor_row = self.cursor_row.min(max_row);
            self.scroll_y = self.scroll_y.min(max_row);
        }

        let first_visible = self.visual_to_file_row(self.scroll_y);
        self.find
            .recompute(Some(&effective_file), self.split, first_visible);
    }

    pub(super) fn visual_to_file_row(&self, visual_idx: usize) -> Option<usize> {
        match self.cache.visual_rows.get(visual_idx)? {
            VisualRow::Source { old, new } => new.map(|(i, _)| i).or_else(|| old.map(|(i, _)| i)),
            VisualRow::Fold(range) => Some(range.start),
        }
    }

    pub fn set_status(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.status_is_error = false;
        self.dirty = true;
    }

    pub fn set_error(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.status_is_error = true;
        self.dirty = true;
    }

    /// Selects a file by index, lazily hydrating it from `NativeReviewSession`.
    pub fn select_file_index(&mut self, index: usize) -> Result<(), String> {
        if self.files.is_empty() || index >= self.files.len() {
            return Ok(());
        }
        let (path, cl) = self.file_identities[index].clone();
        self.selected_index = index;
        self.cursor_row = 0;
        self.scroll_y = 0;
        self.scroll_x = 0;
        if self.captured_files.is_none() {
            self.session.select_file(&path, Some(&cl));
            let snapshot = self.session.snapshot();
            if let Some(record) = self
                .session
                .hydrate_selected(snapshot.generation)
                .map_err(|error| error.to_string())?
            {
                if let Ok(projected) = crate::review_display::project_captured_file(&record) {
                    if index < self.files.len() {
                        self.files[index] = projected;
                    }
                }
            }
            self.notes_snapshot = self.session.inline_notes_snapshot();
        }
        self.rebuild_tree_and_summaries();
        self.rebuild_diff_cache();
        self.set_status(format!("{path} [{cl}]"));
        Ok(())
    }

    fn step_file(&mut self, delta: isize) {
        if self.files.is_empty() {
            return;
        }
        let visible_indices = self.visible_file_indices();
        if visible_indices.is_empty() {
            return;
        }
        let current_pos = visible_indices
            .iter()
            .position(|&idx| idx == self.selected_index)
            .unwrap_or(0);
        let next_pos = if delta >= 0 {
            (current_pos + delta as usize) % visible_indices.len()
        } else {
            let back = delta.unsigned_abs() % visible_indices.len();
            (current_pos + visible_indices.len() - back) % visible_indices.len()
        };
        let next_idx = visible_indices[next_pos];
        if let Err(error) = self.select_file_index(next_idx) {
            self.set_error(error);
        }
    }

    fn visible_file_indices(&self) -> Vec<usize> {
        let Ok(projection) = self.navigation.project(
            &self.tree_records,
            &self.selection,
            self.last_diff_height.max(1),
        ) else {
            return (0..self.files.len()).collect();
        };
        let mut indices = Vec::new();
        for row in &projection.rows {
            if let ReviewPathTreeFlatRow::File { entry, .. } = row {
                if let Some(idx) = self
                    .file_identities
                    .iter()
                    .position(|(path, cl)| path == &entry.path && cl == &entry.cl)
                {
                    indices.push(idx);
                }
            }
        }
        if indices.is_empty() {
            (0..self.files.len()).collect()
        } else {
            indices
        }
    }

    /// Jumps to the next or previous changed hunk, advancing across files when needed.
    pub fn jump_change(&mut self, forward: bool) {
        if self.cache.hunk_visual_rows.is_empty() {
            self.step_file(if forward { 1 } else { -1 });
            if let Some(&first) = self.cache.hunk_visual_rows.first() {
                self.move_cursor_to(first);
            }
            return;
        }
        let target = if forward {
            self.cache
                .hunk_visual_rows
                .iter()
                .copied()
                .find(|&row| row > self.cursor_row)
        } else {
            self.cache
                .hunk_visual_rows
                .iter()
                .rev()
                .copied()
                .find(|&row| row < self.cursor_row)
        };
        if let Some(row) = target {
            self.move_cursor_to(row);
            self.dirty = true;
            return;
        }
        if self.files.len() > 1 {
            self.step_file(if forward { 1 } else { -1 });
            let edge = if forward {
                self.cache.hunk_visual_rows.first().copied()
            } else {
                self.cache.hunk_visual_rows.last().copied()
            };
            if let Some(row) = edge {
                self.move_cursor_to(row);
            }
        } else if let Some(&wrapped) = if forward {
            self.cache.hunk_visual_rows.first()
        } else {
            self.cache.hunk_visual_rows.last()
        } {
            self.move_cursor_to(wrapped);
        }
    }

    /// Moves the diff cursor and ensures it stays inside the visible viewport.
    pub fn move_cursor_to(&mut self, row: usize) {
        if self.cache.visual_rows.is_empty() {
            self.cursor_row = 0;
            self.scroll_y = 0;
            return;
        }
        let max_row = self.cache.visual_rows.len() - 1;
        self.cursor_row = row.min(max_row);
        let height = self.last_diff_height.max(1);
        if self.cursor_row < self.scroll_y {
            self.scroll_y = self.cursor_row;
        } else if self.cursor_row >= self.scroll_y + height {
            self.scroll_y = self.cursor_row.saturating_sub(height.saturating_sub(1));
        }
        self.dirty = true;
    }

    /// Scrolls the diff viewport by `delta` rows, keeping the cursor within view.
    pub fn scroll_diff(&mut self, delta: isize) {
        if self.cache.visual_rows.is_empty() {
            return;
        }
        let max_row = self.cache.visual_rows.len() - 1;
        let next_cursor = if delta >= 0 {
            self.cursor_row.saturating_add(delta as usize).min(max_row)
        } else {
            self.cursor_row.saturating_sub(delta.unsigned_abs())
        };
        self.move_cursor_to(next_cursor);
    }

    /// Expands the fold row at `visual_idx` if it is a `VisualRow::Fold`.
    pub fn expand_fold_at(&mut self, visual_idx: usize) -> bool {
        let Some(VisualRow::Fold(range)) = self.cache.visual_rows.get(visual_idx).cloned() else {
            return false;
        };
        let Some(key) = self.file_identities.get(self.selected_index).cloned() else {
            return false;
        };
        self.expanded_folds.entry(key).or_default().push(range);
        self.rebuild_diff_cache();
        self.dirty = true;
        true
    }

    /// Expands any fold containing `file_row_index` so Find-in-File matches are visible.
    fn ensure_file_row_visible(&mut self, file_row_index: usize) {
        if let Some(fold_idx) = self.cache.visual_rows.iter().position(
            |row| matches!(row, VisualRow::Fold(range) if range.contains(&file_row_index)),
        ) {
            self.expand_fold_at(fold_idx);
        }
        if let Some(visual_idx) = self.cache.visual_rows.iter().position(|row| match row {
            VisualRow::Source { old, new } => {
                old.is_some_and(|(idx, _)| idx == file_row_index)
                    || new.is_some_and(|(idx, _)| idx == file_row_index)
            }
            VisualRow::Fold(_) => false,
        }) {
            self.move_cursor_to(visual_idx);
        }
    }

    /// Toggles reviewed status for the active file using content-keyed `ReviewedTracker`.
    pub fn toggle_reviewed(&mut self) {
        let Some(file) = self.files.get(self.selected_index) else {
            return;
        };
        let path = file.path.clone();
        let cl = self
            .file_identities
            .get(self.selected_index)
            .map_or("default", |(_, cl)| cl.as_str());
        let source_identity = to_contract_source_identity(&self.session.snapshot().source_identity);
        let key = ReviewedTracker::key_for(&source_identity, cl, file, self.reviewed_options());
        let marked = self.reviewed.toggle(key);
        self.rebuild_tree_and_summaries();
        self.set_status(if marked {
            format!("Marked {path} as reviewed")
        } else {
            format!("Cleared reviewed mark on {path}")
        });
    }

    /// Forces a refresh from the underlying `NativeReviewSession`.
    pub fn refresh_session(&mut self, label: &str) {
        if self.captured_files.is_some() {
            self.set_error("soda: captured tdiff input is static and cannot reload.");
            return;
        }
        self.live.begin_refresh();
        match self.session.refresh() {
            Ok(_) => {
                if let Err(error) = self.sync_from_session() {
                    self.live.end_refresh_error(error.clone());
                    self.set_error(error);
                } else {
                    self.live.end_refresh_ok(unix_millis_now());
                    self.set_status(label.to_owned());
                }
            }
            Err(error) => {
                let message = error.to_string();
                self.live.end_refresh_error(message.clone());
                self.set_error(message);
            }
        }
    }

    /// Toggles Live filesystem watching on or off.
    pub fn toggle_live_watch(&mut self) {
        if self.captured_files.is_some() {
            self.set_error("soda: Live watch is unavailable for captured input.");
            return;
        }
        let enable = self.live.snapshot().mode != ReviewLiveMode::On;
        self.live.set_enabled(enable);
        if enable {
            self.start_watcher();
            self.set_status("Live watch enabled");
        } else {
            self.stop_watcher();
            self.set_status("Live watch paused");
        }
    }

    fn start_watcher(&mut self) {
        self.stop_watcher();
        let Some(repo_root) = self.session.repo_root().map(Path::to_path_buf) else {
            return;
        };
        match watch_review_path(&repo_root) {
            Ok(handle) => self.watcher = Some(handle),
            Err(error) => {
                self.live.set_enabled(false);
                self.live.end_refresh_error(error.to_string());
                self.set_error(format!("soda: live watch failed: {error}"));
            }
        }
    }

    pub fn stop_watcher(&mut self) {
        if let Some(mut handle) = self.watcher.take() {
            let _ = handle.close();
        }
    }

    /// Polls the filesystem watcher without blocking; refreshes only on relevant workspace events.
    pub fn poll_watcher_once(&mut self) -> bool {
        if self.live.snapshot().mode != ReviewLiveMode::On {
            return false;
        }
        let Some(repo_root) = self.session.repo_root().map(PathBuf::from) else {
            return false;
        };
        let Some(watcher) = self.watcher.as_ref() else {
            return false;
        };
        match watcher.recv_timeout(std::time::Duration::from_millis(0)) {
            Ok(event) => {
                if live_watch_refresh_required(&self.session, &repo_root, &event) {
                    self.live.mark_stale("workspace changed");
                    self.refresh_session("Live updated");
                    true
                } else {
                    false
                }
            }
            Err(ReviewWatchReceiveError::Timeout) => false,
            Err(ReviewWatchReceiveError::Closed) => {
                self.live.end_refresh_error("watch closed".to_owned());
                self.stop_watcher();
                self.set_error("soda: Live review watch closed.");
                true
            }
            Err(ReviewWatchReceiveError::Notify(message)) => {
                self.live.end_refresh_error(message.clone());
                self.set_error(format!("soda: Live review watch failed: {message}"));
                true
            }
            Err(ReviewWatchReceiveError::DebouncerPoisoned) => {
                self.live.end_refresh_error("debouncer poisoned".to_owned());
                self.stop_watcher();
                self.set_error("soda: Live review watch debouncer is unavailable.");
                true
            }
        }
    }

    /// Handles a keyboard event and returns `true` when state changed (needing a redraw).
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_exit = true;
            return true;
        }
        if self.modal.is_some() {
            self.handle_modal_key(key);
            self.dirty = true;
            return true;
        }
        if self.filter_open {
            self.handle_filter_key(key);
            self.dirty = true;
            return true;
        }
        if self.find.open && self.handle_find_key(key) {
            self.dirty = true;
            return true;
        }
        self.handle_normal_key(key)
    }

    /// Handles a mouse click or scroll wheel event using the latest rendered `LayoutRegions`.
    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> bool {
        if self.modal.is_some() {
            match mouse.kind {
                MouseEventKind::ScrollDown => {
                    self.scroll_active_modal(3);
                    self.dirty = true;
                    return true;
                }
                MouseEventKind::ScrollUp => {
                    self.scroll_active_modal(-3);
                    self.dirty = true;
                    return true;
                }
                _ => return false,
            }
        }

        let col = mouse.column;
        let row = mouse.row;
        match mouse.kind {
            MouseEventKind::ScrollDown => {
                if rect_contains(self.regions.sidebar, col, row) {
                    self.step_file(1);
                } else {
                    self.scroll_diff(3);
                }
                self.dirty = true;
                true
            }
            MouseEventKind::ScrollUp => {
                if rect_contains(self.regions.sidebar, col, row) {
                    self.step_file(-1);
                } else {
                    self.scroll_diff(-3);
                }
                self.dirty = true;
                true
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if rect_contains(self.regions.sidebar, col, row) {
                    self.focus = FocusPane::Files;
                    let rel_row = usize::from(row.saturating_sub(self.regions.sidebar.y + 1));
                    self.click_sidebar_row(rel_row);
                    self.dirty = true;
                    return true;
                }
                if rect_contains(self.regions.overview, col, row) {
                    let total = self.cache.visual_rows.len();
                    let height = usize::from(self.regions.overview.height).max(1);
                    if total > 0 {
                        let rel = usize::from(row.saturating_sub(self.regions.overview.y));
                        let target = (rel * total) / height;
                        self.move_cursor_to(target.min(total - 1));
                    }
                    return true;
                }
                if rect_contains(self.regions.diff, col, row) {
                    self.focus = FocusPane::Diff;
                    let rel_row = usize::from(row.saturating_sub(self.regions.diff.y + 1));
                    let visual_idx = self.scroll_y + rel_row;
                    if visual_idx < self.cache.visual_rows.len() {
                        self.move_cursor_to(visual_idx);
                        if matches!(
                            self.cache.visual_rows.get(visual_idx),
                            Some(VisualRow::Fold(_))
                        ) {
                            self.expand_fold_at(visual_idx);
                        }
                    }
                    self.dirty = true;
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    fn click_sidebar_row(&mut self, rel_row: usize) {
        let Ok(projection) = self.navigation.project(
            &self.tree_records,
            &self.selection,
            usize::from(self.regions.sidebar.height.saturating_sub(2)).max(1),
        ) else {
            return;
        };
        let row_idx = projection.scroll_offset + rel_row;
        let Some(row) = projection.rows.get(row_idx) else {
            return;
        };
        match row {
            ReviewPathTreeFlatRow::File { entry, .. } => {
                if let Some(idx) = self
                    .file_identities
                    .iter()
                    .position(|(path, cl)| path == &entry.path && cl == &entry.cl)
                {
                    if let Err(error) = self.select_file_index(idx) {
                        self.set_error(error);
                    }
                }
            }
            ReviewPathTreeFlatRow::Dir { path, expanded, .. } => {
                if *expanded {
                    self.navigation.collapse_directory_path(path);
                } else {
                    self.navigation.expand_directory_path(path);
                }
                self.dirty = true;
            }
        }
    }

    fn scroll_active_modal(&mut self, delta: isize) {
        let Some(modal) = self.modal.as_mut() else {
            return;
        };
        match modal {
            TdiffModal::Blame { scroll, lines, .. } => {
                let max_scroll = lines.len().saturating_sub(1);
                if delta >= 0 {
                    *scroll = scroll.saturating_add(delta as usize).min(max_scroll);
                } else {
                    *scroll = scroll.saturating_sub(delta.unsigned_abs());
                }
            }
            TdiffModal::Help { scroll } => {
                if delta >= 0 {
                    *scroll = scroll.saturating_add(delta as usize);
                } else {
                    *scroll = scroll.saturating_sub(delta.unsigned_abs());
                }
            }
            TdiffModal::ConflictResolver { preview_scroll, .. } => {
                if delta >= 0 {
                    *preview_scroll = preview_scroll.saturating_add(delta as usize);
                } else {
                    *preview_scroll = preview_scroll.saturating_sub(delta.unsigned_abs());
                }
            }
            _ => {}
        }
    }

    fn handle_filter_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.filter_open = false;
                self.filter_input.clear();
                let _ = self
                    .navigation
                    .set_query("", &self.tree_records, &mut self.selection);
                self.set_status("Cleared file filter");
            }
            KeyCode::Enter => {
                self.filter_open = false;
                self.set_status(if self.filter_input.is_empty() {
                    "Filter cleared".to_owned()
                } else {
                    format!("Filtered files by '{}'", self.filter_input)
                });
            }
            KeyCode::Backspace => {
                self.filter_input.pop();
                let _ = self.navigation.set_query(
                    &self.filter_input,
                    &self.tree_records,
                    &mut self.selection,
                );
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.filter_input.push(ch);
                let _ = self.navigation.set_query(
                    &self.filter_input,
                    &self.tree_records,
                    &mut self.selection,
                );
                if let Some(first_visible) = self.visible_file_indices().first().copied() {
                    if first_visible != self.selected_index {
                        let _ = self.select_file_index(first_visible);
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_find_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => {
                self.find.open = false;
                self.set_status("Closed Find");
                true
            }
            KeyCode::Enter | KeyCode::F(3) => {
                let forward = !key.modifiers.contains(KeyModifiers::SHIFT);
                if let Some(matched) = self.find.step(forward).copied() {
                    self.ensure_file_row_visible(matched.row_index);
                    self.set_status(format!("Find: {}", self.find.status_text()));
                } else {
                    self.set_status("Find: 0 matches");
                }
                true
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.find.case_sensitive = !self.find.case_sensitive;
                self.rebuild_diff_cache();
                self.set_status(if self.find.case_sensitive {
                    "Find: case-sensitive"
                } else {
                    "Find: case-insensitive"
                });
                true
            }
            KeyCode::Backspace => {
                self.find.query.pop();
                self.rebuild_diff_cache();
                if let Some(active) = self.find.active_match().copied() {
                    self.ensure_file_row_visible(active.row_index);
                }
                true
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.find.query.push(ch);
                self.rebuild_diff_cache();
                if let Some(active) = self.find.active_match().copied() {
                    self.ensure_file_row_visible(active.row_index);
                }
                true
            }
            _ => false,
        }
    }

    fn handle_normal_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        if ctrl {
            match key.code {
                KeyCode::Char('f') => {
                    self.find.open = true;
                    self.dirty = true;
                    return true;
                }
                KeyCode::Char('b') => {
                    self.sidebar_visible = !self.sidebar_visible;
                    self.dirty = true;
                    return true;
                }
                KeyCode::Char('d') => {
                    self.scroll_diff((self.last_diff_height / 2).max(1) as isize);
                    return true;
                }
                KeyCode::Char('u') => {
                    self.scroll_diff(-((self.last_diff_height / 2).max(1) as isize));
                    return true;
                }
                _ => return false,
            }
        }

        if alt {
            match key.code {
                KeyCode::Down => {
                    self.jump_change(true);
                    return true;
                }
                KeyCode::Up => {
                    self.jump_change(false);
                    return true;
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                if self.thread_drawer_open {
                    self.thread_drawer_open = false;
                    self.dirty = true;
                } else {
                    self.should_exit = true;
                }
            }
            KeyCode::Char('?') | KeyCode::F(1) => {
                self.modal = Some(TdiffModal::Help { scroll: 0 });
                self.dirty = true;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                if self.sidebar_visible {
                    self.focus = match self.focus {
                        FocusPane::Files => FocusPane::Diff,
                        FocusPane::Diff => FocusPane::Files,
                    };
                    self.dirty = true;
                }
            }
            KeyCode::Char('\\') => {
                self.sidebar_visible = !self.sidebar_visible;
                if !self.sidebar_visible {
                    self.focus = FocusPane::Diff;
                }
                self.dirty = true;
            }
            KeyCode::Char('j') => self.step_file(1),
            KeyCode::Char('k') => self.step_file(-1),
            KeyCode::Down => {
                if self.focus == FocusPane::Files {
                    self.step_file(1);
                } else {
                    self.scroll_diff(1);
                }
            }
            KeyCode::Up => {
                if self.focus == FocusPane::Files {
                    self.step_file(-1);
                } else {
                    self.scroll_diff(-1);
                }
            }
            KeyCode::PageDown => self.scroll_diff(self.last_diff_height.max(1) as isize),
            KeyCode::PageUp => self.scroll_diff(-(self.last_diff_height.max(1) as isize)),
            KeyCode::Home => self.move_cursor_to(0),
            KeyCode::End => {
                let last = self.cache.visual_rows.len().saturating_sub(1);
                self.move_cursor_to(last);
            }
            KeyCode::Left => {
                self.scroll_x = self.scroll_x.saturating_sub(4);
                self.dirty = true;
            }
            KeyCode::Right => {
                self.scroll_x = self.scroll_x.saturating_add(4);
                self.dirty = true;
            }
            KeyCode::Char('}') | KeyCode::F(7) if !shift => self.jump_change(true),
            KeyCode::Char('{') | KeyCode::F(7) => self.jump_change(false),
            KeyCode::F(3) => {
                if !self.find.query.is_empty() {
                    if let Some(matched) = self.find.step(!shift).copied() {
                        self.ensure_file_row_visible(matched.row_index);
                        self.set_status(format!("Find: {}", self.find.status_text()));
                    }
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if self.focus == FocusPane::Files {
                    self.focus = FocusPane::Diff;
                    self.dirty = true;
                } else if !self.expand_fold_at(self.cursor_row) {
                    self.scroll_diff(1);
                }
            }
            KeyCode::Char('e') => {
                if let Some(key) = self.file_identities.get(self.selected_index).cloned() {
                    if self.expanded_folds.contains_key(&key) {
                        self.expanded_folds.remove(&key);
                        self.set_status("Collapsed expanded context folds");
                    } else {
                        let all_folds: Vec<Range<usize>> = self
                            .cache
                            .visual_rows
                            .iter()
                            .filter_map(|row| match row {
                                VisualRow::Fold(range) => Some(range.clone()),
                                VisualRow::Source { .. } => None,
                            })
                            .collect();
                        self.expanded_folds.insert(key, all_folds);
                        self.set_status("Expanded all context folds");
                    }
                    self.rebuild_diff_cache();
                }
            }
            KeyCode::Char('v') => {
                self.split = !self.split;
                self.rebuild_diff_cache();
                self.set_status(if self.split {
                    "View: Split (side-by-side)"
                } else {
                    "View: Unified"
                });
            }
            KeyCode::Char('A') => {
                self.all_lines = !self.all_lines;
                self.rebuild_diff_cache();
                self.set_status(if self.all_lines {
                    "Context: All lines"
                } else {
                    "Context: Changes only (folded)"
                });
            }
            KeyCode::Char('W') => {
                self.ignore_whitespace = !self.ignore_whitespace;
                self.rebuild_diff_cache();
                self.set_status(if self.ignore_whitespace {
                    "Whitespace: Ignored"
                } else {
                    "Whitespace: Significant"
                });
            }
            KeyCode::Char('w') => {
                self.show_whitespace = !self.show_whitespace;
                self.dirty = true;
                self.set_status(if self.show_whitespace {
                    "Whitespace markers: Visible"
                } else {
                    "Whitespace markers: Hidden"
                });
            }
            KeyCode::Char('T') => {
                self.theme = self.theme.toggle();
                self.set_status(match self.theme {
                    TdiffTheme::Dark => "Theme: Dark",
                    TdiffTheme::Light => "Theme: Light",
                });
            }
            KeyCode::Char('V') => self.toggle_reviewed(),
            KeyCode::Char('/') => {
                self.filter_open = true;
                self.dirty = true;
            }
            KeyCode::Char('f') => {
                self.find.open = true;
                self.dirty = true;
            }
            KeyCode::Char('[') => {
                if let Ok(changed) = self
                    .navigation
                    .collapse_selected(&self.tree_records, &self.selection)
                {
                    if changed {
                        self.set_status("Collapsed directory");
                    }
                }
            }
            KeyCode::Char(']') => {
                if let Ok(changed) = self
                    .navigation
                    .expand_selected(&self.tree_records, &self.selection)
                {
                    if changed {
                        self.set_status("Expanded directory");
                    }
                }
            }
            KeyCode::Char('u') | KeyCode::F(5) => self.refresh_session("Reloaded review"),
            KeyCode::Char('L') => self.toggle_live_watch(),
            KeyCode::Char('h') => self.open_source_picker(),
            KeyCode::Char('a') => self.open_assign_picker(),
            KeyCode::Char('c') => self.open_chunk_picker(),
            KeyCode::Char('r') => self.open_confirm_file_action(NativeFileAction::Revert),
            KeyCode::Char('K') => self.open_confirm_revert_chunk(),
            KeyCode::Char('R') => self.open_confirm_file_action(NativeFileAction::RevertChangelist),
            KeyCode::Char('s') => self.open_confirm_file_action(NativeFileAction::SubmitChangelist),
            KeyCode::Char('b') => self.open_blame(false),
            KeyCode::Char('B') => self.open_blame(true),
            KeyCode::Char('M') | KeyCode::Char('o') | KeyCode::Char('x') => {
                self.open_conflict_resolver()
            }
            KeyCode::Char('C') => self.open_confirm_merge_tx(true),
            KeyCode::Char('X') => self.open_confirm_merge_tx(false),
            KeyCode::Char('t') => {
                self.thread_drawer_open = !self.thread_drawer_open;
                self.dirty = true;
            }
            KeyCode::Char('n') => self.open_note_compose(),
            KeyCode::Char('m') => self.open_note_reply(),
            KeyCode::Char('y') => self.resolve_selected_thread(),
            KeyCode::Char('d') => self.abandon_selected_thread(),
            KeyCode::Char('Y') => self.export_unresolved_notes(),
            _ => return false,
        }
        true
    }

    /// Computes overview lane marker positions using the shared `diff_layout::Overview` engine.
    pub fn overview_for_height(&self, height: u16) -> Overview {
        Overview {
            left: 0.0,
            top: 0.0,
            bottom: f32::from(height),
            document_height: (self.cache.visual_rows.len().max(1)) as f32,
            bands: self.cache.change_bands.clone(),
        }
    }

    /// Returns the poll interval for the interactive event loop.
    pub fn idle_poll_interval() -> std::time::Duration {
        REVIEW_WATCH_DEBOUNCE.min(std::time::Duration::from_millis(100))
    }

    /// Returns the context fold radius shared with `sd vdiff`.
    pub fn context_radius() -> usize {
        CONTEXT_RADIUS
    }
}

impl Drop for TdiffApp {
    fn drop(&mut self) {
        self.stop_watcher();
    }
}

fn source_label_from_session(session: &NativeReviewSession) -> String {
    let snapshot = session.snapshot();
    match &snapshot.source_identity {
        NativeSourceIdentity::WorkingSet => "working set".to_owned(),
        NativeSourceIdentity::Sidequest { name } => format!("Sidequest: {name}"),
        NativeSourceIdentity::History { oid } => {
            let short = oid.get(..8).unwrap_or(oid);
            format!("history {short}")
        }
        NativeSourceIdentity::Unspecified => "captured".to_owned(),
    }
}

pub(super) fn source_picker_item(source: &VdiffSource) -> SourcePickerItem {
    let identity = NativeSourceIdentity::from_catalogue_id(&source.id);
    if matches!(identity, NativeSourceIdentity::Sidequest { .. }) {
        return SourcePickerItem {
            identity,
            label: source.label.clone(),
            detail: SIDEQUEST_REVIEW_DETAIL.to_owned(),
        };
    }
    let short = source.id.get(..8).unwrap_or(&source.id);
    let mut parts = vec![short.to_owned()];
    if let Some(user) = source.user.as_deref().filter(|value| !value.is_empty()) {
        parts.push(user.to_owned());
    }
    if let Some(date) = source.date.as_deref().filter(|value| !value.is_empty()) {
        parts.push(date.to_owned());
    }
    SourcePickerItem {
        identity,
        label: source.label.clone(),
        detail: parts.join(" · "),
    }
}

fn visual_row_kind(visual_row: &VisualRow, rows: &[DisplayRow]) -> RowKind {
    match visual_row {
        VisualRow::Fold(_) => RowKind::Context,
        VisualRow::Source { old, new } => {
            let old_kind = old
                .and_then(|(idx, _)| rows.get(idx))
                .map_or(RowKind::Context, |row| row.kind);
            let new_kind = new
                .and_then(|(idx, _)| rows.get(idx))
                .map_or(RowKind::Context, |row| row.kind);
            if new_kind == RowKind::Insert {
                RowKind::Insert
            } else if old_kind == RowKind::Delete {
                RowKind::Delete
            } else {
                RowKind::Context
            }
        }
    }
}

fn count_row_stats(rows: &[DisplayRow]) -> (usize, usize) {
    let mut additions = 0;
    let mut deletions = 0;
    for row in rows {
        match row.kind {
            RowKind::Insert => additions += 1,
            RowKind::Delete => deletions += 1,
            RowKind::Context => {}
        }
    }
    (additions, deletions)
}

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

fn unix_millis_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

pub(super) fn project_offline_notes(store: &OfflineCommentStore) -> NativeInlineNotesSnapshot {
    let mut inline_threads = Vec::new();
    let mut open_note_count = 0usize;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for task in store.tasks() {
        let Some(thread) = offline_task_to_inline_thread(task) else {
            continue;
        };
        if !thread.resolved {
            open_note_count += 1;
            *counts.entry(thread.file.clone()).or_insert(0) += 1;
        }
        inline_threads.push(thread);
    }
    NativeInlineNotesSnapshot {
        inline_threads,
        open_note_count,
        file_open_counts: counts.into_iter().collect(),
    }
}

fn offline_task_to_inline_thread(task: &ReviewTask) -> Option<NativeInlineThread> {
    let anchor = task.anchor.as_ref()?;
    let file = anchor.get("file").and_then(Value::as_str)?.to_owned();
    let side = if anchor.get("side").and_then(Value::as_str) == Some("old") {
        NativeNoteSide::Old
    } else {
        NativeNoteSide::New
    };
    let start_line = anchor
        .get("startLine")
        .and_then(Value::as_u64)
        .or_else(|| anchor.get("line").and_then(Value::as_u64))
        .unwrap_or(1);
    let end_line = anchor
        .get("endLine")
        .and_then(Value::as_u64)
        .unwrap_or(start_line);
    let messages = task
        .messages
        .iter()
        .map(|msg| soda_ui_contract::NativeInlineMessage {
            actor: msg.actor.clone(),
            body: msg.body.clone(),
        })
        .collect();
    Some(NativeInlineThread {
        id: task.task_id.clone(),
        file,
        side,
        start_line,
        end_line,
        resolved: task.status != ReviewTaskStatus::Active,
        messages,
    })
}
