use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use serde_json::{json, Value};

use crate::review_export::{OfflineCommentStore, ReviewAnchor, ReviewTask, ReviewTaskStatus};
use crate::review_file_navigation::{
    build_review_file_index, build_review_path_tree, create_review_file_identifier,
    filter_review_file_index, filter_review_path_tree, flatten_review_path_tree,
    format_review_file_completeness, step_review_file_selection, FlattenReviewPathTreeOptions,
    ReviewCompletenessStyle, ReviewFileIndex, ReviewFileIndexEntry, ReviewPathTreeFlatRow,
};
use crate::review_live_watch::{
    ReviewLiveMode, ReviewLiveSnapshot, ReviewLiveState, ReviewWatchHandle,
    ReviewWatchReceiveError, REVIEW_WATCH_DEBOUNCE,
};
use crate::review_tdiff::sanitize_terminal_text;

mod app;
mod app_modals;
mod terminal;
mod ui;

pub use app::{
    DiffCache, FileEntrySummary, FocusPane, LayoutRegions, PendingConfirmAction, SourcePickerItem,
    TdiffApp, TdiffModal, TdiffTheme,
};
pub use ui::render_app;

const THREAD_PANEL_ROWS: u16 = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InteractiveCommand {
    Exit,
    Next,
    Previous,
    ScrollDown,
    ScrollUp,
    PageDown,
    PageUp,
    ScrollTop,
    ScrollBottom,
    Reload,
    ToggleLive,
    Source,
    Assign,
    Chunk,
    Revert,
    RevertChangelist,
    SubmitChangelist,
    ResolveTakeReference,
    ResolveTakeChunk,
    ThreadOverlay,
    ThreadCompose,
    ThreadReply,
    ThreadResolve,
    ThreadAbandon,
    SearchFiles,
    CollapseDirectory,
    ExpandDirectory,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InteractiveRunOutcome {
    Completed,
    Sigterm,
}

impl InteractiveRunOutcome {
    pub fn exit_code(self) -> u8 {
        match self {
            Self::Completed => 0,
            Self::Sigterm => 143,
        }
    }

    pub fn message(self) -> Option<&'static str> {
        match self {
            Self::Completed => None,
            Self::Sigterm => Some("soda: terminal review interrupted by SIGTERM."),
        }
    }
}

pub fn sigterm_outcome(requested: &AtomicBool) -> Option<InteractiveRunOutcome> {
    requested
        .load(Ordering::Relaxed)
        .then_some(InteractiveRunOutcome::Sigterm)
}

struct SigtermRegistration {
    requested: Arc<AtomicBool>,
    #[cfg(unix)]
    registration: signal_hook::SigId,
}

impl SigtermRegistration {
    fn register() -> Result<Self, String> {
        let requested = Arc::new(AtomicBool::new(false));
        #[cfg(unix)]
        {
            let registration = signal_hook::flag::register(
                signal_hook::consts::signal::SIGTERM,
                Arc::clone(&requested),
            )
            .map_err(|error| {
                format!("soda: could not register terminal SIGTERM handler: {error}")
            })?;
            Ok(Self {
                requested,
                registration,
            })
        }
        #[cfg(not(unix))]
        {
            Ok(Self { requested })
        }
    }

    fn requested(&self) -> &AtomicBool {
        &self.requested
    }
}

impl Drop for SigtermRegistration {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            signal_hook::low_level::unregister(self.registration);
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReviewViewport {
    offset: usize,
}

impl ReviewViewport {
    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn reset(&mut self) {
        self.offset = 0;
    }

    pub fn reconcile(&mut self, content_lines: usize, visible_lines: usize) {
        self.offset = self.offset.min(max_scroll(content_lines, visible_lines));
    }

