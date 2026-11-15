use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Stdout, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{execute, queue};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::review_app::ReviewApp;
use crate::review_captured::resolve_offline_review_source;
use crate::review_file_navigation::{
    build_review_file_index, build_review_path_tree, create_review_file_identifier,
    filter_review_file_index, filter_review_path_tree, flatten_review_path_tree,
    format_review_file_completeness, step_review_file_selection, FlattenReviewPathTreeOptions,
    ReviewCompletenessStyle, ReviewFileIndex, ReviewFileIndexEntry, ReviewPathTreeFlatRow,
};
use crate::review_live_watch::{
    watch_review_path, ReviewLiveMode, ReviewLiveSession, ReviewLiveSnapshot, ReviewLiveState,
    ReviewWatchHandle, ReviewWatchReceiveError, REVIEW_WATCH_DEBOUNCE,
};
use crate::review_navigation::{
    acknowledge_review_navigation, acknowledge_review_navigation_locked, ReviewNavigationAckStatus,
    ReviewNavigationTarget,
};
use crate::review_providers::{
    create_review_providers, ReviewDiffOptions, ReviewProviderOptions, VdiffSource,
};
use crate::review_records::normalize_vdiff_records;
use crate::review_sessions::{
    self, acquire_review_writer_guard, BindReviewSessionInput, BoundReviewSession,
    ReviewRuntimeKind, ReviewSessionRuntimeInput, ReviewSessionSurface,
};
use crate::review_source::{ResolvedReviewSource, ReviewActiveSource, ReviewSourceKind};
use crate::review_tdiff::{
    parse_request, provider_options_for_request, sanitize_terminal_text, ReviewTdiffRequest,
};
use crate::sidecar::write_json_atomic;
use crate::task_journal::threads::{
    abandon_review_task, list_review_tasks, post_review_task, resolve_review_task,
    ListReviewTasksInput, PostReviewTaskInput, ReviewTask, ReviewTaskStatus, TaskMutationInput,
};

const THREAD_SESSION_UNAVAILABLE: &str =
    "soda: review notes are unavailable until a soda workspace session binds.";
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
    threads: Vec<ReviewTask>,
}

impl Default for ReviewThreadPanel {
    fn default() -> Self {
        Self {
            open: false,
            selected_task_id: None,
            composer: String::new(),
            selected_line: 1,
            threads: Vec::new(),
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
        &self.threads
    }

    fn refresh(&mut self, bound: Option<&BoundReviewSession>) -> Result<(), String> {
        let Some(bound) = bound else {
            self.threads.clear();
            self.selected_task_id = None;
            return Ok(());
        };
        self.threads = list_review_tasks(ListReviewTasksInput {
            workspace_dir: bound.workspace_dir.clone(),
            session_id: bound.session_id.clone(),
            state: None,
        })
        .map_err(|error| format!("soda: could not refresh review threads: {error}"))?;
        if self
            .selected_task_id
            .as_deref()
            .is_none_or(|selected| !self.threads.iter().any(|task| task.task_id == selected))
        {
            self.selected_task_id = self.threads.first().map(|task| task.task_id.clone());
        }
        Ok(())
    }

    fn selected_thread(&self) -> Option<&ReviewTask> {
        self.selected_task_id
            .as_deref()
            .and_then(|selected| self.threads.iter().find(|task| task.task_id == selected))
            .or_else(|| self.threads.first())
    }
}

pub fn apply_thread_command(
    panel: &mut ReviewThreadPanel,
    command: InteractiveCommand,
    bound: Option<&BoundReviewSession>,
    selected_file: Option<&str>,
    message: Option<&str>,
) -> Result<String, String> {
    if command == InteractiveCommand::ThreadOverlay {
        panel.open = !panel.open;
        if panel.open {
            panel.refresh(bound)?;
        }
        return Ok(if panel.open {
            "threads open"
        } else {
            "threads closed"
        }
        .to_owned());
    }

    let bound = bound.ok_or_else(|| THREAD_SESSION_UNAVAILABLE.to_owned())?;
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
            let task = post_review_task(PostReviewTaskInput {
                workspace_dir: bound.workspace_dir.clone(),
                session_id: bound.session_id.clone(),
                body,
                task_id: None,
                actor: Some("human".to_owned()),
                anchor: Some(json!({"file": file, "line": panel.selected_line})),
                now: None,
            })
            .map_err(|error| format!("soda: could not create review note: {error}"))?;
            panel.selected_task_id = Some(task.task_id.clone());
            panel.refresh(Some(bound))?;
            Ok(format!("note {}", task.task_id))
        }
        InteractiveCommand::ThreadReply => {
            if body.is_empty() {
                return Ok("reply cancelled".to_owned());
            }
            panel.refresh(Some(bound))?;
            let task_id = panel
                .selected_task_id
                .clone()
                .ok_or_else(|| "soda: no selected review thread.".to_owned())?;
            post_review_task(PostReviewTaskInput {
                workspace_dir: bound.workspace_dir.clone(),
                session_id: bound.session_id.clone(),
                body,
                task_id: Some(task_id.clone()),
                actor: Some("human".to_owned()),
                anchor: None,
                now: None,
            })
            .map_err(|error| format!("soda: could not reply to review thread: {error}"))?;
            panel.refresh(Some(bound))?;
            Ok(format!("reply {task_id}"))
        }
        InteractiveCommand::ThreadResolve | InteractiveCommand::ThreadAbandon => {
            panel.refresh(Some(bound))?;
            let task_id = panel
                .selected_task_id
                .clone()
                .ok_or_else(|| "soda: no selected review thread.".to_owned())?;
            let input = TaskMutationInput {
                workspace_dir: bound.workspace_dir.clone(),
                session_id: bound.session_id.clone(),
                task_id: task_id.clone(),
                actor: Some("human".to_owned()),
                message: (!body.is_empty()).then_some(body),
                reason: None,
                if_match_rev: None,
                now: None,
            };
            if command == InteractiveCommand::ThreadResolve {
                resolve_review_task(input)
                    .map_err(|error| format!("soda: could not resolve review thread: {error}"))?;
                panel.refresh(Some(bound))?;
                Ok(format!("resolved {task_id}"))
            } else {
                abandon_review_task(input)
                    .map_err(|error| format!("soda: could not abandon review thread: {error}"))?;
                panel.refresh(Some(bound))?;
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
    let request = parse_request(args).map_err(|error| error.to_string())?;
    let mut review = InteractiveReview::load(&request, working_dir, stdin_text)?;
    let mut selection = ReviewSelection::default();
    selection.reconcile(&review.records)?;
    let mut navigation = ReviewFileNavigation::default();
    let mut viewport = ReviewViewport::default();
    let bound = bind_review_session(working_dir, &review)?;
    let sigterm = SigtermRegistration::register()?;
    let mut terminal = CrosstermTerminal::new();
    let terminal_result = with_terminal_session(&mut terminal, |terminal| {
        run_loop(
            terminal,
            &mut review,
            &mut selection,
            &mut navigation,
            &mut viewport,
            bound.as_ref(),
            sigterm.requested(),
        )
    });
    let cleanup = review_sessions::try_dispose_bound_review_session(bound.as_ref())
        .map_err(|error| format!("soda: could not dispose tdiff review session: {error}"));
    match (terminal_result, cleanup) {
        (Ok(outcome), Ok(_)) => Ok(outcome),
        (Err(error), Ok(_)) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup_error)) => Err(format!("{error}; {cleanup_error}")),
    }
}

