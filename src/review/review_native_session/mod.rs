use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use soda_ui_contract::{
    NativeActionContext, NativeActionResult, NativeFileAction, NativeMergeChunk, NativeMergeSide,
};

use crate::review_export::{OfflineCommentStore, ReviewAnchor, ReviewTask, ReviewTaskStatus};
use crate::review_live_watch::{ReviewLiveSession, ReviewLiveSnapshot};
use crate::review_providers::{
    create_vdiff_providers, ReviewProviderOptions, ReviewProviders, VdiffSource,
};
use crate::review_records::VdiffRecord;
use crate::review_source::ReviewActiveSource;
use crate::review_tdiff::{self, ReviewTdiffError};

#[derive(Debug)]
pub struct NativeReviewSessionError {
    message: String,
    mutation_applied: bool,
}

impl NativeReviewSessionError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            mutation_applied: false,
        }
    }

    pub fn mutation_applied(&self) -> bool {
        self.mutation_applied
    }
}

impl fmt::Display for NativeReviewSessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for NativeReviewSessionError {}

impl From<ReviewTdiffError> for NativeReviewSessionError {
    fn from(error: ReviewTdiffError) -> Self {
        Self::new(
            error
                .to_string()
                .replace("soda: tdiff", "soda: vdiff")
                .replace("`sd tdiff", "`sd vdiff"),
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeReviewInventoryFile {
    pub path: String,
    pub cl: String,
    pub action: String,
    pub hydrated: bool,
}

pub use soda_ui_contract::ContractSourceIdentity as SourceIdentity;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceSelectionOutcome {
    Applied,
    Superseded,
}

#[derive(Clone, Debug)]
pub struct NativeReviewSnapshot {
    pub generation: u64,
    pub binding_revision: u64,
    pub inventory_revision: u64,
    pub live: ReviewLiveSnapshot,
    pub session_id: Option<String>,
    pub capabilities: Vec<String>,
    pub files: Vec<NativeReviewInventoryFile>,
    pub sources: Vec<VdiffSource>,
    pub selected: Option<(String, String)>,
    pub loading: bool,
    pub error: Option<String>,
    pub bound_history_oid: Option<String>,
    pub source_identity: SourceIdentity,
    pub pending_history_oid: Option<String>,
    pub history_selector: bool,
}

pub struct NativeReviewSession {
    live: ReviewLiveSession,
    generation: u64,
    files: Vec<NativeReviewInventoryFile>,
    sources: Vec<VdiffSource>,
    selected: Option<(String, String)>,
    binding_revision: u64,
    inventory_revision: u64,
    source_request_revision: u64,
    source_identity: SourceIdentity,
    loading: bool,
    error: Option<String>,
    comments: OfflineCommentStore,
    providers: Option<ReviewProviders>,
    action_options: Option<ReviewProviderOptions>,
    action_source: ReviewActiveSource,
    records: Vec<VdiffRecord>,
    bound_history_oid: Option<String>,
    pending_history_oid: Option<String>,
    prepared_history: Option<PreparedHistory>,
    prepared_restore: Option<PreparedWorkingSet>,
    prepared_refresh: Option<PreparedRefresh>,
    accepted_selected_body: Option<(String, String, VdiffRecord)>,
    history_selector: bool,
}

struct PreparedHistory {
    oid: String,
    records: Vec<VdiffRecord>,
    selected_path: String,
    selected_body: VdiffRecord,
    binding_revision: u64,
    inventory_revision: u64,
}

struct PreparedWorkingSet {
    records: Vec<VdiffRecord>,
    selected_body: Option<(String, String, VdiffRecord)>,
    binding_revision: u64,
    inventory_revision: u64,
}

struct PreparedRefresh {
    history_oid: Option<String>,
    records: Vec<VdiffRecord>,
    sources: Vec<VdiffSource>,
    selected_body: Option<(String, String, VdiffRecord)>,
    binding_revision: u64,
    inventory_revision: u64,
}

fn typed_selected_body(
    selected_body: Option<(String, String, VdiffRecord)>,
) -> Option<(String, String, VdiffRecord)> {
    selected_body
}

impl NativeReviewSession {
    pub fn captured(records: Vec<VdiffRecord>) -> Self {
        let files = inventory_files(&records);
        let selected = files
            .first()
            .map(|file| (file.path.clone(), file.cl.clone()));
        Self {
            live: ReviewLiveSession::new(),
            generation: 0,
            files,
            sources: Vec::new(),
            selected,
            binding_revision: 0,
            inventory_revision: 0,
            source_request_revision: 0,
            source_identity: SourceIdentity::Unspecified,
            loading: false,
            error: None,
            comments: OfflineCommentStore::new(),
            providers: None,
            action_options: None,
            action_source: ReviewActiveSource::Captured,
            records,
            bound_history_oid: None,
            pending_history_oid: None,
            prepared_history: None,
            prepared_restore: None,
            prepared_refresh: None,
            accepted_selected_body: None,
            history_selector: false,
        }
    }

    pub fn open_live(
        working_dir: &Path,
        args: &[String],
    ) -> Result<Self, NativeReviewSessionError> {
        let request = review_tdiff::parse_request(args)?;
        let (mut options, active, repository) =
            review_tdiff::provider_options_for_request_with_repository(working_dir, &request)?;
        let sidequest = match &active {
            ReviewActiveSource::Sidequest(name) => Some(name.clone()),
            _ => None,
        };
        let history_selector = request.history_alias
            || sidequest.is_some()
            || matches!(&active, ReviewActiveSource::WorkingTree);
        if history_selector {
            options.ellipsis_alias = true;
        }
        let providers = create_vdiff_providers(options.clone());
        let records = match sidequest.as_deref() {
            Some(name) => providers.sidequest_records(name),
            None => providers.get_manifest_with_repository(&repository),
        }
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let sources = if request.history_alias || sidequest.is_some() {
            providers
                .get_sources_with_repository(&repository)
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let files = inventory_files(&records);
        let selected = files
            .first()
            .map(|file| (file.path.clone(), file.cl.clone()));
        let mut live = ReviewLiveSession::new();
        live.set_enabled(true);
        live.begin_refresh();
        live.end_refresh_ok(unix_millis()?);
        Ok(Self {
            live,
            generation: 1,
            files,
            sources,
            selected,
            binding_revision: 1,
            inventory_revision: 1,
            source_request_revision: 0,
            source_identity: sidequest.map_or(SourceIdentity::WorkingSet, |name| {
                SourceIdentity::Sidequest { name }
            }),
            loading: false,
            error: None,
            comments: OfflineCommentStore::new(),
            providers: Some(providers),
            action_options: Some(options),
            action_source: if history_selector {
                ReviewActiveSource::HistoryWorkingSet
            } else {
                active
            },
            records,
            bound_history_oid: None,
            pending_history_oid: None,
            prepared_history: None,
            prepared_restore: None,
            prepared_refresh: None,
            accepted_selected_body: None,
            history_selector,
        })
    }

    pub fn prepare_initial_presentation(&mut self) -> Result<(), NativeReviewSessionError> {
        if self.accepted_selected_body.is_none()
            && self.source_identity == SourceIdentity::WorkingSet
        {
            let providers = self.providers.as_ref().ok_or_else(|| {
                NativeReviewSessionError::new("initial live presentation requires its provider")
            })?;
            let body = prepare_working_set_selected_body(
                providers,
                &self.records,
                self.selected
                    .as_ref()
                    .map(|(path, cl)| (path.as_str(), cl.as_str())),
            )?;
            self.install_selected_body(typed_selected_body(body));
        }
        Ok(())
    }

    pub fn review_context(
        &mut self,
        old_content: &str,
        new_content: &str,
        action: soda_ui_contract::NativeContextAction,
    ) -> Result<soda_ui_contract::NativeContextView, NativeReviewSessionError> {
        use soda_ui_contract::{NativeContextAction, NativeContextView, NativeNoteSide};
        if self.loading || self.pending_history_oid.is_some() || self.error.is_some() {
            return Err(NativeReviewSessionError::new(
                "soda: review context requires a fully loaded current source.",
            ));
        }
        let (file, cl) = self.selected.clone().ok_or_else(|| {
            NativeReviewSessionError::new("soda: no selected review context file.")
        })?;
        let record = self.hydrate_selected(self.generation)?.ok_or_else(|| {
            NativeReviewSessionError::new("soda: review context source body is unavailable.")
        })?;
        let shown = crate::review_display::project_text_file(&record)
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        if shown.old.text() != old_content || shown.new.text() != new_content {
            return Err(NativeReviewSessionError::new(
                "soda: review context body changed. Refresh and confirm the current file.",
            ));
        }
        if let NativeContextAction::Blame { old } = action {
            if matches!(self.source_identity, SourceIdentity::Sidequest { .. }) {
                return Err(NativeReviewSessionError::new(
                    "sidequest payload has no working-set attribution",
                ));
            }
            let content = if old { old_content } else { new_content };
            let providers = self.providers.as_ref().ok_or_else(|| {
                NativeReviewSessionError::new(
                    "soda: captured source has no repository attribution.",
                )
            })?;
            let entries = providers
                .native_blame(&file, &cl, self.bound_history_oid.as_deref(), old, content)
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
            let side = if old { "old" } else { "new" };
            let mut text = format!("Blame {side} — {file} [{cl}]\r\n");
            for (source, entry) in content.lines().zip(&entries) {
                text.push_str(&format!("{}: {source}\r\n", entry.line));
                if entry.sha.chars().all(|character| character == '0') {
                    text.push_str("Uncommitted in this source\r\n");
                } else {
                    text.push_str(&format!(
                        "{} {} <{}> {} {}\r\n",
                        entry.sha, entry.author, entry.email, entry.date, entry.summary
                    ));
                }
            }
            if content.lines().count() != entries.len() {
                return Err(NativeReviewSessionError::new(
                    "soda: blame did not cover the exact displayed source.",
                ));
            }
            if content.is_empty() {
                text.push_str("This source side is empty.");
            }
            return Ok(NativeContextView {
                text,
                threads: Vec::new(),
                clipboard_text: None,
                inline_threads: Vec::new(),
                open_note_count: 0,
                file_open_counts: Vec::new(),
            });
        }
        if matches!(action, NativeContextAction::CopyAllNotes) {
            let export = self.format_unresolved_notes_export(self.comments.tasks());
            let mut choices = Vec::new();
            for task in self.comments.tasks().iter().filter(|task| {
                task.anchor
                    .as_ref()
                    .and_then(|anchor| anchor["file"].as_str())
                    == Some(file.as_str())
            }) {
                let label = format!("{} {:?}", task.task_id, task.status);
                choices.push((task.task_id.clone(), label));
            }
            let (inline_threads, open_note_count, file_open_counts) =
                project_inline_thread_summary(&file, self.comments.tasks());
            let summary = if export.exported_count == 0 {
                format!(
                    "Copied empty review export (0 unresolved, {} closed omitted).",
                    export.omitted_resolved_count
                )
            } else {
                format!(
                    "Copied {} unresolved review note(s) to clipboard ({} closed omitted).",
                    export.exported_count, export.omitted_resolved_count
                )
            };
            return Ok(NativeContextView {
                text: format!("{summary}\r\n\r\n{}", export.markdown.replace('\n', "\r\n")),
                threads: choices,
                clipboard_text: Some(export.markdown),
                inline_threads,
                open_note_count,
                file_open_counts,
            });
        }
        enum PendingReviewMutation {
            Post {
                body: String,
                task_id: Option<String>,
                anchor: Option<ReviewAnchor>,
            },
            Resolve {
                task_id: String,
                message: Option<String>,
            },
            Abandon {
                task_id: String,
                reason: Option<String>,
            },
            Release {
                task_id: String,
                reason: Option<String>,
            },
        }
        let ensure_file_thread = |thread: &str| -> Result<(), NativeReviewSessionError> {
            if !self.comments.tasks().iter().any(|task| {
                task.task_id == thread
                    && task
                        .anchor
                        .as_ref()
                        .and_then(|anchor| anchor["file"].as_str())
                        == Some(file.as_str())
            }) {
                return Err(NativeReviewSessionError::new(
                    "soda: selected thread does not belong to the current review file.",
                ));
            }
            Ok(())
        };
        let mutation = match action {
            NativeContextAction::Blame { .. } => unreachable!("blame returned above"),
            NativeContextAction::CopyAllNotes => unreachable!("copy-all returned above"),
            NativeContextAction::Notes => None,
            NativeContextAction::PostNote { body, line } => {
                if line.is_some_and(|line| {
                    !shown
                        .rows
                        .iter()
                        .any(|row| row.new.is_some_and(|source| source.number as u64 == line))
                }) {
                    return Err(NativeReviewSessionError::new(
                        "soda: note line is not in the displayed new source.",
                    ));
                }
                Some(PendingReviewMutation::Post {
                    body,
                    task_id: None,
                    anchor: Some(ReviewAnchor {
                        file: file.clone(),
                        side: None,
                        line,
                        start_line: None,
                        end_line: None,
                    }),
                })
            }
            NativeContextAction::PostRangeNote { body, range } => {
                if range.start_line == 0 || range.end_line < range.start_line {
                    return Err(NativeReviewSessionError::new(
                        "soda: note range requires 1-based start_line <= end_line.",
                    ));
                }
                let side_has_line = |line: u64| {
                    shown.rows.iter().any(|row| match range.side {
                        NativeNoteSide::Old => {
                            row.old.is_some_and(|source| source.number as u64 == line)
                        }
                        NativeNoteSide::New => {
                            row.new.is_some_and(|source| source.number as u64 == line)
                        }
                    })
                };
                for line in range.start_line..=range.end_line {
                    if !side_has_line(line) {
                        let side_name = match range.side {
                            NativeNoteSide::Old => "old",
                            NativeNoteSide::New => "new",
                        };
                        return Err(NativeReviewSessionError::new(format!(
                            "soda: note range line {line} is not in the displayed {side_name} source."
                        )));
                    }
                }
                let side_str = match range.side {
                    NativeNoteSide::Old => "old",
                    NativeNoteSide::New => "new",
                };
                Some(PendingReviewMutation::Post {
                    body,
                    task_id: None,
                    anchor: Some(ReviewAnchor {
                        file: file.clone(),
                        side: Some(side_str.to_owned()),
                        line: Some(range.start_line),
                        start_line: Some(range.start_line),
                        end_line: Some(range.end_line),
                    }),
                })
            }
            NativeContextAction::Reply { thread, body } => {
                ensure_file_thread(&thread)?;
                Some(PendingReviewMutation::Post {
                    body,
                    task_id: Some(thread),
                    anchor: None,
                })
            }
            NativeContextAction::ResolveThread { thread, message } => {
                ensure_file_thread(&thread)?;
                Some(PendingReviewMutation::Resolve {
                    task_id: thread,
                    message,
                })
            }
            NativeContextAction::AbandonThread { thread, reason } => {
                ensure_file_thread(&thread)?;
                Some(PendingReviewMutation::Abandon {
                    task_id: thread,
                    reason,
                })
            }
            NativeContextAction::ReleaseThread { thread, reason } => {
                ensure_file_thread(&thread)?;
                Some(PendingReviewMutation::Release {
                    task_id: thread,
                    reason,
                })
            }
        };
        if let Some(pending) = mutation {
            if self.providers.is_some() {
                let fresh = self.fresh_context_body(&file, &cl)?;
                let current = crate::review_display::project_text_file(&fresh)
                    .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
                if current.old.text() != old_content || current.new.text() != new_content {
                    return Err(NativeReviewSessionError::new(
                        "soda: review context body changed before the comment was saved. Refresh and confirm the current file.",
                    ));
                }
            }
            match pending {
                PendingReviewMutation::Post {
                    body,
                    task_id: Some(thread_id),
                    anchor: _,
                } => {
                    self.comments
                        .reply(&thread_id, &body, "human")
                        .map_err(NativeReviewSessionError::new)?;
                }
                PendingReviewMutation::Post {
                    body,
                    task_id: None,
                    anchor,
                } => {
                    self.comments
                        .create_thread(&body, "human", anchor)
                        .map_err(NativeReviewSessionError::new)?;
                }
                PendingReviewMutation::Resolve { task_id, message } => {
                    self.comments
                        .set_status(
                            &task_id,
                            ReviewTaskStatus::Resolved,
                            message.as_deref(),
                            "human",
                        )
                        .map_err(NativeReviewSessionError::new)?;
                }
                PendingReviewMutation::Abandon { task_id, reason } => {
                    self.comments
                        .set_status(
                            &task_id,
                            ReviewTaskStatus::Abandoned,
                            reason.as_deref(),
                            "human",
                        )
                        .map_err(NativeReviewSessionError::new)?;
                }
                PendingReviewMutation::Release { task_id, reason } => {
                    self.comments
                        .set_status(
                            &task_id,
                            ReviewTaskStatus::Active,
                            reason.as_deref(),
                            "human",
                        )
                        .map_err(NativeReviewSessionError::new)?;
                }
            }
        }
        let threads = self.comments.tasks();
        let mut text = format!("Review notes — {file} [{cl}]\r\n");
        let mut choices = Vec::new();
        for task in threads.iter().filter(|task| {
            task.anchor
                .as_ref()
                .and_then(|anchor| anchor["file"].as_str())
                == Some(file.as_str())
        }) {
            let label = format!("{} {:?}", task.task_id, task.status);
            choices.push((task.task_id.clone(), label.clone()));
            text.push_str(&format!("\r\n{label}\r\n"));
            if let Some(anchor) = &task.anchor {
                text.push_str(&format!("Anchor: {anchor}\r\n"));
            }
            for message in &task.messages {
                text.push_str(&format!("{}: {}\r\n", message.actor, message.body));
            }
            if task.status == ReviewTaskStatus::Resolved {
                if let Some(message) = &task.last_message {
                    text.push_str(&format!("Resolution: {message}\r\n"));
                }
            }
        }
        if choices.is_empty() {
            text.push_str("\r\nNo notes for this file.");
        }
        let (inline_threads, open_note_count, file_open_counts) =
            project_inline_thread_summary(&file, threads);
        Ok(NativeContextView {
            text,
            threads: choices,
            clipboard_text: None,
            inline_threads,
            open_note_count,
            file_open_counts,
        })
    }

    /// Exports all unresolved in-memory review comments as read-only
    /// agent instructions.
    pub fn export_unresolved_notes_markdown(
        &self,
    ) -> Result<crate::review_export::ReviewExportResult, NativeReviewSessionError> {
        Ok(self.format_unresolved_notes_export(self.comments.tasks()))
    }

    fn format_unresolved_notes_export(
        &self,
        tasks: &[ReviewTask],
    ) -> crate::review_export::ReviewExportResult {
        let (source_label, source_revision) = match &self.source_identity {
            SourceIdentity::History { oid } => (format!("commit:{oid}"), oid.clone()),
            SourceIdentity::Sidequest { name } => (format!("sidequest:{name}"), name.clone()),
            SourceIdentity::WorkingSet => ("working".to_owned(), "working".to_owned()),
            SourceIdentity::Unspecified => {
                if let Some(oid) = self.bound_history_oid.as_deref() {
                    (format!("commit:{oid}"), oid.to_owned())
                } else {
                    ("working".to_owned(), "working".to_owned())
                }
            }
        };
        let context = crate::review_export::ReviewExportContext {
            source_label,
            source_revision,
        };
        crate::review_export::format_review_instructions(&context, tasks, |task| {
            self.resolve_export_snippet(task)
        })
    }

    fn resolve_export_snippet(
        &self,
        task: &ReviewTask,
    ) -> Option<crate::review_export::ReviewExportSnippet> {
        let anchor = task.anchor.as_ref()?.as_object()?;
        let file = anchor.get("file").and_then(Value::as_str)?;
        let Some(record) = self.records.iter().find(|item| {
            item.get("kind").and_then(Value::as_str) == Some("file")
                && item.get("path").and_then(Value::as_str) == Some(file)
        }) else {
            return Some(crate::review_export::ReviewExportSnippet {
                text: format!("Anchored file `{file}` is not present in the current diff source."),
                stale: true,
            });
        };
        let cl = record
            .get("cl")
            .and_then(Value::as_str)
            .or(self.bound_history_oid.as_deref())
            .unwrap_or("default");
        let record_value = self
            .read_file_body(file, cl)
            .ok()
            .flatten()
            .unwrap_or_else(|| Value::Object(record.clone()));
        let shown = crate::review_display::project_text_file(&record_value).ok()?;
        let side = anchor.get("side").and_then(Value::as_str).unwrap_or("new");
        let source_text = if side == "old" {
            shown.old.text()
        } else {
            shown.new.text()
        };
        let lines: Vec<&str> = source_text.lines().collect();
        let line = anchor.get("line").and_then(Value::as_u64);
        let start_line = anchor.get("startLine").and_then(Value::as_u64).or(line)?;
        let end_line = anchor
            .get("endLine")
            .and_then(Value::as_u64)
            .unwrap_or(start_line);
        if start_line == 0 || end_line < start_line || (end_line as usize) > lines.len() {
            return Some(crate::review_export::ReviewExportSnippet {
                text: format!("Anchor lines {start_line}..={end_line} are out of range for current {side} side."),
                stale: true,
            });
        }
        let mut excerpt = String::new();
        for number in start_line..=end_line {
            let line_text = lines[(number - 1) as usize];
            excerpt.push_str(line_text);
            excerpt.push('\n');
        }
        Some(crate::review_export::ReviewExportSnippet {
            text: excerpt,
            stale: false,
        })
    }

    fn reload_sidequest(&self) -> Result<Vec<VdiffRecord>, NativeReviewSessionError> {
        let SourceIdentity::Sidequest { name } = &self.source_identity else {
            return Err(NativeReviewSessionError::new("not reviewing a sidequest"));
        };
        let records = self
            .providers
            .as_ref()
            .ok_or_else(|| NativeReviewSessionError::new("no live source"))?
            .sidequest_records(name)
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let entry_id = |rows: &[VdiffRecord]| {
            rows.first()
                .and_then(|meta| meta.get("sidequest"))
                .and_then(|entry| entry.get("entryId"))
                .cloned()
        };
        if entry_id(&records) != entry_id(&self.records) {
            return Err(NativeReviewSessionError::new(
                "sidequest instance changed; select the source again",
            ));
        }
        Ok(records)
    }

    fn fresh_context_body(&self, file: &str, cl: &str) -> Result<Value, NativeReviewSessionError> {
        if matches!(self.source_identity, SourceIdentity::Sidequest { .. }) {
            return file_record(&self.reload_sidequest()?, file, cl)
                .cloned()
                .map(Value::Object)
                .ok_or_else(|| {
                    NativeReviewSessionError::new("sidequest file changed; refresh the source")
                });
        }
        let providers = self.providers.as_ref().ok_or_else(|| {
            NativeReviewSessionError::new("native context requires its live provider")
        })?;
        let records = if let Some(oid) = self.bound_history_oid.as_deref() {
            providers.native_history_load(oid, Some(file), false)
        } else {
            match providers
                .get_file(file, cl)
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
            {
                Some(records) => Ok(records),
                None => providers.get_bundle(),
            }
        }
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let mut body = records
            .into_iter()
            .find(|record| {
                record.get("kind").and_then(Value::as_str) == Some("file")
                    && record.get("path").and_then(Value::as_str) == Some(file)
                    && record
                        .get("cl")
                        .and_then(Value::as_str)
                        .is_none_or(|owner| owner == cl)
            })
            .ok_or_else(|| {
                NativeReviewSessionError::new(
                    "native review file or changelist changed before the journal write",
                )
            })?;
        fill_missing_history_text(&mut body);
        Ok(Value::Object(body))
    }

    pub fn merge_file_actions(&self) -> Vec<soda_ui_contract::NativeMergeAvailability> {
        self.files
            .iter()
            .filter(|file| file.action == "merge")
            .map(|file| soda_ui_contract::NativeMergeAvailability {
                file: file.path.clone(),
                changelist: file.cl.clone(),
                has_unresolved_chunks: self.records.iter().any(|record| {
                    record.get("kind").and_then(Value::as_str) == Some("mergeChunk")
                        && record.get("path").and_then(Value::as_str) == Some(file.path.as_str())
                        && record.get("status").and_then(Value::as_str) == Some("unresolved")
                }),
            })
            .collect()
    }

    pub fn supports_actions(&self) -> bool {
        self.source_identity == SourceIdentity::WorkingSet
            && matches!(
                self.action_source,
                ReviewActiveSource::WorkingTree
                    | ReviewActiveSource::PendingChangelist(_)
                    | ReviewActiveSource::HistoryWorkingSet
            )
    }

    pub fn inline_notes_snapshot(&self) -> soda_ui_contract::NativeInlineNotesSnapshot {
        let current_file = self
            .selected
            .as_ref()
            .map(|(file, _)| file.as_str())
            .unwrap_or("");
        let (inline_threads, open_note_count, file_open_counts) =
            project_inline_thread_summary(current_file, self.comments.tasks());
        soda_ui_contract::NativeInlineNotesSnapshot {
            inline_threads,
            open_note_count,
            file_open_counts,
        }
    }

    pub fn merge_transaction(&self) -> Option<soda_ui_contract::NativeMergeTransaction> {
        if !self.supports_actions() {
            return None;
        }
        let options = self.action_options.as_ref()?;
        let transaction =
            crate::merge::inspect_active_transaction(&options.workspace_dir, &options.wt_name)
                .ok()
                .flatten()?;
        let remaining_conflicts = crate::conflicts::read_carried_conflicts(
            &crate::workspace_paths::WorkspacePaths::new(&options.workspace_dir)
                .conflicts_path(&options.wt_name),
        )
        .ok()
        .map(|conflicts| conflicts.len())
        .unwrap_or(transaction.conflict_paths.len());
        Some(soda_ui_contract::NativeMergeTransaction {
            id: transaction.id,
            origin: transaction.origin,
            target_ref: transaction.target_ref,
            remaining_conflicts,
            can_continue: remaining_conflicts == 0,
        })
    }

    pub fn inspect_file_actions(&self) -> Result<NativeActionContext, NativeReviewSessionError> {
        if !self.supports_actions() || self.bound_history_oid.is_some() {
            return Err(NativeReviewSessionError::new(
                "soda: native review source is read-only and cannot mutate.",
            ));
        }
        if self.loading || self.pending_history_oid.is_some() || self.error.is_some() {
            return Err(NativeReviewSessionError::new(
                "soda: native review actions require a current, fully loaded source.",
            ));
        }
        let (path, cl) = self.selected.as_ref().ok_or_else(|| {
            NativeReviewSessionError::new("soda: native review has no selected file.")
        })?;
        let providers = self.providers.as_ref().ok_or_else(|| {
            NativeReviewSessionError::new("soda: captured review source is read-only.")
        })?;
        let manifest = providers
            .get_manifest()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let changelist_files: Vec<String> = manifest
            .iter()
            .filter(|record| {
                record.get("kind").and_then(Value::as_str) == Some("file")
                    && record.get("cl").and_then(Value::as_str) == Some(cl.as_str())
            })
            .filter_map(|record| {
                record
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        if !changelist_files.contains(path) {
            return Err(NativeReviewSessionError::new(
                "soda: selected native review file is no longer in its source changelist.",
            ));
        }
        let current = providers
            .get_file(path, cl)
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
            .and_then(|records| {
                records.into_iter().find(|record| {
                    record.get("kind").and_then(Value::as_str) == Some("file")
                        && record.get("path").and_then(Value::as_str) == Some(path.as_str())
                        && record.get("cl").and_then(Value::as_str) == Some(cl.as_str())
                })
            })
            .ok_or_else(|| {
                NativeReviewSessionError::new(
                    "soda: selected native review file is no longer in its source changelist.",
                )
            })?;
        let shown = self.hydrate_selected(self.generation)?.ok_or_else(|| {
            NativeReviewSessionError::new("soda: selected native review body is unavailable.")
        })?;
        // Normalize missing add/delete sides symmetrically before comparing because initial
        // working-set hydration fills the absent side with "" while providers.get_file returns null.
        let mut shown_cmp = shown.as_object().cloned().unwrap_or_default();
        fill_missing_history_text(&mut shown_cmp);
        let mut current_cmp = current.clone();
        fill_missing_history_text(&mut current_cmp);
        for field in ["oldContent", "newContent", "orig", "changed", "action"] {
            if shown_cmp.get(field) != current_cmp.get(field) {
                return Err(NativeReviewSessionError::new(
                    "soda: selected native review body changed. Refresh before acting.",
                ));
            }
        }
        let records = providers
            .get_bundle()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let options = self.action_options.as_ref().ok_or_else(|| {
            NativeReviewSessionError::new("soda: native action source has no live options.")
        })?;
        let conflicts = crate::conflicts::read_carried_conflicts(
            &crate::workspace_paths::WorkspacePaths::new(&options.workspace_dir)
                .conflicts_path(&options.wt_name),
        )
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let active_tx =
            crate::merge::inspect_active_transaction(&options.workspace_dir, &options.wt_name)
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let merge_transaction =
            active_tx
                .as_ref()
                .map(|tx| soda_ui_contract::NativeMergeTransaction {
                    id: tx.id.clone(),
                    origin: tx.origin.clone(),
                    target_ref: tx.target_ref.clone(),
                    remaining_conflicts: conflicts.len(),
                    can_continue: conflicts.is_empty(),
                });
        let revision_bytes = serde_json::to_vec(&(&records, &manifest, &conflicts, &active_tx))
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let revision = Sha256::digest(&revision_bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let body = crate::review_display::project_text_file(&Value::Object(current))
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let merge = records.iter().find(|record| {
            record.get("kind").and_then(Value::as_str) == Some("merge")
                && record.get("path").and_then(Value::as_str) == Some(path.as_str())
        });
        let merge_references = merge.map(native_merge_sides).unwrap_or_default();
        let merge_chunks = records
            .iter()
            .filter(|record| {
                merge.is_some()
                    && record.get("kind").and_then(Value::as_str) == Some("mergeChunk")
                    && record.get("path").and_then(Value::as_str) == Some(path.as_str())
                    && record.get("status").and_then(Value::as_str) == Some("unresolved")
            })
            .map(|record| {
                Ok(NativeMergeChunk {
                    id: record
                        .get("chunk")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                        .ok_or_else(|| {
                            NativeReviewSessionError::new(
                                "soda: native merge chunk has no canonical identity.",
                            )
                        })?
                        .to_owned(),
                    ordinal: record
                        .get("ordinal")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| {
                            NativeReviewSessionError::new(
                                "soda: native merge chunk has no ordinal.",
                            )
                        })?,
                    sides: native_merge_sides(record),
                })
            })
            .collect::<Result<Vec<_>, NativeReviewSessionError>>()?;
        let staged_conflict = if merge.is_some() {
            crate::resolve::inspect_staged_conflict(
                &options.repo_root,
                &options.workspace_dir,
                &options.wt_name,
                path,
            )
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
            .map(Box::new)
        } else {
            None
        };
        let pending_path = crate::workspace_paths::WorkspacePaths::new(&options.workspace_dir)
            .pending_path(&options.wt_name);
        let mut available_changelists = Vec::new();
        if let Ok((pending, _)) = crate::sidecar::read_pending(
            &pending_path,
            crate::sidecar::PendingState {
                version: crate::sidecar::PENDING_VERSION,
                changelists: Default::default(),
                chunk_ownership: None,
                ownership: None,
                transition: None,
            },
        ) {
            available_changelists.extend(pending.changelists.keys().cloned());
        }
        for record in &manifest {
            if record.get("kind").and_then(Value::as_str) == Some("file") {
                if let Some(entry_cl) = record.get("cl").and_then(Value::as_str) {
                    if !entry_cl.is_empty() {
                        available_changelists.push(entry_cl.to_owned());
                    }
                }
            }
        }
        if !cl.is_empty() {
            available_changelists.push(cl.clone());
        }
        available_changelists.sort();
        available_changelists.dedup();
        if let Some(pos) = available_changelists
            .iter()
            .position(|name| name == "default")
        {
            if pos > 0 {
                let default_cl = available_changelists.remove(pos);
                available_changelists.insert(0, default_cl);
            }
        }

        let mut assignable_files: Vec<soda_ui_contract::NativeAssignableFile> = Vec::new();
        for record in &manifest {
            if record.get("kind").and_then(Value::as_str) != Some("file") {
                continue;
            }
            let Some(entry_path) = record.get("path").and_then(Value::as_str) else {
                continue;
            };
            let entry_cl = record.get("cl").and_then(Value::as_str).unwrap_or("");
            if let Some(existing) = assignable_files
                .iter_mut()
                .find(|item| item.path == entry_path)
            {
                if entry_path == path.as_str() && entry_cl == cl.as_str() {
                    existing.changelist = entry_cl.to_owned();
                }
            } else {
                assignable_files.push(soda_ui_contract::NativeAssignableFile {
                    path: entry_path.to_owned(),
                    changelist: entry_cl.to_owned(),
                });
            }
        }

        Ok(NativeActionContext {
            revision,
            file: path.clone(),
            changelist: cl.clone(),
            old_content: body.old.text().to_owned(),
            new_content: body.new.text().to_owned(),
            changelist_files,
            available_changelists,
            assignable_files,
            merge_references,
            merge_chunks,
            staged_conflict,
            merge_transaction: merge_transaction.map(Box::new),
        })
    }
}

mod actions;

fn load_manifest(
    providers: &ReviewProviders,
) -> Result<Vec<VdiffRecord>, NativeReviewSessionError> {
    providers
        .get_manifest()
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))
}

fn load_history_records(
    providers: &ReviewProviders,
    oid: &str,
) -> Result<Vec<VdiffRecord>, NativeReviewSessionError> {
    providers
        .native_history_load(oid, None, true)
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))
}

fn prepare_working_set_selected_body(
    providers: &ReviewProviders,
    records: &[VdiffRecord],
    preferred: Option<(&str, &str)>,
) -> Result<Option<(String, String, VdiffRecord)>, NativeReviewSessionError> {
    let selected = resolve_manifest_file(records, preferred);
    let Some(selected) = selected else {
        return Ok(None);
    };
    let Some(path) = selected.get("path").and_then(Value::as_str) else {
        return Ok(None);
    };
    let cl = selected
        .get("cl")
        .and_then(Value::as_str)
        .unwrap_or("default");
    let Some(records) = providers
        .get_file(path, cl)
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
    else {
        return Ok(None);
    };
    let Some(mut body) = records.into_iter().find(|record| {
        record.get("kind").and_then(Value::as_str) == Some("file")
            && record.get("path").and_then(Value::as_str) == Some(path)
    }) else {
        return Ok(None);
    };
    fill_missing_history_text(&mut body);
    Ok(Some((path.to_owned(), cl.to_owned(), body)))
}

fn prepare_history_selected_body(
    providers: &ReviewProviders,
    oid: &str,
    records: &[VdiffRecord],
    preferred_path: Option<&str>,
) -> Result<(String, VdiffRecord), NativeReviewSessionError> {
    let selected_path = preferred_path
        .filter(|path| {
            records.iter().any(|record| {
                record.get("kind").and_then(Value::as_str) == Some("file")
                    && record.get("path").and_then(Value::as_str) == Some(*path)
            })
        })
        .or_else(|| {
            records.iter().find_map(|record| {
                (record.get("kind").and_then(Value::as_str) == Some("file"))
                    .then(|| record.get("path").and_then(Value::as_str))
                    .flatten()
            })
        });
    let Some(path) = selected_path else {
        return Ok((String::new(), VdiffRecord::new()));
    };
    let mut body = providers
        .native_history_load(oid, Some(path), false)
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
        .into_iter()
        .find(|record| {
            record.get("kind").and_then(Value::as_str) == Some("file")
                && record.get("path").and_then(Value::as_str) == Some(path)
        })
        .ok_or_else(|| {
            NativeReviewSessionError::new(format!(
                "soda: native vdiff history source '{oid}' has no file '{path}'."
            ))
        })?;
    fill_missing_history_text(&mut body);
    Ok((path.to_owned(), body))
}

fn fill_missing_history_text(record: &mut serde_json::Map<String, Value>) {
    let old_ok = record.get("oldContent").and_then(Value::as_str).is_some();
    let new_ok = record.get("newContent").and_then(Value::as_str).is_some();
    if !old_ok && !new_ok {
        return;
    }
    if !old_ok {
        record.insert("oldContent".to_owned(), Value::String(String::new()));
    }
    if !new_ok {
        record.insert("newContent".to_owned(), Value::String(String::new()));
    }
}

fn native_merge_sides(record: &serde_json::Map<String, Value>) -> Vec<NativeMergeSide> {
    [
        ("currentRef", "currentName", "current", "Current"),
        ("otherRef", "otherName", "other", "Incoming"),
        ("baseRef", "baseName", "base", "Base"),
    ]
    .into_iter()
    .map(|(reference, name, content, label)| {
        let reference = record
            .get(reference)
            .and_then(Value::as_str)
            .unwrap_or(match content {
                "current" => "current",
                "other" => "incoming",
                _ => "base",
            });
        let name = record
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or(reference);
        NativeMergeSide {
            reference: reference.to_owned(),
            label: format!("{label}: {name} [{reference}]"),
            content: record
                .get(content)
                .and_then(Value::as_str)
                .map(str::to_owned),
        }
    })
    .collect()
}

fn inventory_files(records: &[VdiffRecord]) -> Vec<NativeReviewInventoryFile> {
    records
        .iter()
        .filter(|record| record.get("kind").and_then(Value::as_str) == Some("file"))
        .map(|record| NativeReviewInventoryFile {
            path: record
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            cl: record
                .get("cl")
                .and_then(Value::as_str)
                .unwrap_or("default")
                .to_owned(),
            action: if records.iter().any(|merge| {
                merge.get("kind").and_then(Value::as_str) == Some("merge")
                    && merge.get("path") == record.get("path")
            }) {
                "merge"
            } else {
                record
                    .get("action")
                    .and_then(Value::as_str)
                    .unwrap_or("edit")
            }
            .to_owned(),
            hydrated: record.get("newContent").is_some() || record.get("oldContent").is_some(),
        })
        .collect()
}

fn unix_millis() -> Result<u64, NativeReviewSessionError> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
        .as_millis() as u64)
}