    pub fn apply(
        &mut self,
        command: InteractiveCommand,
        visible_lines: usize,
        content_lines: usize,
    ) {
        let page = visible_lines.max(1);
        let maximum = max_scroll(content_lines, visible_lines);
        self.offset = match command {
            InteractiveCommand::ScrollDown => self.offset.saturating_add(1).min(maximum),
            InteractiveCommand::ScrollUp => self.offset.saturating_sub(1),
            InteractiveCommand::PageDown => self.offset.saturating_add(page).min(maximum),
            InteractiveCommand::PageUp => self.offset.saturating_sub(page),
            InteractiveCommand::ScrollTop => 0,
            InteractiveCommand::ScrollBottom => maximum,
            _ => self.offset,
        };
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReviewTerminalLayout {
    pub navigation_width: u16,
    pub separator_width: u16,
    pub diff_width: u16,
    pub body_height: u16,
    pub chrome_height: u16,
}

pub fn review_terminal_layout(
    width: u16,
    height: u16,
    thread_panel_open: bool,
) -> ReviewTerminalLayout {
    let separator_width = u16::from(width >= 3);
    let content_width = width.saturating_sub(separator_width);
    let navigation_width = if content_width >= 2 {
        content_width / 3
    } else {
        0
    };
    let diff_width = content_width.saturating_sub(navigation_width);
    let overlay_height = if thread_panel_open {
        THREAD_PANEL_ROWS.min(height.saturating_sub(4))
    } else {
        0
    };
    let chrome_height = (4 + overlay_height).min(height);
    ReviewTerminalLayout {
        navigation_width,
        separator_width,
        diff_width,
        body_height: height.saturating_sub(chrome_height),
        chrome_height,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewFileNavigationProjection {
    pub rows: Vec<ReviewPathTreeFlatRow>,
    pub total: usize,
    pub visible: usize,
    pub selected_row: Option<usize>,
    pub scroll_offset: usize,
    pub completeness: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReviewFileNavigation {
    query: String,
    expanded_paths: BTreeSet<String>,
}

impl ReviewFileNavigation {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(
        &mut self,
        query: &str,
        records: &[Value],
        selection: &mut ReviewSelection,
    ) -> Result<(), String> {
        self.query = query.to_owned();
        self.reconcile_selection(records, selection)
    }

    pub fn reconcile_selection(
        &self,
        records: &[Value],
        selection: &mut ReviewSelection,
    ) -> Result<(), String> {
        let index = review_file_index(records)?;
        let filtered = filter_review_file_index(&index, &self.query);
        if filtered.files.is_empty() {
            return Ok(());
        }
        let selected_id = selection.key();
        if selected_id
            .is_none_or(|selected_id| !filtered.files.iter().any(|entry| entry.id == selected_id))
        {
            selection.select_id(&index, &filtered.files[0].id);
        }
        Ok(())
    }

    pub fn move_selection(
        &self,
        records: &[Value],
        selection: &mut ReviewSelection,
        delta: isize,
    ) -> Result<bool, String> {
        let index = review_file_index(records)?;
        let filtered = filter_review_file_index(&index, &self.query);
        if filtered.files.is_empty() {
            return Ok(false);
        }
        let current = selection
            .key()
            .and_then(|selected| filtered.files.iter().position(|entry| entry.id == selected))
            .unwrap_or(0);
        let next = step_review_file_selection(current, filtered.files.len(), delta);
        selection.select_id(&index, &filtered.files[next].id);
        Ok(true)
    }

    pub fn expand_selected(
        &mut self,
        records: &[Value],
        selection: &ReviewSelection,
    ) -> Result<bool, String> {
        let Some(entry) = selected_index_entry(records, selection)? else {
            return Ok(false);
        };
        for path in review_path_ancestors(&entry.path) {
            if self.expanded_paths.insert(path) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn collapse_selected(
        &mut self,
        records: &[Value],
        selection: &ReviewSelection,
    ) -> Result<bool, String> {
        let Some(entry) = selected_index_entry(records, selection)? else {
            return Ok(false);
        };
        for path in review_path_ancestors(&entry.path).into_iter().rev() {
            if self.expanded_paths.remove(&path) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn expand_directory_path(&mut self, path: &str) -> bool {
        self.expanded_paths.insert(path.to_owned())
    }

    pub fn collapse_directory_path(&mut self, path: &str) -> bool {
        self.expanded_paths.remove(path)
    }

    pub fn project(
        &self,
        records: &[Value],
        selection: &ReviewSelection,
        viewport_rows: usize,
    ) -> Result<ReviewFileNavigationProjection, String> {
        let index = review_file_index(records)?;
        let tree = build_review_path_tree(&index.files).map_err(review_file_navigation_error)?;
        let filtered_tree = filter_review_path_tree(&tree, &self.query);
        let rows = flatten_review_path_tree(
            &filtered_tree,
            FlattenReviewPathTreeOptions {
                expand_all: !self.query.trim().is_empty(),
                expanded_paths: Some(self.expanded_paths.clone()),
            },
        );
        let selected = selected_index_entry_from_index(&index, selection);
        let selected_row = selected.and_then(|entry| selected_navigation_row(&rows, entry));
        let scroll_offset = selected_row
            .map(|row| centered_viewport_start(row, rows.len(), viewport_rows))
            .unwrap_or(0);
        Ok(ReviewFileNavigationProjection {
            rows,
            total: index.total,
            visible: filtered_tree.file_count,
            selected_row,
            scroll_offset,
            completeness: format_review_file_completeness(
                if index.total == 0 {
                    0
                } else {
                    selection.index() + 1
                },
                index.total,
                ReviewCompletenessStyle::Short,
            ),
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ActionInput {
    pub changelist: Option<String>,
    pub line: Option<String>,
    pub reference: Option<String>,
    pub chunk: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewThreadPanel {
    open: bool,
    selected_task_id: Option<String>,
    composer: String,
    selected_line: u64,
    comments: OfflineCommentStore,
}

impl Default for ReviewThreadPanel {
    fn default() -> Self {
        Self {
            open: false,
            selected_task_id: None,
            composer: String::new(),
            selected_line: 1,
            comments: OfflineCommentStore::default(),
        }
    }
}

impl ReviewThreadPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn selected_task_id(&self) -> Option<&str> {
        self.selected_task_id.as_deref()
    }

    pub fn threads(&self) -> &[ReviewTask] {
        self.comments.tasks()
    }

    fn sync_selection(&mut self) {
        if self.selected_task_id.as_deref().is_none_or(|selected| {
            !self
                .comments
                .tasks()
                .iter()
                .any(|task| task.task_id == selected)
        }) {
            self.selected_task_id = self
                .comments
                .tasks()
                .first()
                .map(|task| task.task_id.clone());
        }
    }

    fn selected_thread(&self) -> Option<&ReviewTask> {
        self.selected_task_id
            .as_deref()
            .and_then(|selected| {
                self.comments
                    .tasks()
                    .iter()
                    .find(|task| task.task_id == selected)
            })
            .or_else(|| self.comments.tasks().first())
    }
}

pub fn apply_thread_command(
    panel: &mut ReviewThreadPanel,
    command: InteractiveCommand,
    selected_file: Option<&str>,
    message: Option<&str>,
) -> Result<String, String> {
    if command == InteractiveCommand::ThreadOverlay {
        panel.open = !panel.open;
        if panel.open {
            panel.sync_selection();
        }
        return Ok(if panel.open {
            "threads open"
        } else {
            "threads closed"
        }
        .to_owned());
    }

    panel.open = true;
    let body = message.unwrap_or("").trim().to_owned();
    panel.composer = body.clone();

    match command {
        InteractiveCommand::ThreadCompose => {
            if body.is_empty() {
                return Ok("compose cancelled".to_owned());
            }
            let file = selected_file
                .map(str::trim)
                .filter(|file| !file.is_empty())
                .ok_or_else(|| "soda: no selected review file for note.".to_owned())?;
            let task = panel
                .comments
                .create_thread(
                    &body,
                    "human",
                    Some(ReviewAnchor {
                        file: file.to_owned(),
                        side: None,
                        line: Some(panel.selected_line),
                        start_line: None,
                        end_line: None,
                    }),
                )
                .map_err(|error| format!("soda: could not create review note: {error}"))?;
            panel.selected_task_id = Some(task.task_id.clone());
            panel.sync_selection();
            Ok(format!("note {}", task.task_id))
        }
        InteractiveCommand::ThreadReply => {
            if body.is_empty() {
                return Ok("reply cancelled".to_owned());
            }
            panel.sync_selection();
            let task_id = panel
                .selected_task_id
                .clone()
                .ok_or_else(|| "soda: no selected review thread.".to_owned())?;
            panel
                .comments
                .reply(&task_id, &body, "human")
                .map_err(|error| format!("soda: could not reply to review thread: {error}"))?;
            panel.sync_selection();
            Ok(format!("reply {task_id}"))
        }
        InteractiveCommand::ThreadResolve | InteractiveCommand::ThreadAbandon => {
            panel.sync_selection();
            let task_id = panel
                .selected_task_id
                .clone()
                .ok_or_else(|| "soda: no selected review thread.".to_owned())?;
            let note = (!body.is_empty()).then_some(body.as_str());
            if command == InteractiveCommand::ThreadResolve {
                panel
                    .comments
                    .set_status(&task_id, ReviewTaskStatus::Resolved, note, "human")
                    .map_err(|error| format!("soda: could not resolve review thread: {error}"))?;
                panel.sync_selection();
                Ok(format!("resolved {task_id}"))
            } else {
                panel
                    .comments
                    .set_status(&task_id, ReviewTaskStatus::Abandoned, note, "human")
                    .map_err(|error| format!("soda: could not abandon review thread: {error}"))?;
                panel.sync_selection();
                Ok(format!("abandoned {task_id}"))
            }
        }
        _ => Err("soda: selected terminal command is not a review thread action.".to_owned()),
    }
}

pub fn thread_overlay_rows(
    panel: &ReviewThreadPanel,
    selected_file: Option<&str>,
    width: u16,
) -> Vec<String> {
    if !panel.open {
        return Vec::new();
    }
    let selected = panel.selected_thread();
    let file = sanitize_terminal_text(selected_file.unwrap_or(""));
    let preview =
        sanitize_terminal_text(selected.map(|task| task.body.as_str()).unwrap_or("(empty)"));
    let task_id = sanitize_terminal_text(selected.map(|task| task.task_id.as_str()).unwrap_or("-"));
    let status = selected
        .map(|task| review_task_status_label(task.status))
        .unwrap_or("");
    let composer = sanitize_terminal_text(&panel.composer);
    [
        "-".repeat(usize::from(width)),
        format!(" THREADS {file}:{}", panel.selected_line),
        format!(" > {task_id} {status} {preview}"),
        format!(" composer {composer}"),
        " n compose   m reply   y resolve   d abandon   t close".to_owned(),
        String::new(),
    ]
    .into_iter()
    .map(|row| truncate_to_width(&row, width))
    .collect()
}

fn review_task_status_label(status: ReviewTaskStatus) -> &'static str {
    match status {
        ReviewTaskStatus::Active => "active",
        ReviewTaskStatus::Resolved => "resolved",
        ReviewTaskStatus::Abandoned => "abandoned",
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReviewSelection {
    index: usize,
    key: Option<String>,
}

impl ReviewSelection {
    pub fn index(&self) -> usize {
        self.index
    }

    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    pub fn selected<'a>(&self, records: &'a [Value]) -> Result<Option<&'a Value>, String> {
        let index = review_file_index(records)?;
        Ok(selected_index_entry_from_index(&index, self)
            .and_then(|entry| review_record_by_id(records, &entry.id)))
    }

    pub fn move_by(&mut self, records: &[Value], delta: isize) -> Result<(), String> {
        let index = review_file_index(records)?;
        if index.files.is_empty() {
            self.index = 0;
            self.key = None;
            return Ok(());
        }
        self.index = step_review_file_selection(self.index, index.files.len(), delta);
        self.key = index.files.get(self.index).map(|entry| entry.id.clone());
        Ok(())
    }

    pub fn reconcile(&mut self, records: &[Value]) -> Result<(), String> {
        let index = review_file_index(records)?;
        if index.files.is_empty() {
            self.index = 0;
            self.key = None;
            return Ok(());
        }
        if let Some(key) = self.key.as_deref() {
            if let Some(position) = index.files.iter().position(|entry| entry.id == key) {
                self.index = position;
                return Ok(());
            }
        }
        self.index = self.index.min(index.files.len() - 1);
        self.key = index.files.get(self.index).map(|entry| entry.id.clone());
        Ok(())
    }

    fn select_id(&mut self, index: &ReviewFileIndex, id: &str) {
        if let Some(position) = index.files.iter().position(|entry| entry.id == id) {
            self.index = position;
            self.key = Some(id.to_owned());
        }
    }

    pub fn select_key(&mut self, id: &str, records: &[Value]) -> Result<(), String> {
        let index = review_file_index(records)?;
        self.select_id(&index, id);
        Ok(())
    }
}

pub trait TerminalLifecycle {
    fn enter(&mut self) -> Result<(), String>;
    fn exit(&mut self) -> Result<(), String>;
}

pub trait TerminalControl {
    fn enable_raw_mode(&mut self) -> Result<(), String>;
    fn disable_raw_mode(&mut self) -> Result<(), String>;
    fn enter_alternate_screen(&mut self) -> Result<(), String>;
    fn leave_alternate_screen(&mut self) -> Result<(), String>;
    fn hide_cursor(&mut self) -> Result<(), String>;
    fn show_cursor(&mut self) -> Result<(), String>;
    fn clear_screen(&mut self) -> Result<(), String>;
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TerminalSessionState {
    raw_mode: bool,
    alternate_screen: bool,
    cursor_hidden: bool,
}

impl TerminalSessionState {
    pub fn is_active(&self) -> bool {
        self.raw_mode || self.alternate_screen || self.cursor_hidden
    }

    pub fn enter(&mut self, control: &mut impl TerminalControl) -> Result<(), String> {
        self.raw_mode = true;
        if let Err(error) = control.enable_raw_mode() {
            return self.enter_failed(control, error);
        }

        self.alternate_screen = true;
        if let Err(error) = control.enter_alternate_screen() {
            return self.enter_failed(control, error);
        }

        self.cursor_hidden = true;
        if let Err(error) = control.hide_cursor() {
            return self.enter_failed(control, error);
        }

        if let Err(error) = control.clear_screen() {
            return self.enter_failed(control, error);
        }
        Ok(())
    }

    pub fn exit(&mut self, control: &mut impl TerminalControl) -> Result<(), String> {
        let mut errors = Vec::new();
        if self.cursor_hidden {
            match control.show_cursor() {
                Ok(()) => self.cursor_hidden = false,
                Err(error) => errors.push(error),
            }
        }
        if self.alternate_screen {
            match control.leave_alternate_screen() {
                Ok(()) => self.alternate_screen = false,
                Err(error) => errors.push(error),
            }
        }
        if self.raw_mode {
            match control.disable_raw_mode() {
                Ok(()) => self.raw_mode = false,
                Err(error) => errors.push(error),
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    fn enter_failed(
        &mut self,
        control: &mut impl TerminalControl,
        error: String,
    ) -> Result<(), String> {
        match self.exit(control) {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(format!(
                "{error}; terminal restoration failed: {cleanup_error}"
            )),
        }
    }
}

pub fn with_terminal_session<T, R>(
    terminal: &mut T,
    work: impl FnOnce(&mut T) -> Result<R, String>,
) -> Result<R, String>
where
    T: TerminalLifecycle,
{
    terminal.enter()?;
    let result = work(terminal);
    let exit = terminal.exit();
    match (result, exit) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(exit_error)) => Err(format!(
            "{error}; soda: terminal restoration failed: {exit_error}"
        )),
    }
}

pub fn command_for_key(key: KeyEvent) -> Option<InteractiveCommand> {
    if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
        return None;
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return Some(InteractiveCommand::Exit);
    }
    match key.code {
        KeyCode::Char('q') | KeyCode::Esc => Some(InteractiveCommand::Exit),
        KeyCode::Char('j') => Some(InteractiveCommand::Next),
        KeyCode::Char('k') => Some(InteractiveCommand::Previous),
        KeyCode::Down => Some(InteractiveCommand::ScrollDown),
        KeyCode::Up => Some(InteractiveCommand::ScrollUp),
        KeyCode::PageDown => Some(InteractiveCommand::PageDown),
        KeyCode::PageUp => Some(InteractiveCommand::PageUp),
        KeyCode::Home => Some(InteractiveCommand::ScrollTop),
        KeyCode::End => Some(InteractiveCommand::ScrollBottom),
        KeyCode::Char('u') => Some(InteractiveCommand::Reload),
        KeyCode::Char('L') => Some(InteractiveCommand::ToggleLive),
        KeyCode::Char('h') => Some(InteractiveCommand::Source),
        KeyCode::Char('a') => Some(InteractiveCommand::Assign),
        KeyCode::Char('c') => Some(InteractiveCommand::Chunk),
        KeyCode::Char('r') => Some(InteractiveCommand::Revert),
        KeyCode::Char('R') => Some(InteractiveCommand::RevertChangelist),
        KeyCode::Char('s') => Some(InteractiveCommand::SubmitChangelist),
        KeyCode::Char('o') => Some(InteractiveCommand::ResolveTakeReference),
        KeyCode::Char('x') => Some(InteractiveCommand::ResolveTakeChunk),
        KeyCode::Char('t') => Some(InteractiveCommand::ThreadOverlay),
        KeyCode::Char('n') => Some(InteractiveCommand::ThreadCompose),
        KeyCode::Char('m') => Some(InteractiveCommand::ThreadReply),
        KeyCode::Char('y') => Some(InteractiveCommand::ThreadResolve),
        KeyCode::Char('d') => Some(InteractiveCommand::ThreadAbandon),
        KeyCode::Char('/') => Some(InteractiveCommand::SearchFiles),
        KeyCode::Char('[') => Some(InteractiveCommand::CollapseDirectory),
        KeyCode::Char(']') => Some(InteractiveCommand::ExpandDirectory),
        _ => None,
    }
}

pub fn format_live_status(snapshot: &ReviewLiveSnapshot) -> String {
    match snapshot.state {
        ReviewLiveState::Refreshing => "Live refreshing".to_owned(),
        ReviewLiveState::Stale => format!(
            "Live stale: {}",
            snapshot.error.as_deref().unwrap_or("workspace changed")
        ),
        ReviewLiveState::Error => format!(
            "Live error: {}",
            snapshot.error.as_deref().unwrap_or("unknown error")
        ),
        ReviewLiveState::Idle | ReviewLiveState::Live => {
            if snapshot.mode == ReviewLiveMode::On {
                "Live on".to_owned()
            } else {
                "Live off".to_owned()
            }
        }
    }
}

pub fn action_requires_confirmation(command: InteractiveCommand) -> bool {
    matches!(
        command,
        InteractiveCommand::Revert
            | InteractiveCommand::RevertChangelist
            | InteractiveCommand::SubmitChangelist
            | InteractiveCommand::ResolveTakeReference
            | InteractiveCommand::ResolveTakeChunk
    )
}

pub fn build_action(
    command: InteractiveCommand,
    selected: &Value,
    input: &ActionInput,
) -> Result<Value, String> {
    let file = required_string(
        selected.get("path").and_then(Value::as_str),
        "selected file path",
    )?;
    match command {
        InteractiveCommand::Assign => Ok(json!({
            "action": "assign",
            "files": [file],
            "cl": required_string(input.changelist.as_deref(), "changelist")?,
        })),
        InteractiveCommand::Chunk => {
            let line = parse_positive_line(&required_string(input.line.as_deref(), "line")?)?;
            Ok(json!({
                "action": "chunk",
                "file": file,
                "cl": required_string(input.changelist.as_deref(), "changelist")?,
                "line": line,
            }))
        }
        InteractiveCommand::Revert => Ok(json!({
            "action": "revert",
            "files": [file],
        })),
        InteractiveCommand::RevertChangelist => Ok(json!({
            "action": "revertCl",
            "cl": required_string(
                selected.get("cl").and_then(Value::as_str),
                "selected changelist",
            )?,
        })),
        InteractiveCommand::SubmitChangelist => Ok(json!({
            "action": "submitCl",
            "cl": required_string(
                selected.get("cl").and_then(Value::as_str),
                "selected changelist",
            )?,
        })),
        InteractiveCommand::ResolveTakeReference => Ok(json!({
            "action": "resolveTakeRef",
            "path": file,
            "ref": required_string(input.reference.as_deref(), "reference")?,
        })),
        InteractiveCommand::ResolveTakeChunk => Ok(json!({
            "action": "resolveTakeChunk",
            "path": file,
            "chunk": required_string(input.chunk.as_deref(), "chunk")?,
            "ref": required_string(input.reference.as_deref(), "reference")?,
        })),
        _ => Err("soda: selected terminal command is not a review action.".to_owned()),
    }
}

pub fn run(
    args: &[String],
    working_dir: &Path,
    stdin_text: Option<&str>,
) -> Result<InteractiveRunOutcome, String> {
    let mut app = TdiffApp::open(args, working_dir, stdin_text)?;
    let sigterm = SigtermRegistration::register()?;
    terminal::run_tui(&mut app, sigterm.requested())
}

pub fn poll_live_watch(watcher: &ReviewWatchHandle) -> Result<bool, String> {
    match watcher.recv_timeout(REVIEW_WATCH_DEBOUNCE) {
        Ok(_) => Ok(true),
        Err(ReviewWatchReceiveError::Timeout) => Ok(false),
        Err(ReviewWatchReceiveError::Closed) => Err("soda: Live review watch closed.".to_owned()),
        Err(ReviewWatchReceiveError::Notify(message)) => {
            Err(format!("soda: Live review watch failed: {message}"))
        }
        Err(ReviewWatchReceiveError::DebouncerPoisoned) => {
            Err("soda: Live review watch debouncer is unavailable.".to_owned())
        }
    }
}

fn parse_positive_line(value: &str) -> Result<u64, String> {
    let digits = value.strip_prefix('+').unwrap_or(value);
    let digit_count = digits
        .as_bytes()
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digit_count == 0 {
        return Err("line must be a positive integer".to_owned());
    }
    let line = digits[..digit_count]
        .parse::<u64>()
        .map_err(|_| "line must be a positive integer".to_owned())?;
    if line == 0 {
        return Err("line must be a positive integer".to_owned());
    }
    Ok(line)
}

fn truncate_to_width(value: &str, width: u16) -> String {
    value.chars().take(usize::from(width)).collect()
}

fn review_file_navigation_error(
    error: crate::review_file_navigation::ReviewFileNavigationError,
) -> String {
    format!("soda: could not build review file navigation: {error}")
}

fn review_file_index(records: &[Value]) -> Result<ReviewFileIndex, String> {
    build_review_file_index(records).map_err(review_file_navigation_error)
}

fn selected_index_entry(
    records: &[Value],
    selection: &ReviewSelection,
) -> Result<Option<ReviewFileIndexEntry>, String> {
    let index = review_file_index(records)?;
    Ok(selected_index_entry_from_index(&index, selection).cloned())
}

fn selected_index_entry_from_index<'a>(
    index: &'a ReviewFileIndex,
    selection: &ReviewSelection,
) -> Option<&'a ReviewFileIndexEntry> {
    selection
        .key()
        .and_then(|selected| index.files.iter().find(|entry| entry.id == selected))
        .or_else(|| index.files.get(selection.index()))
}

fn review_record_by_id<'a>(records: &'a [Value], id: &str) -> Option<&'a Value> {
    records.iter().find(|record| {
        record.get("kind").and_then(Value::as_str) == Some("file")
            && create_review_file_identifier(record) == id
    })
}

fn review_path_ancestors(path: &str) -> Vec<String> {
    let normalized = path.replace('\\', "/");
    let segments = normalized
        .trim_start_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    let mut ancestors = Vec::new();
    for end in 1..segments.len() {
        ancestors.push(segments[..end].join("/"));
    }
    ancestors
}

fn selected_navigation_row(
    rows: &[ReviewPathTreeFlatRow],
    selected: &ReviewFileIndexEntry,
) -> Option<usize> {
    if let Some(index) = rows.iter().position(|row| {
        matches!(
            row,
            ReviewPathTreeFlatRow::File { entry, .. } if entry.id == selected.id
        )
    }) {
        return Some(index);
    }
    let selected_path = selected.path.replace('\\', "/");
    rows.iter()
        .enumerate()
        .filter_map(|(index, row)| match row {
            ReviewPathTreeFlatRow::Dir { depth, path, .. }
                if selected_path == *path
                    || selected_path
                        .strip_prefix(path)
                        .is_some_and(|suffix| suffix.starts_with('/')) =>
            {
                Some((index, *depth))
            }
            _ => None,
        })
        .max_by_key(|(_, depth)| *depth)
        .map(|(index, _)| index)
}

fn centered_viewport_start(selected: usize, total: usize, viewport: usize) -> usize {
    if viewport == 0 {
        return 0;
    }
    selected
        .saturating_sub(viewport / 2)
        .min(total.saturating_sub(viewport))
}

fn required_string(value: Option<&str>, name: &str) -> Result<String, String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{name} is required"))
}

fn max_scroll(content_lines: usize, visible_lines: usize) -> usize {
    content_lines.saturating_sub(visible_lines)
}