fn run_loop(
    terminal: &mut CrosstermTerminal,
    review: &mut InteractiveReview,
    selection: &mut ReviewSelection,
    navigation: &mut ReviewFileNavigation,
    viewport: &mut ReviewViewport,
    bound: Option<&BoundReviewSession>,
    sigterm: &AtomicBool,
) -> Result<InteractiveRunOutcome, String> {
    let mut status = "ready".to_owned();
    let mut live = ReviewLiveSession::new();
    let mut thread_panel = ReviewThreadPanel::default();
    if let Err(error) = thread_panel.refresh(bound) {
        status = error;
    }
    let mut watcher: Option<ReviewWatchHandle> = None;
    let loop_result = (|| -> Result<InteractiveRunOutcome, String> {
        loop {
            if let Some(outcome) = sigterm_outcome(sigterm) {
                break Ok(outcome);
            }
            terminal.draw(ReviewDrawInput {
                review,
                selection,
                navigation,
                viewport,
                status: &status,
                live: &live.snapshot(),
                thread_panel: &thread_panel,
            })?;
            let command = terminal.next_command(REVIEW_WATCH_DEBOUNCE)?;
            if let Some(outcome) = sigterm_outcome(sigterm) {
                break Ok(outcome);
            }
            let Some(command) = command else {
                if live.snapshot().mode == ReviewLiveMode::On {
                    if let Some(watcher) = watcher.as_ref() {
                        match poll_live_watch(watcher) {
                            Ok(true) => {
                                live.mark_stale("workspace changed");
                                status = "workspace changed".to_owned();
                                terminal.draw(ReviewDrawInput {
                                    review,
                                    selection,
                                    navigation,
                                    viewport,
                                    status: &status,
                                    live: &live.snapshot(),
                                    thread_panel: &thread_panel,
                                })?;
                                status = reload_review(ReloadReviewInput {
                                    terminal,
                                    review,
                                    selection,
                                    navigation,
                                    viewport,
                                    bound,
                                    live: &mut live,
                                    thread_panel: &mut thread_panel,
                                    success_status: "Live updated",
                                })?;
                            }
                            Ok(false) => {}
                            Err(error) => {
                                live.end_refresh_error(error.clone());
                                status = error;
                            }
                        }
                    }
                }
                if let Some(bound) = bound {
                    match apply_pending_navigation_with_thread_panel(
                        &bound.session_dir,
                        &review.records,
                        selection,
                        viewport,
                        &mut thread_panel,
                    ) {
                        Ok(Some(message)) => status = message,
                        Ok(None) => {}
                        Err(error) => status = error,
                    }
                }
                continue;
            };
            match command {
                InteractiveCommand::Exit => break Ok(InteractiveRunOutcome::Completed),
                InteractiveCommand::Next => {
                    if navigation.move_selection(&review.records, selection, 1)? {
                        viewport.reset();
                        status = "next file".to_owned();
                    } else {
                        status = "no matching files".to_owned();
                    }
                }
                InteractiveCommand::Previous => {
                    if navigation.move_selection(&review.records, selection, -1)? {
                        viewport.reset();
                        status = "previous file".to_owned();
                    } else {
                        status = "no matching files".to_owned();
                    }
                }
                InteractiveCommand::ScrollDown
                | InteractiveCommand::ScrollUp
                | InteractiveCommand::PageDown
                | InteractiveCommand::PageUp
                | InteractiveCommand::ScrollTop
                | InteractiveCommand::ScrollBottom => {
                    viewport.apply(
                        command,
                        terminal.content_height(thread_panel.is_open())?,
                        selected_diff_line_count(review, selection)?,
                    );
                    status = format!("scroll {}", viewport.offset());
                }
                InteractiveCommand::Reload => {
                    status = reload_review(ReloadReviewInput {
                        terminal,
                        review,
                        selection,
                        navigation,
                        viewport,
                        bound,
                        live: &mut live,
                        thread_panel: &mut thread_panel,
                        success_status: "reloaded",
                    })?;
                }
                InteractiveCommand::ToggleLive => {
                    if live.snapshot().mode == ReviewLiveMode::On {
                        close_watcher(&mut watcher)?;
                        live.set_enabled(false);
                        status = "Live off".to_owned();
                    } else {
                        live.set_enabled(true);
                        let root = match review.watch_root() {
                            Some(root) => root,
                            None => {
                                let error = "soda: Live is unavailable for captured tdiff input."
                                    .to_owned();
                                live.end_refresh_error(error.clone());
                                status = error;
                                continue;
                            }
                        };
                        match watch_review_path(root) {
                            Ok(handle) => {
                                watcher = Some(handle);
                                status = reload_review(ReloadReviewInput {
                                    terminal,
                                    review,
                                    selection,
                                    navigation,
                                    viewport,
                                    bound,
                                    live: &mut live,
                                    thread_panel: &mut thread_panel,
                                    success_status: "Live on",
                                })?;
                            }
                            Err(error) => {
                                let error = format!("soda: {error}");
                                live.end_refresh_error(error.clone());
                                status = error;
                            }
                        }
                    }
                }
                InteractiveCommand::Source => {
                    let source = terminal.prompt("source id")?;
                    if source.trim().is_empty() {
                        status = "source selection cancelled".to_owned();
                        continue;
                    }
                    match review.select_source(source.trim()) {
                        Ok(()) => {
                            selection.reconcile(&review.records)?;
                            navigation.reconcile_selection(&review.records, selection)?;
                            viewport.reset();
                            status = match refresh_review_session(bound, &review.records) {
                                Ok(()) => format!("source {}", source.trim()),
                                Err(error) => error,
                            };
                        }
                        Err(error) => status = error,
                    }
                }
                InteractiveCommand::SearchFiles => {
                    let query = terminal.prompt("file filter")?;
                    navigation.set_query(&query, &review.records, selection)?;
                    viewport.reset();
                    let projection = navigation.project(
                        &review.records,
                        selection,
                        terminal.content_height(thread_panel.is_open())?,
                    )?;
                    status = if navigation.query().is_empty() {
                        "file filter cleared".to_owned()
                    } else {
                        format!(
                            "filter {} ({}/{})",
                            sanitize_terminal_text(navigation.query()),
                            projection.visible,
                            projection.total
                        )
                    };
                }
                InteractiveCommand::CollapseDirectory => {
                    status = if navigation.collapse_selected(&review.records, selection)? {
                        "directory collapsed".to_owned()
                    } else {
                        "selected hierarchy already collapsed".to_owned()
                    };
                }
                InteractiveCommand::ExpandDirectory => {
                    status = if navigation.expand_selected(&review.records, selection)? {
                        "directory expanded".to_owned()
                    } else {
                        "selected hierarchy already expanded".to_owned()
                    };
                }
                InteractiveCommand::ThreadOverlay
                | InteractiveCommand::ThreadCompose
                | InteractiveCommand::ThreadReply
                | InteractiveCommand::ThreadResolve
                | InteractiveCommand::ThreadAbandon => {
                    if command != InteractiveCommand::ThreadOverlay && bound.is_none() {
                        status = THREAD_SESSION_UNAVAILABLE.to_owned();
                        continue;
                    }
                    if matches!(
                        command,
                        InteractiveCommand::ThreadReply
                            | InteractiveCommand::ThreadResolve
                            | InteractiveCommand::ThreadAbandon
                    ) {
                        if let Err(error) = thread_panel.refresh(bound) {
                            status = error;
                            continue;
                        }
                        if thread_panel.selected_task_id().is_none() {
                            status = "soda: no selected review thread.".to_owned();
                            continue;
                        }
                    }
                    let message = match command {
                        InteractiveCommand::ThreadCompose => Some(terminal.prompt("note")?),
                        InteractiveCommand::ThreadReply => Some(terminal.prompt("reply")?),
                        InteractiveCommand::ThreadResolve => {
                            Some(terminal.prompt("resolve message")?)
                        }
                        InteractiveCommand::ThreadAbandon => {
                            Some(terminal.prompt("abandon message")?)
                        }
                        _ => None,
                    };
                    let selected_file = selection.selected(&review.records)?.map(record_path);
                    status = match apply_thread_command(
                        &mut thread_panel,
                        command,
                        bound,
                        selected_file,
                        message.as_deref(),
                    ) {
                        Ok(message) => message,
                        Err(error) => error,
                    };
                }
                action => {
                    let selected = selection.selected(&review.records)?.cloned();
                    let Some(selected) = selected else {
                        status = "soda: no selected review file.".to_owned();
                        continue;
                    };
                    let input = action_input(action, terminal)?;
                    match build_action(action, &selected, &input) {
                        Ok(payload) => {
                            if action_requires_confirmation(action)
                                && !terminal.confirm(&format!(
                                    "confirm {}",
                                    sanitize_terminal_text(&payload.to_string())
                                ))?
                            {
                                status = format!("{} cancelled", action_label(action));
                                continue;
                            }
                            match review.dispatch(&payload) {
                                Ok(()) => {
                                    selection.reconcile(&review.records)?;
                                    navigation.reconcile_selection(&review.records, selection)?;
                                    viewport.reconcile(
                                        selected_diff_line_count(review, selection)?,
                                        terminal.content_height(thread_panel.is_open())?,
                                    );
                                    status = match refresh_review_session(bound, &review.records) {
                                        Ok(()) => format!("{} complete", action_label(action)),
                                        Err(error) => error,
                                    };
                                }
                                Err(error) => status = error,
                            }
                        }
                        Err(error) => status = error,
                    }
                }
            }
        }
    })();
    let close_result = close_watcher(&mut watcher);
    match (loop_result, close_result) {
        (Ok(outcome), Ok(())) => Ok(outcome),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(close_error)) => Err(format!("{error}; {close_error}")),
    }
}