fn file_record<'a>(records: &'a [VdiffRecord], path: &str, cl: &str) -> Option<&'a VdiffRecord> {
    records.iter().find(|record| {
        record.get("kind").and_then(Value::as_str) == Some("file")
            && record.get("path").and_then(Value::as_str) == Some(path)
            && record
                .get("cl")
                .and_then(Value::as_str)
                .is_none_or(|value| value == cl)
    })
}

fn resolve_manifest_file<'a>(
    records: &'a [VdiffRecord],
    preferred: Option<(&str, &str)>,
) -> Option<&'a VdiffRecord> {
    if let Some((path, cl)) = preferred {
        if let Some(exact) = records.iter().find(|record| {
            record.get("kind").and_then(Value::as_str) == Some("file")
                && record.get("path").and_then(Value::as_str) == Some(path)
                && record
                    .get("cl")
                    .and_then(Value::as_str)
                    .unwrap_or("default")
                    == cl
        }) {
            return Some(exact);
        }
        if let Some(path_match) = records.iter().find(|record| {
            record.get("kind").and_then(Value::as_str) == Some("file")
                && record.get("path").and_then(Value::as_str) == Some(path)
        }) {
            return Some(path_match);
        }
    }
    records
        .iter()
        .find(|record| record.get("kind").and_then(Value::as_str) == Some("file"))
}