fn action_input(
    command: InteractiveCommand,
    terminal: &mut CrosstermTerminal,
) -> Result<ActionInput, String> {
    let mut input = ActionInput::default();
    match command {
        InteractiveCommand::Assign => {
            input.changelist = Some(terminal.prompt("target changelist")?);
        }
        InteractiveCommand::Chunk => {
            input.changelist = Some(terminal.prompt("target changelist")?);
            input.line = Some(terminal.prompt("worktree line")?);
        }
        InteractiveCommand::ResolveTakeReference => {
            input.reference = Some(terminal.prompt("reference")?);
        }
        InteractiveCommand::ResolveTakeChunk => {
            input.chunk = Some(terminal.prompt("chunk id")?);
            input.reference = Some(terminal.prompt("reference")?);
        }
        _ => {}
    }
    Ok(input)
}

fn action_label(command: InteractiveCommand) -> &'static str {
    match command {
        InteractiveCommand::Assign => "assign",
        InteractiveCommand::Chunk => "chunk",
        InteractiveCommand::Revert => "revert",
        InteractiveCommand::RevertChangelist => "revert changelist",
        InteractiveCommand::SubmitChangelist => "submit changelist",
        InteractiveCommand::ResolveTakeReference => "resolve reference",
        InteractiveCommand::ResolveTakeChunk => "resolve chunk",
        _ => "command",
    }
}

struct InteractiveReview {
    records: Vec<Value>,
    sources: Vec<VdiffSource>,
    options: Option<ReviewProviderOptions>,
    history_options: Option<ReviewProviderOptions>,
    active_source: ReviewActiveSource,
    selected_history_source: Option<String>,
}

impl InteractiveReview {
    fn load(
        request: &ReviewTdiffRequest,
        working_dir: &Path,
        stdin_text: Option<&str>,
    ) -> Result<Self, String> {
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
            return Ok(Self {
                records: normalize_vdiff_records(&captured.records, None),
                sources: Vec::new(),
                options: None,
                history_options: None,
                active_source: ReviewActiveSource::Captured,
                selected_history_source: None,
            });
        }
        let (options, active_source) = provider_options_for_request(working_dir, request)
            .map_err(|error| error.to_string())?;
        let providers = create_review_providers(options.clone());
        let records = providers
            .get_bundle()
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(Value::Object)
            .collect::<Vec<_>>();
        let sources = providers
            .get_sources()
            .map_err(|error| error.to_string())?
            .unwrap_or_default();
        Ok(Self {
            records: normalize_vdiff_records(&records, None),
            sources,
            history_options: request.history_alias.then(|| options.clone()),
            options: Some(options),
            active_source,
            selected_history_source: None,
        })
    }

    fn reload(&mut self) -> Result<(), String> {
        let Some(options) = self.options.clone() else {
            return Err("soda: captured tdiff input is static and cannot reload.".to_owned());
        };
        if let Some(source) = self.selected_history_source.clone() {
            let base = self
                .history_options
                .as_ref()
                .ok_or_else(|| "soda: review source selection is unavailable.".to_owned())?;
            let providers = create_review_providers(base.clone());
            let records = providers
                .get_source(&source)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "soda: review source selection is unavailable.".to_owned())?;
            self.records = normalize_vdiff_records(
                &records.into_iter().map(Value::Object).collect::<Vec<_>>(),
                None,
            );
            self.sources = providers
                .get_sources()
                .map_err(|error| error.to_string())?
                .unwrap_or_default();
            return Ok(());
        }
        let providers = create_review_providers(options);
        let records = providers
            .get_bundle()
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(Value::Object)
            .collect::<Vec<_>>();
        self.records = normalize_vdiff_records(&records, None);
        if self.history_options.is_some() {
            self.sources = providers
                .get_sources()
                .map_err(|error| error.to_string())?
                .unwrap_or_default();
        }
        Ok(())
    }

    fn select_source(&mut self, source: &str) -> Result<(), String> {
        let base = self
            .history_options
            .as_ref()
            .ok_or_else(|| "soda: review source selection is unavailable.".to_owned())?;
        let providers = create_review_providers(base.clone());
        let records = providers
            .get_source(source)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "soda: review source selection is unavailable.".to_owned())?;
        self.records = normalize_vdiff_records(
            &records.into_iter().map(Value::Object).collect::<Vec<_>>(),
            None,
        );
        let mut selected = base.clone();
        selected.active_diff_options = ReviewDiffOptions {
            c: Some(source.to_owned()),
            stream: None,
        };
        selected.resolved_source = Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Commit,
            id: source.to_owned(),
            stream: None,
            c: Some(source.to_owned()),
            dpk_path: None,
        });
        selected.committed_preview_mode = true;
        self.options = Some(selected);
        self.active_source = ReviewActiveSource::HistoryCommit(source.to_owned());
        self.selected_history_source = Some(source.to_owned());
        Ok(())
    }

    fn dispatch(&mut self, action: &Value) -> Result<(), String> {
        let options = self
            .options
            .clone()
            .ok_or_else(|| "soda: captured input is read-only and cannot mutate.".to_owned())?;
        ReviewApp::new(options, self.active_source.clone()).dispatch(action)?;
        self.reload()
            .map_err(|error| format!("soda: review action applied but reload failed: {error}"))
    }

    fn source_label(&self) -> String {
        match &self.active_source {
            ReviewActiveSource::WorkingTree => "working tree".to_owned(),
            ReviewActiveSource::PendingChangelist(id) => format!("changelist {id}"),
            ReviewActiveSource::Commit(id) | ReviewActiveSource::HistoryCommit(id) => {
                format!("commit {id}")
            }
            ReviewActiveSource::Stream(id) => format!("stream {id}"),
            ReviewActiveSource::Dpk(id) => format!("DPK {id}"),
            ReviewActiveSource::Captured => "captured input".to_owned(),
            ReviewActiveSource::HistoryWorkingSet => "history working set".to_owned(),
        }
    }

    fn watch_root(&self) -> Option<&Path> {
        self.options
            .as_ref()
            .map(|options| options.repo_root.as_path())
    }
}

fn bind_review_session(
    working_dir: &Path,
    review: &InteractiveReview,
) -> Result<Option<BoundReviewSession>, String> {
    let now = review_sessions::current_timestamp().map_err(|error| error.to_string())?;
    let mut runtime = ReviewSessionRuntimeInput::new(
        ReviewRuntimeKind::TdiffProcess,
        std::process::id(),
        &now,
        &now,
    );
    runtime.capabilities.push("navigate".to_owned());
    review_sessions::try_bind_review_session(BindReviewSessionInput {
        session_id: format!("tdiff-{}", std::process::id()),
        surface: ReviewSessionSurface::Tdiff,
        cwd: working_dir.to_path_buf(),
        repo_root_hint: review
            .options
            .as_ref()
            .map(|options| options.repo_root.clone()),
        runtime,
        records: Some(review.records.clone()),
        open_task_count: 0,
        title: Some("sd tdiff".to_owned()),
        now: Some(now),
        generated_at: None,
    })
    .map_err(|error| error.to_string())
}

fn refresh_review_session(
    bound: Option<&BoundReviewSession>,
    records: &[Value],
) -> Result<(), String> {
    let Some(bound) = bound else {
        return Ok(());
    };
    review_sessions::try_refresh_review_session_structure(bound, records, None)
        .map_err(|error| format!("soda: review updated but session refresh failed: {error}"))
}

pub fn apply_pending_navigation(
    session_dir: &Path,
    records: &[Value],
    selection: &mut ReviewSelection,
    viewport: &mut ReviewViewport,
) -> Result<Option<String>, String> {
    apply_pending_navigation_inner(session_dir, records, selection, viewport)
        .map(|result| result.map(|result| result.status))
}

pub fn apply_pending_navigation_with_thread_panel(
    session_dir: &Path,
    records: &[Value],
    selection: &mut ReviewSelection,
    viewport: &mut ReviewViewport,
    thread_panel: &mut ReviewThreadPanel,
) -> Result<Option<String>, String> {
    let result = apply_pending_navigation_inner(session_dir, records, selection, viewport)?;
    if let Some(line) = result.as_ref().and_then(|result| result.selected_line) {
        thread_panel.selected_line = line;
    }
    Ok(result.map(|result| result.status))
}

struct PendingNavigationResult {
    status: String,
    selected_line: Option<u64>,
}