fn project_inline_thread_summary(
    current_file: &str,
    tasks: &[ReviewTask],
) -> (
    Vec<soda_ui_contract::NativeInlineThread>,
    usize,
    Vec<(String, usize)>,
) {
    use soda_ui_contract::{NativeInlineMessage, NativeInlineThread, NativeNoteSide};

    let mut open_note_count = 0usize;
    let mut counts_by_file: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut inline_threads = Vec::new();

    for task in tasks {
        let is_open = task.status == ReviewTaskStatus::Active;
        let file = task
            .anchor
            .as_ref()
            .and_then(|anchor| anchor.get("file"))
            .and_then(Value::as_str);
        if is_open {
            open_note_count += 1;
            if let Some(path) = file {
                *counts_by_file.entry(path.to_owned()).or_insert(0) += 1;
            }
        }
        if file != Some(current_file) {
            continue;
        }
        let side = match task
            .anchor
            .as_ref()
            .and_then(|anchor| anchor.get("side"))
            .and_then(Value::as_str)
        {
            Some("old") => NativeNoteSide::Old,
            _ => NativeNoteSide::New,
        };
        let start_line = task
            .anchor
            .as_ref()
            .and_then(|anchor| {
                anchor
                    .get("startLine")
                    .and_then(Value::as_u64)
                    .or_else(|| anchor.get("line").and_then(Value::as_u64))
            })
            .unwrap_or(1)
            .max(1);
        let end_line = task
            .anchor
            .as_ref()
            .and_then(|anchor| anchor.get("endLine").and_then(Value::as_u64))
            .unwrap_or(start_line)
            .max(start_line);
        let messages = task
            .messages
            .iter()
            .map(|msg| NativeInlineMessage {
                actor: msg.actor.clone(),
                body: msg.body.clone(),
            })
            .collect();
        inline_threads.push(NativeInlineThread {
            id: task.task_id.clone(),
            file: current_file.to_owned(),
            side,
            start_line,
            end_line,
            resolved: !is_open,
            messages,
        });
    }
    inline_threads.sort_by_key(|thread| {
        (
            thread.end_line,
            thread.start_line,
            matches!(thread.side, NativeNoteSide::New),
            thread.id.clone(),
        )
    });
    let file_open_counts = counts_by_file.into_iter().collect();
    (inline_threads, open_note_count, file_open_counts)
}

fn splice_chunk_revert(
    old_content: &str,
    new_content: &str,
    old_start: usize,
    old_end: usize,
    new_start: usize,
    new_end: usize,
) -> Result<String, String> {
    if old_start > old_end || new_start > new_end || (old_start == old_end && new_start == new_end)
    {
        return Err("soda: invalid chunk line range for revert.".to_owned());
    }
    let old_lines: Vec<&str> = old_content.split_inclusive('\n').collect();
    let new_lines: Vec<&str> = new_content.split_inclusive('\n').collect();
    if old_end > old_lines.len() || new_end > new_lines.len() {
        return Err("soda: chunk revert range is out of bounds for current file.".to_owned());
    }
    let mut result = String::with_capacity(new_content.len().max(old_content.len()));
    for line in &new_lines[..new_start] {
        result.push_str(line);
    }
    for line in &old_lines[old_start..old_end] {
        result.push_str(line);
    }
    for line in &new_lines[new_end..] {
        result.push_str(line);
    }
    if result == new_content {
        return Err("soda: selected chunk has no changes to revert.".to_owned());
    }
    Ok(result)
}

pub type NativeLiveInventory = (
    Vec<soda_ui_contract::TextFile>,
    usize,
    Vec<(String, String)>,
);

pub fn to_contract_source_identity(
    identity: &SourceIdentity,
) -> soda_ui_contract::ContractSourceIdentity {
    identity.clone()
}