fn apply_pending_navigation_inner(
    session_dir: &Path,
    records: &[Value],
    selection: &mut ReviewSelection,
    viewport: &mut ReviewViewport,
) -> Result<Option<PendingNavigationResult>, String> {
    let Some(pending) = read_pending_navigation(session_dir)? else {
        return Ok(None);
    };
    let (command_id, target) = match pending {
        PendingNavigation::Valid { command_id, target } => (command_id, target),
        PendingNavigation::InvalidTarget { command_id, error } => {
            acknowledge_invalid_navigation(session_dir, &command_id, &error)?;
            return Ok(Some(PendingNavigationResult {
                status: "navigate failed".to_owned(),
                selected_line: None,
            }));
        }
    };
    let index = review_file_index(records)?;
    let target_index = index
        .files
        .iter()
        .position(|entry| entry.path == target.file);
    let target_offset = target_index.and_then(|position| {
        let record = review_record_by_id(records, &index.files[position].id)?;
        target.line.map(|line| {
            record
                .get("diff")
                .and_then(Value::as_str)
                .and_then(|diff| diff_offset_for_line(diff, line))
        })
    });
    let error = if target.file.is_empty() {
        Some("navigation target file is required".to_owned())
    } else if target_index.is_none() {
        Some(format!("file not in review: {}", target.file))
    } else if let Some(hunk_id) = target.hunk_id.as_deref() {
        Some(format!(
            "hunk navigation is unavailable in terminal review: {hunk_id}"
        ))
    } else if let Some(line) = target.line {
        target_offset
            .flatten()
            .is_none()
            .then(|| format!("line not in review diff: {}:{line}", target.file))
    } else {
        None
    };
    let timestamp = review_sessions::current_timestamp().map_err(|error| error.to_string())?;
    if let Some(error) = error {
        acknowledge_review_navigation(
            session_dir,
            &command_id,
            ReviewNavigationAckStatus::Failed,
            timestamp,
            Some(error),
        )
        .map_err(|error| format!("soda: could not acknowledge terminal navigation: {error}"))?;
        return Ok(Some(PendingNavigationResult {
            status: format!("navigate failed {}", target.file),
            selected_line: None,
        }));
    }

    let position =
        target_index.ok_or_else(|| "validated navigation target has no file index".to_owned())?;
    selection.select_id(&index, &index.files[position].id);
    viewport.offset = target_offset.flatten().unwrap_or(0);
    acknowledge_review_navigation(
        session_dir,
        &command_id,
        ReviewNavigationAckStatus::Applied,
        timestamp,
        None,
    )
    .map_err(|error| format!("soda: could not acknowledge terminal navigation: {error}"))?;
    Ok(Some(PendingNavigationResult {
        status: format!("navigate {}", target.file),
        selected_line: target.line,
    }))
}

enum PendingNavigation {
    Valid {
        command_id: String,
        target: ReviewNavigationTarget,
    },
    InvalidTarget {
        command_id: String,
        error: String,
    },
}

#[derive(Deserialize)]
struct PendingNavigationCommand {
    status: Option<Value>,
    #[serde(rename = "schemaVersion")]
    schema_version: Option<Value>,
    #[serde(rename = "type")]
    command_type: Option<Value>,
    id: Option<Value>,
    #[serde(default, deserialize_with = "deserialize_pending_target")]
    target: PendingNavigationTarget,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PendingNavigationDocument {
    Object(PendingNavigationCommand),
    Other(serde::de::IgnoredAny),
}

#[derive(Default)]
enum PendingNavigationTarget {
    #[default]
    Missing,
    Present(Value),
}

fn deserialize_pending_target<'de, D>(deserializer: D) -> Result<PendingNavigationTarget, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(deserializer).map(PendingNavigationTarget::Present)
}

fn read_pending_navigation(session_dir: &Path) -> Result<Option<PendingNavigation>, String> {
    let path = session_dir.join("runtime").join("command.json");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "soda: cannot read terminal navigation at {}: {error}",
                path.display()
            ))
        }
    };
    let command = serde_json::from_str::<PendingNavigationDocument>(&text).map_err(|error| {
        format!(
            "soda: invalid terminal navigation at {}: {error}",
            path.display()
        )
    })?;
    let PendingNavigationDocument::Object(command) = command else {
        return Ok(None);
    };
    if !matches!(
        command.status.as_ref().and_then(Value::as_str),
        Some("pending" | "accepted")
    ) {
        return Ok(None);
    }
    if command.schema_version.as_ref().and_then(Value::as_u64) != Some(1)
        || command.command_type.as_ref().and_then(Value::as_str) != Some("navigate")
    {
        return Err(format!(
            "soda: invalid pending terminal navigation at {}",
            path.display()
        ));
    }
    let command_id = command
        .id
        .as_ref()
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            format!(
                "soda: pending terminal navigation has no command id at {}",
                path.display()
            )
        })?
        .to_owned();
    let PendingNavigationTarget::Present(target_value) = command.target else {
        return Ok(Some(PendingNavigation::InvalidTarget {
            command_id,
            error: "navigation command target is required".to_owned(),
        }));
    };
    match serde_json::from_value::<ReviewNavigationTarget>(target_value) {
        Ok(target) => Ok(Some(PendingNavigation::Valid { command_id, target })),
        Err(error) => Ok(Some(PendingNavigation::InvalidTarget {
            command_id,
            error: format!("invalid navigation command target: {error}"),
        })),
    }
}

fn acknowledge_invalid_navigation(
    session_dir: &Path,
    command_id: &str,
    error: &str,
) -> Result<(), String> {
    let session_id = session_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            format!(
                "soda: invalid terminal navigation session directory at {}",
                session_dir.display()
            )
        })?;
    let _writer = acquire_review_writer_guard(session_dir, session_id)
        .map_err(|source| source.to_string())?;
    let command_path = session_dir.join("runtime").join("command.json");
    let mut command: Value =
        serde_json::from_str(&fs::read_to_string(&command_path).map_err(|source| {
            format!(
                "soda: could not read terminal navigation command at {}: {source}",
                command_path.display()
            )
        })?)
        .map_err(|source| {
            format!(
                "soda: invalid terminal navigation command at {}: {source}",
                command_path.display()
            )
        })?;
    let command_object = command.as_object_mut().ok_or_else(|| {
        format!(
            "soda: invalid terminal navigation command at {}",
            command_path.display()
        )
    })?;
    if command_object.get("id").and_then(Value::as_str) != Some(command_id) {
        return Ok(());
    }
    match command_object.get("status").and_then(Value::as_str) {
        Some("applied") | Some("failed") => return Ok(()),
        _ => {}
    }
    let invalid_target = command_object.remove("target").unwrap_or(Value::Null);
    command_object.insert("invalidTarget".to_owned(), invalid_target);
    command_object.insert("target".to_owned(), json!({"file": ""}));
    write_json_atomic(&command_path, &command).map_err(|source| {
        format!(
            "soda: could not preserve invalid terminal navigation at {}: {source}",
            command_path.display()
        )
    })?;

    let timestamp = review_sessions::current_timestamp().map_err(|error| error.to_string())?;
    acknowledge_review_navigation_locked(
        session_dir,
        command_id,
        ReviewNavigationAckStatus::Failed,
        timestamp,
        Some(error.to_owned()),
    )
    .map_err(|source| format!("soda: could not acknowledge invalid terminal navigation: {source}"))?
    .ok_or_else(|| {
        format!("soda: terminal navigation command {command_id} changed before acknowledgement")
    })?;
    Ok(())
}

fn diff_offset_for_line(diff: &str, target_line: u64) -> Option<usize> {
    let mut next_line = None;
    for (offset, line) in diff.lines().enumerate() {
        if let Some(header) = line.strip_prefix("@@ ") {
            next_line = header
                .split_whitespace()
                .find(|part| part.starts_with('+'))
                .and_then(|part| parse_positive_line(part).ok());
            continue;
        }
        let Some(line_number) = next_line else {
            continue;
        };
        if line.starts_with('-') && !line.starts_with("---") {
            continue;
        }
        if line.starts_with('\\') {
            continue;
        }
        if line_number == target_line {
            return Some(offset);
        }
        next_line = line_number.checked_add(1);
    }
    None
}

fn review_file_navigation_error(
    error: crate::review_file_navigation::ReviewFileNavigationError,
) -> String {
    format!("soda: could not build review file navigation: {error}")
}

fn review_file_index(records: &[Value]) -> Result<ReviewFileIndex, String> {
    build_review_file_index(records).map_err(review_file_navigation_error)
}

fn review_record_by_id<'a>(records: &'a [Value], id: &str) -> Option<&'a Value> {
    records.iter().find(|record| {
        record.get("kind").and_then(Value::as_str) == Some("file")
            && create_review_file_identifier(record) == id
    })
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