pub fn project_live_files(
    session: &mut NativeReviewSession,
) -> Result<NativeLiveInventory, String> {
    let snapshot = session.snapshot();
    let mut files = Vec::with_capacity(snapshot.files.len());
    let mut identities = Vec::with_capacity(snapshot.files.len());
    let mut selected = 0;
    for (index, file) in snapshot.files.iter().enumerate() {
        let is_selected = snapshot
            .selected
            .as_ref()
            .is_some_and(|(path, cl)| path == &file.path && cl == &file.cl);
        if is_selected {
            selected = index;
        }
        identities.push((file.path.clone(), file.cl.clone()));
        let record = if is_selected {
            session
                .hydrate_selected(snapshot.generation)
                .map_err(|error| error.to_string())?
        } else {
            None
        };
        let projected = match record {
            Some(record) => crate::review_display::project_captured_file(&record)
                .or_else(|_| {
                    crate::review_display::project_captured_file(&serde_json::json!({
                        "kind": "file",
                        "path": file.path,
                        "action": file.action,
                    }))
                })
                .map_err(|error| error.to_string())?,
            None => crate::review_display::project_captured_file(&serde_json::json!({
                "kind": "file",
                "path": file.path,
                "action": file.action,
            }))
            .map_err(|error| error.to_string())?,
        };
        files.push(projected);
    }
    Ok((files, selected, identities))
}

fn selected_working_file_changed(
    session: &NativeReviewSession,
    watch_root: &Path,
    event: &crate::review_live_watch::ReviewWatchEvent,
) -> bool {
    let snapshot = session.snapshot();
    if snapshot.source_identity != SourceIdentity::WorkingSet {
        return false;
    }
    let Some((selected_path, _)) = snapshot.selected.as_ref() else {
        return false;
    };
    let selected_path = Path::new(selected_path);
    event.paths.iter().any(|path| {
        let relative = path.strip_prefix(watch_root).unwrap_or(path);
        relative.components().eq(selected_path.components())
    })
}

fn pending_metadata_changed(
    session: &NativeReviewSession,
    event: &crate::review_live_watch::ReviewWatchEvent,
) -> bool {
    if session.snapshot().source_identity != SourceIdentity::WorkingSet {
        return false;
    }
    let Some(pending_path) = session.pending_path() else {
        return false;
    };
    event
        .paths
        .iter()
        .any(|path| crate::review_live_watch::is_pending_metadata_path(path, &pending_path))
}

pub fn live_watch_refresh_required(
    session: &NativeReviewSession,
    watch_root: &Path,
    event: &crate::review_live_watch::ReviewWatchEvent,
) -> bool {
    if selected_working_file_changed(session, watch_root, event)
        || pending_metadata_changed(session, event)
    {
        return true;
    }

    let Ok((git_dir, common_git_dir)) = session.git_dirs() else {
        return false;
    };
    event.paths.iter().any(|path| {
        let relative = path
            .strip_prefix(&git_dir)
            .ok()
            .or_else(|| path.strip_prefix(&common_git_dir).ok());
        relative.is_some_and(|relative| match relative.components().next() {
            Some(std::path::Component::Normal(name)) => {
                let name = name.to_string_lossy();
                name != "objects" && name != "hooks" && name != "logs"
            }
            _ => false,
        })
    })
}