fn selected_index_entry(
    records: &[Value],
    selection: &ReviewSelection,
) -> Result<Option<ReviewFileIndexEntry>, String> {
    let index = review_file_index(records)?;
    Ok(selected_index_entry_from_index(&index, selection).cloned())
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

fn record_path(record: &Value) -> &str {
    record.get("path").and_then(Value::as_str).unwrap_or("")
}

fn record_changelist(record: &Value) -> &str {
    record
        .get("cl")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("default")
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

fn selected_diff_line_count(
    review: &InteractiveReview,
    selection: &ReviewSelection,
) -> Result<usize, String> {
    Ok(selection
        .selected(&review.records)?
        .and_then(|record| record.get("diff"))
        .and_then(Value::as_str)
        .map(str::lines)
        .map(Iterator::count)
        .unwrap_or(0))
}

struct ReloadReviewInput<'a> {
    terminal: &'a mut CrosstermTerminal,
    review: &'a mut InteractiveReview,
    selection: &'a mut ReviewSelection,
    navigation: &'a ReviewFileNavigation,
    viewport: &'a mut ReviewViewport,
    bound: Option<&'a BoundReviewSession>,
    live: &'a mut ReviewLiveSession,
    thread_panel: &'a mut ReviewThreadPanel,
    success_status: &'a str,
}

fn reload_review(input: ReloadReviewInput<'_>) -> Result<String, String> {
    let ReloadReviewInput {
        terminal,
        review,
        selection,
        navigation,
        viewport,
        bound,
        live,
        thread_panel,
        success_status,
    } = input;
    live.begin_refresh();
    terminal.draw(ReviewDrawInput {
        review,
        selection,
        navigation,
        viewport,
        status: "refreshing",
        live: &live.snapshot(),
        thread_panel,
    })?;
    let result = review.reload().and_then(|()| {
        selection.reconcile(&review.records)?;
        navigation.reconcile_selection(&review.records, selection)?;
        viewport.reconcile(
            selected_diff_line_count(review, selection)?,
            terminal.content_height(thread_panel.is_open())?,
        );
        refresh_review_session(bound, &review.records)?;
        thread_panel.refresh(bound)
    });
    match result {
        Ok(()) => {
            let at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|error| format!("soda: cannot read Live refresh time: {error}"))?
                .as_millis();
            let at = u64::try_from(at)
                .map_err(|_| "soda: Live refresh time exceeds the supported range.".to_owned())?;
            live.end_refresh_ok(at);
            Ok(success_status.to_owned())
        }
        Err(error) => {
            live.end_refresh_error(error.clone());
            Ok(error)
        }
    }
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

fn close_watcher(watcher: &mut Option<ReviewWatchHandle>) -> Result<(), String> {
    let Some(mut watcher) = watcher.take() else {
        return Ok(());
    };
    watcher
        .close()
        .map_err(|error| format!("soda: could not close Live review watch: {error}"))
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

struct CrosstermTerminal {
    stdout: Stdout,
    session: TerminalSessionState,
}

struct ReviewDrawInput<'a> {
    review: &'a InteractiveReview,
    selection: &'a ReviewSelection,
    navigation: &'a ReviewFileNavigation,
    viewport: &'a mut ReviewViewport,
    status: &'a str,
    live: &'a ReviewLiveSnapshot,
    thread_panel: &'a ReviewThreadPanel,
}

impl CrosstermTerminal {
    fn new() -> Self {
        Self {
            stdout: io::stdout(),
            session: TerminalSessionState::default(),
        }
    }

    fn draw(&mut self, input: ReviewDrawInput<'_>) -> Result<(), String> {
        let ReviewDrawInput {
            review,
            selection,
            navigation,
            viewport,
            status,
            live,
            thread_panel,
        } = input;
        let (width, height) = terminal::size()
            .map_err(|error| format!("soda: cannot read terminal size: {error}"))?;
        queue!(self.stdout, MoveTo(0, 0), Clear(ClearType::All))
            .map_err(|error| format!("soda: cannot clear terminal: {error}"))?;
        if width == 0 || height == 0 {
            return Ok(());
        }
        let layout = review_terminal_layout(width, height, thread_panel.is_open());
        let projection =
            navigation.project(&review.records, selection, usize::from(layout.body_height))?;
        let selected = selection.selected(&review.records)?;
        let filter_status = if navigation.query().trim().is_empty() {
            String::new()
        } else {
            format!(" | {}/{} visible", projection.visible, projection.total)
        };
        let header = format!(
            "sd tdiff | {} | {}{}",
            review.source_label(),
            projection.completeness,
            filter_status
        );
        self.write_row(0, &header, width, Some(Color::Cyan), true)?;
        if height > 1 {
            self.write_row(
                1,
                "j/k files  [/] collapse/expand  / filter  arrows/Page/Home/End scroll  L Live  u reload  h source  a/c/r/R/s/o/x actions  t/n/m/y/d threads  q/Esc exit",
                width,
                Some(Color::DarkGrey),
                false,
            )?;
        }
        if height > 2 {
            let selected_label = selected
                .map(|record| {
                    format!(
                        "{} [{}]",
                        sanitize_terminal_text(record_path(record)),
                        sanitize_terminal_text(record_changelist(record))
                    )
                })
                .unwrap_or_else(|| "no review files".to_owned());
            self.write_row(2, &selected_label, width, Some(Color::White), true)?;
        }
        let overlay_rows = thread_overlay_rows(thread_panel, selected.map(record_path), width);
        let overlay_height = u16::try_from(overlay_rows.len())
            .unwrap_or(u16::MAX)
            .min(layout.chrome_height.saturating_sub(4));
        let diff = selected
            .and_then(|record| record.get("diff"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let lines = diff.lines().collect::<Vec<_>>();
        viewport.reconcile(lines.len(), usize::from(layout.body_height));
        let selected_id = selection.key();
        for body_row in 0..layout.body_height {
            let navigation_index = projection.scroll_offset + usize::from(body_row);
            let navigation_row = projection.rows.get(navigation_index);
            let navigation_selected = projection.selected_row == Some(navigation_index);
            let diff_line = lines
                .get(viewport.offset() + usize::from(body_row))
                .copied()
                .unwrap_or("");
            self.write_body_row(
                3 + body_row,
                layout,
                navigation_row,
                navigation_selected,
                selected_id,
                diff_line,
            )?;
        }
        let overlay_start = 3 + layout.body_height;
        for (index, row) in overlay_rows
            .iter()
            .take(usize::from(overlay_height))
            .enumerate()
        {
            let (color, bold) = match index {
                0 | 4 => (Some(Color::DarkGrey), false),
                1 => (Some(Color::Cyan), true),
                2 => (Some(Color::White), true),
                3 => (Some(Color::Yellow), false),
                _ => (None, false),
            };
            self.write_row(
                overlay_start + u16::try_from(index).unwrap_or(u16::MAX),
                row,
                width,
                color,
                bold,
            )?;
        }
        let status = format!("{status} | {}", format_live_status(live));
        self.write_row(
            height - 1,
            &status,
            width,
            Some(if status.starts_with("soda:") {
                Color::Red
            } else {
                Color::Yellow
            }),
            false,
        )?;
        self.stdout
            .flush()
            .map_err(|error| format!("soda: cannot draw terminal review: {error}"))
    }

    fn write_body_row(
        &mut self,
        row: u16,
        layout: ReviewTerminalLayout,
        navigation_row: Option<&ReviewPathTreeFlatRow>,
        navigation_selected: bool,
        selected_id: Option<&str>,
        diff_line: &str,
    ) -> Result<(), String> {
        queue!(self.stdout, MoveTo(0, row), Clear(ClearType::CurrentLine))
            .map_err(|error| format!("soda: cannot draw terminal row: {error}"))?;
        if layout.navigation_width > 0 {
            let navigation_text = navigation_row
                .map(|row| navigation_row_text(row, selected_id))
                .unwrap_or_default();
            let navigation_text = fit_to_width(&navigation_text, layout.navigation_width);
            queue!(
                self.stdout,
                SetForegroundColor(if navigation_selected {
                    Color::White
                } else {
                    Color::DarkGrey
                }),
                SetAttribute(if navigation_selected {
                    Attribute::Bold
                } else {
                    Attribute::Reset
                }),
                Print(navigation_text),
                SetAttribute(Attribute::Reset),
                ResetColor
            )
            .map_err(|error| format!("soda: cannot draw file hierarchy: {error}"))?;
        }
        if layout.separator_width > 0 {
            queue!(
                self.stdout,
                SetForegroundColor(Color::DarkGrey),
                Print("|"),
                ResetColor
            )
            .map_err(|error| format!("soda: cannot draw terminal separator: {error}"))?;
        }
        let diff_color = if diff_line.starts_with('+') && !diff_line.starts_with("+++") {
            Some(Color::Green)
        } else if diff_line.starts_with('-') && !diff_line.starts_with("---") {
            Some(Color::Red)
        } else if diff_line.starts_with("@@") {
            Some(Color::Cyan)
        } else {
            None
        };
        if let Some(color) = diff_color {
            queue!(self.stdout, SetForegroundColor(color))
                .map_err(|error| format!("soda: cannot set terminal color: {error}"))?;
        }
        queue!(
            self.stdout,
            Print(truncate_to_width(
                &sanitize_terminal_text(diff_line),
                layout.diff_width
            )),
            ResetColor
        )
        .map_err(|error| format!("soda: cannot draw terminal diff: {error}"))
    }

    fn write_row(
        &mut self,
        row: u16,
        text: &str,
        width: u16,
        color: Option<Color>,
        bold: bool,
    ) -> Result<(), String> {
        let text = truncate_to_width(&sanitize_terminal_text(text), width);
        queue!(self.stdout, MoveTo(0, row), Clear(ClearType::CurrentLine))
            .map_err(|error| format!("soda: cannot draw terminal row: {error}"))?;
        if let Some(color) = color {
            queue!(self.stdout, SetForegroundColor(color))
                .map_err(|error| format!("soda: cannot set terminal color: {error}"))?;
        }
        if bold {
            queue!(self.stdout, SetAttribute(Attribute::Bold))
                .map_err(|error| format!("soda: cannot set terminal style: {error}"))?;
        }
        queue!(
            self.stdout,
            Print(text),
            SetAttribute(Attribute::Reset),
            ResetColor
        )
        .map_err(|error| format!("soda: cannot draw terminal text: {error}"))
    }

    fn content_height(&self, thread_panel_open: bool) -> Result<usize, String> {
        let (width, height) = terminal::size()
            .map_err(|error| format!("soda: cannot read terminal size: {error}"))?;
        Ok(usize::from(
            review_terminal_layout(width, height, thread_panel_open).body_height,
        ))
    }

    fn next_command(&mut self, timeout: Duration) -> Result<Option<InteractiveCommand>, String> {
        loop {
            if !event::poll(timeout)
                .map_err(|error| format!("soda: cannot poll terminal input: {error}"))?
            {
                return Ok(None);
            }
            let event = event::read()
                .map_err(|error| format!("soda: cannot read terminal input: {error}"))?;
            if let Event::Key(key) = event {
                if let Some(command) = command_for_key(key) {
                    return Ok(Some(command));
                }
            }
        }
    }

    fn prompt(&mut self, label: &str) -> Result<String, String> {
        terminal::disable_raw_mode()
            .map_err(|error| format!("soda: cannot pause terminal input: {error}"))?;
        let prompt_result = (|| -> Result<String, String> {
            let (_, height) = terminal::size()
                .map_err(|error| format!("soda: cannot read terminal size: {error}"))?;
            queue!(
                self.stdout,
                Show,
                MoveTo(0, height.saturating_sub(1)),
                Clear(ClearType::CurrentLine),
                Print(format!("{}: ", sanitize_terminal_text(label)))
            )
            .map_err(|error| format!("soda: cannot draw terminal prompt: {error}"))?;
            self.stdout
                .flush()
                .map_err(|error| format!("soda: cannot flush terminal prompt: {error}"))?;
            let mut value = String::new();
            io::stdin()
                .read_line(&mut value)
                .map_err(|error| format!("soda: cannot read terminal prompt: {error}"))?;
            Ok(value.trim().to_owned())
        })();
        let raw_result = terminal::enable_raw_mode()
            .map_err(|error| format!("soda: cannot resume terminal input: {error}"));
        let hide_result = execute!(self.stdout, Hide)
            .map_err(|error| format!("soda: cannot hide terminal cursor: {error}"));
        match (prompt_result, raw_result, hide_result) {
            (Ok(value), Ok(()), Ok(())) => Ok(value),
            (Err(error), _, _) => Err(error),
            (Ok(_), Err(error), _) => Err(error),
            (Ok(_), Ok(()), Err(error)) => Err(error),
        }
    }

    fn confirm(&mut self, label: &str) -> Result<bool, String> {
        let (_, height) = terminal::size()
            .map_err(|error| format!("soda: cannot read terminal size: {error}"))?;
        queue!(
            self.stdout,
            MoveTo(0, height.saturating_sub(1)),
            Clear(ClearType::CurrentLine),
            Print(format!("{} [y/N] ", sanitize_terminal_text(label)))
        )
        .map_err(|error| format!("soda: cannot draw terminal confirmation: {error}"))?;
        self.stdout
            .flush()
            .map_err(|error| format!("soda: cannot flush terminal confirmation: {error}"))?;
        loop {
            let event = event::read()
                .map_err(|error| format!("soda: cannot read confirmation: {error}"))?;
            if let Event::Key(key) = event {
                if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                    continue;
                }
                match key.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') => return Ok(true),
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Enter | KeyCode::Esc => {
                        return Ok(false)
                    }
                    _ => {}
                }
            }
        }
    }
}

struct CrosstermControl<'a> {
    stdout: &'a mut Stdout,
}

impl TerminalControl for CrosstermControl<'_> {
    fn enable_raw_mode(&mut self) -> Result<(), String> {
        terminal::enable_raw_mode()
            .map_err(|error| format!("soda: cannot enable terminal raw mode: {error}"))
    }

    fn disable_raw_mode(&mut self) -> Result<(), String> {
        terminal::disable_raw_mode()
            .map_err(|error| format!("soda: cannot disable terminal raw mode: {error}"))
    }

    fn enter_alternate_screen(&mut self) -> Result<(), String> {
        execute!(self.stdout, EnterAlternateScreen)
            .map_err(|error| format!("soda: cannot enter alternate screen: {error}"))
    }

    fn leave_alternate_screen(&mut self) -> Result<(), String> {
        execute!(self.stdout, LeaveAlternateScreen)
            .map_err(|error| format!("soda: cannot leave alternate screen: {error}"))
    }

    fn hide_cursor(&mut self) -> Result<(), String> {
        execute!(self.stdout, Hide)
            .map_err(|error| format!("soda: cannot hide terminal cursor: {error}"))
    }

    fn show_cursor(&mut self) -> Result<(), String> {
        execute!(
            self.stdout,
            ResetColor,
            SetAttribute(Attribute::Reset),
            Show
        )
        .map_err(|error| format!("soda: cannot restore terminal cursor: {error}"))
    }

    fn clear_screen(&mut self) -> Result<(), String> {
        execute!(self.stdout, Clear(ClearType::All))
            .map_err(|error| format!("soda: cannot clear terminal screen: {error}"))
    }
}

impl TerminalLifecycle for CrosstermTerminal {
    fn enter(&mut self) -> Result<(), String> {
        let mut control = CrosstermControl {
            stdout: &mut self.stdout,
        };
        self.session.enter(&mut control)
    }

    fn exit(&mut self) -> Result<(), String> {
        let mut control = CrosstermControl {
            stdout: &mut self.stdout,
        };
        self.session.exit(&mut control)
    }
}

impl Drop for CrosstermTerminal {
    fn drop(&mut self) {
        let _ = self.exit();
    }
}

fn navigation_row_text(row: &ReviewPathTreeFlatRow, selected_id: Option<&str>) -> String {
    match row {
        ReviewPathTreeFlatRow::Dir {
            depth,
            name,
            expanded,
            additions,
            deletions,
            file_count,
            ..
        } => format!(
            "{}{} {}/ ({}){}",
            "  ".repeat(*depth),
            if *expanded { "-" } else { "+" },
            name,
            file_count,
            format_navigation_stats(*additions, *deletions)
        ),
        ReviewPathTreeFlatRow::File {
            depth,
            name,
            entry,
            additions,
            deletions,
            ..
        } => {
            let selected = selected_id == Some(entry.id.as_str());
            let changelist = if entry.cl == "default" {
                String::new()
            } else {
                format!(" [{}]", entry.cl)
            };
            format!(
                "{} {}[{}] {}{}{}",
                if selected { ">" } else { " " },
                "  ".repeat(*depth),
                review_action_badge(&entry.action),
                name,
                changelist,
                format_navigation_stats(*additions, *deletions)
            )
        }
    }
}

fn review_action_badge(action: &str) -> &'static str {
    match action.to_ascii_lowercase().as_str() {
        "add" => "A",
        "delete" => "D",
        "rename" => "R",
        _ => "M",
    }
}

fn format_navigation_stats(additions: f64, deletions: f64) -> String {
    if additions == 0.0 && deletions == 0.0 {
        String::new()
    } else {
        format!(
            " +{}/-{}",
            format_navigation_count(additions),
            format_navigation_count(deletions)
        )
    }
}

fn format_navigation_count(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

fn fit_to_width(value: &str, width: u16) -> String {
    let mut value = truncate_to_width(&sanitize_terminal_text(value), width);
    let remaining = usize::from(width).saturating_sub(value.chars().count());
    value.extend(std::iter::repeat_n(' ', remaining));
    value
}

fn truncate_to_width(value: &str, width: u16) -> String {
    value.chars().take(usize::from(width)).collect()
}