#[cfg(test)]
mod inline_and_chunk_tests {
    use super::{project_inline_thread_summary, splice_chunk_revert};
    use crate::review_export::{
        ReviewMessageRole, ReviewTask, ReviewTaskStatus, ReviewThreadMessage,
    };
    use soda_ui_contract::NativeNoteSide;

    #[test]
    fn splice_chunk_revert_handles_replace_insert_delete_and_guards() {
        let old = "a\nb\nc\nd\n";
        let new = "a\nB1\nB2\nc\nd\n";
        assert_eq!(
            splice_chunk_revert(old, new, 1, 2, 1, 3).unwrap(),
            "a\nb\nc\nd\n"
        );

        let inserted = "a\nextra\nb\n";
        assert_eq!(
            splice_chunk_revert("a\nb\n", inserted, 1, 1, 1, 2).unwrap(),
            "a\nb\n"
        );

        let deleted = "a\nc\n";
        assert_eq!(
            splice_chunk_revert("a\nb\nc\n", deleted, 1, 2, 1, 1).unwrap(),
            "a\nb\nc\n"
        );

        assert!(splice_chunk_revert(old, new, 2, 2, 1, 1).is_err());
        assert!(splice_chunk_revert(old, new, 0, 99, 0, 1).is_err());
        assert!(splice_chunk_revert("a\nb\n", "a\nb\n", 0, 1, 0, 1).is_err());
    }

    #[test]
    fn project_inline_thread_summary_counts_open_notes_and_orders_current_file() {
        let make_task =
            |id: &str, file: &str, side: &str, start: u64, end: u64, status| ReviewTask {
                task_id: id.to_owned(),
                thread_id: id.to_owned(),
                status,
                anchor: Some(serde_json::json!({
                    "file": file,
                    "side": side,
                    "startLine": start,
                    "endLine": end,
                })),
                messages: vec![ReviewThreadMessage {
                    message_id: format!("m-{id}"),
                    ts: "2026-01-01T00:00:00Z".to_owned(),
                    role: ReviewMessageRole::Human,
                    actor: "human".to_owned(),
                    body: format!("body-{id}"),
                }],
                body: format!("body-{id}"),
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
                actor: Some("human".to_owned()),
                last_message: Some(format!("body-{id}")),
                last_role: Some(ReviewMessageRole::Human),
            };
        let tasks = vec![
            make_task("t2", "src/a.rs", "new", 10, 12, ReviewTaskStatus::Active),
            make_task("t1", "src/a.rs", "old", 3, 3, ReviewTaskStatus::Active),
            make_task("t3", "src/a.rs", "new", 5, 5, ReviewTaskStatus::Resolved),
            make_task("t4", "src/b.rs", "new", 1, 2, ReviewTaskStatus::Active),
        ];

        let (threads, open_count, per_file) = project_inline_thread_summary("src/a.rs", &tasks);
        assert_eq!(open_count, 3);
        assert_eq!(
            per_file,
            vec![("src/a.rs".to_owned(), 2), ("src/b.rs".to_owned(), 1)]
        );
        assert_eq!(threads.len(), 3);
        assert_eq!(threads[0].id, "t1");
        assert_eq!(threads[0].side, NativeNoteSide::Old);
        assert!(!threads[0].resolved);
        assert_eq!(threads[1].id, "t3");
        assert!(threads[1].resolved);
        assert_eq!(threads[2].id, "t2");
        assert_eq!(threads[2].start_line, 10);
        assert_eq!(threads[2].end_line, 12);
    }
}
