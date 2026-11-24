use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use soda_ui_contract::{
    NativeActionContext, NativeActionResult, NativeFileAction, NativeMergeChunk, NativeMergeSide,
};
use uuid::Uuid;

use crate::review_live_watch::{ReviewLiveSession, ReviewLiveSnapshot};
use crate::review_navigation::{
    acknowledge_review_navigation, ReviewNavigationAckStatus, ReviewNavigationTarget,
};
use crate::review_providers::{
    create_vdiff_providers, ReviewProviderOptions, ReviewProviders, VdiffSource,
};
use crate::review_records::VdiffRecord;
use crate::review_sessions::{
    self, acquire_review_writer_guard, BindReviewSessionInput, BoundReviewSession,
    ReviewRuntimeKind, ReviewSessionRuntimeInput, ReviewSessionSurface,
    UpdateReviewSessionRuntimeInput,
};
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceIdentity {
    WorkingSet,
    History { oid: String },
    Unspecified,
}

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
    session_id: Option<String>,
    capabilities: Vec<String>,
    files: Vec<NativeReviewInventoryFile>,
    sources: Vec<VdiffSource>,
    selected: Option<(String, String)>,
    binding_revision: u64,
    inventory_revision: u64,
    source_request_revision: u64,
    source_identity: SourceIdentity,
    loading: bool,
    error: Option<String>,
    bound: Option<BoundReviewSession>,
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
    pending_visible_navigation: Option<(String, Option<u64>)>,
    pending_hunk_row: Option<(String, usize)>,
    history_selector: bool,
}

pub struct NativeAgentSourceTransition {
    shown: Value,
    binding_revision: u64,
    inventory_revision: u64,
    source_request_revision: u64,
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

fn typed_records_to_values(records: &[VdiffRecord]) -> Vec<Value> {
    records.iter().cloned().map(Value::Object).collect()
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
            session_id: None,
            capabilities: Vec::new(),
            files,
            sources: Vec::new(),
            selected,
            binding_revision: 0,
            inventory_revision: 0,
            source_request_revision: 0,
            source_identity: SourceIdentity::Unspecified,
            loading: false,
            error: None,
            bound: None,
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
            pending_visible_navigation: None,
            pending_hunk_row: None,
            history_selector: false,
        }
    }

    pub fn open_live(
        working_dir: &Path,
        args: &[String],
    ) -> Result<Self, NativeReviewSessionError> {
        let request = review_tdiff::parse_request(args)?;
        let (mut options, active) =
            review_tdiff::provider_options_for_request(working_dir, &request)?;
        let history_selector =
            request.history_alias || matches!(&active, ReviewActiveSource::WorkingTree);
        if history_selector {
            options.ellipsis_alias = true;
        }
        let providers = create_vdiff_providers(options.clone());
        let records = load_manifest(&providers)?;
        let sources = if request.history_alias {
            providers
                .get_sources()
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let now = review_sessions::current_timestamp()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let session_id = format!("native-vdiff-{}", Uuid::new_v4());
        let runtime = ReviewSessionRuntimeInput::new(
            ReviewRuntimeKind::NativeViewer,
            std::process::id(),
            &now,
            &now,
        );
        let bound = review_sessions::try_bind_review_session(BindReviewSessionInput {
            session_id: session_id.clone(),
            surface: ReviewSessionSurface::Vdiff,
            cwd: working_dir.to_path_buf(),
            repo_root_hint: Some(options.repo_root.clone()),
            runtime,
            records: None,
            open_task_count: 0,
            title: Some("sd vdiff".to_owned()),
            now: Some(now.clone()),
            generated_at: Some(now.clone()),
        })
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
        .ok_or_else(|| {
            NativeReviewSessionError::new(
                "soda: native vdiff requires an initialized Soda workspace.",
            )
        })?;
        let files = inventory_files(&records);
        let selected = files
            .first()
            .map(|file| (file.path.clone(), file.cl.clone()));
        let mut live = ReviewLiveSession::new();
        live.set_enabled(true);
        live.begin_refresh();
        live.end_refresh_ok(unix_millis()?);
        let session = Self {
            live,
            generation: 1,
            session_id: Some(session_id),
            capabilities: vec!["navigate".to_owned()],
            files,
            sources,
            selected,
            binding_revision: 1,
            inventory_revision: 1,
            source_request_revision: 0,
            source_identity: SourceIdentity::WorkingSet,
            loading: false,
            error: None,
            bound: Some(bound),
            providers: Some(providers),
            action_options: Some(options),
            action_source: active,
            records,
            bound_history_oid: None,
            pending_history_oid: None,
            prepared_history: None,
            prepared_restore: None,
            prepared_refresh: None,
            accepted_selected_body: None,
            pending_visible_navigation: None,
            pending_hunk_row: None,
            history_selector,
        };
        publish_native_canonical(
            session
                .bound
                .as_ref()
                .ok_or_else(|| NativeReviewSessionError::new("native session is not bound"))?,
            &session.records,
            Some(now.clone()),
            &session.source_identity,
            session.binding_revision,
            session.inventory_revision,
        )?;
        let mut runtime = ReviewSessionRuntimeInput::new(
            ReviewRuntimeKind::NativeViewer,
            std::process::id(),
            &now,
            &now,
        );
        runtime.capabilities.push("navigate".to_owned());
        let bound = session
            .bound
            .as_ref()
            .ok_or_else(|| NativeReviewSessionError::new("native session is not bound"))?;
        review_sessions::update_review_session_runtime(UpdateReviewSessionRuntimeInput {
            workspace_dir: bound.workspace_dir.clone(),
            session_id: bound.session_id.clone(),
            runtime,
            now: Some(now),
        })
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        Ok(session)
    }

    pub fn session_dir(&self) -> Option<&Path> {
        self.bound.as_ref().map(|bound| bound.session_dir.as_path())
    }

    pub fn set_control_url(&mut self, url: String) -> Result<(), NativeReviewSessionError> {
        let bound = self.bound.as_ref().ok_or_else(|| {
            NativeReviewSessionError::new("native control requires a bound session")
        })?;
        let existing =
            review_sessions::read_review_session(&bound.workspace_dir, &bound.session_id)
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
                .and_then(|session| session.runtime)
                .ok_or_else(|| {
                    NativeReviewSessionError::new("native control requires an owned runtime")
                })?;
        let now = review_sessions::current_timestamp()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let mut runtime = ReviewSessionRuntimeInput::new(
            ReviewRuntimeKind::NativeViewer,
            std::process::id(),
            existing.started_at,
            &now,
        );
        runtime.url = Some(url);
        runtime.capabilities = vec![
            "navigate".to_owned(),
            "file-hunks".to_owned(),
            "note".to_owned(),
        ];
        self.capabilities = runtime.capabilities.clone();
        review_sessions::update_review_session_runtime(UpdateReviewSessionRuntimeInput {
            workspace_dir: bound.workspace_dir.clone(),
            session_id: bound.session_id.clone(),
            runtime,
            now: Some(now),
        })
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))
    }

    pub fn prepare_initial_presentation(&mut self) -> Result<(), NativeReviewSessionError> {
        if self.accepted_selected_body.is_none() && self.bound_history_oid.is_none() {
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

    pub fn focused_file(
        &self,
        file: &str,
        source_id: Option<&str>,
    ) -> Result<Value, NativeReviewSessionError> {
        let source = source_id.unwrap_or("workingSet");
        let providers = self.providers.as_ref().ok_or_else(|| {
            NativeReviewSessionError::new("captured input has no live hunk inventory")
        })?;
        let records = if source == "workingSet" {
            load_manifest(providers)?
        } else {
            self.advertised_history_oid(source)?;
            load_history_records(providers, source)?
        };
        let record_values = typed_records_to_values(&records);
        let structure = review_sessions::build_review_session_structure(
            self.session_id
                .clone()
                .ok_or_else(|| NativeReviewSessionError::new("missing review session"))?,
            &record_values,
            None,
        )
        .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let exact = structure.files.iter().find(|entry| entry.id == file);
        let candidates = structure
            .files
            .iter()
            .filter(|entry| entry.path == file)
            .collect::<Vec<_>>();
        let entry = exact
            .or_else(|| (candidates.len() == 1).then(|| candidates[0]))
            .ok_or_else(|| {
                NativeReviewSessionError::new(format!(
                    "exact review file is missing or ambiguous: {file}. Candidates: {}",
                    candidates
                        .iter()
                        .map(|entry| entry.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?;
        let body = if source == "workingSet" {
            prepare_working_set_selected_body(providers, &records, Some((&entry.path, &entry.cl)))?
                .map(|(_, _, body)| body)
                .or_else(|| file_record(&records, &entry.path, &entry.cl).cloned())
        } else {
            Some(prepare_history_selected_body(providers, source, &records, Some(&entry.path))?.1)
        }
        .ok_or_else(|| NativeReviewSessionError::new("review file body is unavailable"))?;
        let projected = match crate::review_display::project_text_file(&Value::Object(body.clone()))
        {
            Ok(projected) => projected,
            Err(error) => {
                return Ok(json!({
                    "sessionId": self.session_id, "sourceId": source, "fileId": entry.id,
                    "path": entry.path, "cl": entry.cl, "hunkStatus": "unavailable",
                    "hunkReason": error.to_string(), "hunks": [],
                }))
            }
        };
        let diff_digest = crate::review_hunks::diff_digest(&projected);
        let generation = crate::review_hunks::tuple_digest(&[
            "sd-native-file/v1",
            self.session_id.as_deref().unwrap_or_default(),
            source,
            &self.binding_revision.to_string(),
            &self.inventory_revision.to_string(),
            &entry.id,
            &diff_digest,
        ]);
        let hunks = crate::review_hunks::inventory(&projected, source, &entry.cl, &diff_digest);
        Ok(json!({
            "sessionId": self.session_id, "sourceId": source, "fileId": entry.id,
            "path": entry.path, "cl": entry.cl, "generation": generation,
            "diffDigest": diff_digest, "hunkStatus": "complete", "hunks": hunks,
            "oldLineCount": projected.old.text().lines().count(),
            "newLineCount": projected.new.text().lines().count(),
        }))
    }

    pub fn begin_agent_source_transition(
        &mut self,
        request: &soda_ui_contract::NativeAgentRequest,
    ) -> Result<Option<NativeAgentSourceTransition>, NativeReviewSessionError> {
        if !matches!(
            request.operation,
            soda_ui_contract::NativeAgentOperation::Navigate { .. }
        ) || request.target.source_id.as_deref().unwrap_or("workingSet")
            == self.bound_history_oid.as_deref().unwrap_or("workingSet")
        {
            return Ok(None);
        }
        let shown = self.validate_agent_request(request)?;
        let source = shown["sourceId"]
            .as_str()
            .ok_or_else(|| NativeReviewSessionError::new("focused source is missing"))?;
        if source == "workingSet" {
            self.request_working_set_source()?;
        } else {
            self.request_history_source(source)?;
        }
        Ok(Some(NativeAgentSourceTransition {
            shown,
            binding_revision: self.binding_revision,
            inventory_revision: self.inventory_revision,
            source_request_revision: self.source_request_revision,
        }))
    }

    pub fn complete_agent_source_transition(
        &mut self,
        request: soda_ui_contract::NativeAgentRequest,
        transition: NativeAgentSourceTransition,
    ) -> Result<String, NativeReviewSessionError> {
        if self.source_request_revision != transition.source_request_revision
            || transition.binding_revision.checked_add(1) != Some(self.binding_revision)
            || transition.inventory_revision.checked_add(1) != Some(self.inventory_revision)
            || self.bound_history_oid.as_deref().unwrap_or("workingSet")
                != transition.shown["sourceId"]
            || self.loading
            || self.error.is_some()
        {
            return Err(NativeReviewSessionError::new(
                "native agent source transition was superseded or failed",
            ));
        }
        let shown = self.focused_file(&request.target.file, request.target.source_id.as_deref())?;
        let mut before = transition.shown;
        let mut after = shown.clone();
        before
            .as_object_mut()
            .ok_or_else(|| NativeReviewSessionError::new("focused context is not an object"))?
            .remove("generation");
        after
            .as_object_mut()
            .ok_or_else(|| NativeReviewSessionError::new("focused context is not an object"))?
            .remove("generation");
        if before != after {
            return Err(NativeReviewSessionError::new(
                "native context snapshot changed during source binding",
            ));
        }
        // The supplied generation was checked before this requested transition.
        // Only its own binding may change. The exact source/file/diff stays equal.
        self.apply_agent_request(request, shown.as_object().cloned().unwrap_or_default())
    }

    pub fn agent_request(
        &mut self,
        request: soda_ui_contract::NativeAgentRequest,
    ) -> Result<String, NativeReviewSessionError> {
        let shown = self.validate_agent_request(&request)?;
        self.apply_agent_request(request, shown.as_object().cloned().unwrap_or_default())
    }

    fn validate_agent_request(
        &self,
        request: &soda_ui_contract::NativeAgentRequest,
    ) -> Result<Value, NativeReviewSessionError> {
        use soda_ui_contract::NativeAgentOperation;
        let target = &request.target;
        let shown = self.focused_file(&target.file, target.source_id.as_deref())?;
        if request.operation == NativeAgentOperation::Show {
            return Ok(shown);
        }
        if self.loading || self.pending_history_oid.is_some() || self.error.is_some() {
            return Err(NativeReviewSessionError::new(
                "native context source is not ready",
            ));
        }
        let generation = target.generation.as_deref().ok_or_else(|| {
            NativeReviewSessionError::new(
                "guarded native context requires -g from focused review show",
            )
        })?;
        if shown["generation"].as_str() != Some(generation) || shown["hunkStatus"] != "complete" {
            return Err(NativeReviewSessionError::new(
                "native context snapshot changed. Re-enumerate the exact source and file.",
            ));
        }
        if let Some(hunk) = &target.hunk_id {
            if !shown["hunks"]
                .as_array()
                .is_some_and(|hunks| hunks.iter().any(|entry| entry["id"] == *hunk))
            {
                return Err(NativeReviewSessionError::new(
                    "hunk is not in the exact current inventory",
                ));
            }
        }
        if let Some(line) = target.line {
            let lines = shown["oldLineCount"]
                .as_u64()
                .unwrap_or_default()
                .max(shown["newLineCount"].as_u64().unwrap_or_default());
            if line == 0 || line > lines {
                return Err(NativeReviewSessionError::new(
                    "line is outside the exact source",
                ));
            }
        }
        Ok(shown)
    }

    fn apply_agent_request(
        &mut self,
        request: soda_ui_contract::NativeAgentRequest,
        shown: VdiffRecord,
    ) -> Result<String, NativeReviewSessionError> {
        use crate::task_journal::threads::{post_review_task, PostReviewTaskInput};
        use soda_ui_contract::NativeAgentOperation;
        let target = request.target;
        if request.operation == NativeAgentOperation::Show {
            return Ok(Value::Object(shown).to_string());
        }
        let generation = shown["generation"]
            .as_str()
            .ok_or_else(|| NativeReviewSessionError::new("focused generation is missing"))?;
        let path = shown["path"]
            .as_str()
            .ok_or_else(|| NativeReviewSessionError::new("focused file path is missing"))?;
        let cl = shown["cl"]
            .as_str()
            .ok_or_else(|| NativeReviewSessionError::new("focused file changelist is missing"))?;
        let source = shown["sourceId"]
            .as_str()
            .ok_or_else(|| NativeReviewSessionError::new("focused source is missing"))?;
        let hunk = target
            .hunk_id
            .as_deref()
            .map(|id| {
                shown["hunks"]
                    .as_array()
                    .and_then(|hunks| hunks.iter().find(|hunk| hunk["id"] == id))
                    .ok_or_else(|| {
                        NativeReviewSessionError::new("hunk is not in the exact current inventory")
                    })
            })
            .transpose()?;
        let mut anchor = json!({ "file": path });
        if let Some(id) = target.hunk_id.as_deref() {
            anchor["hunkId"] = json!(id);
        }
        if let Some(line) = target.line {
            anchor["line"] = json!(line);
        }
        match request.operation {
            NativeAgentOperation::Show => unreachable!("show returned above"),
            NativeAgentOperation::Note {
                body,
                thread,
                actor,
            } => {
                if let Some(thread_id) = thread.as_deref() {
                    let bound = self.bound.as_ref().ok_or_else(|| {
                        NativeReviewSessionError::new("focused native session is not bound")
                    })?;
                    let tasks = crate::task_journal::threads::list_review_tasks(
                        crate::task_journal::threads::ListReviewTasksInput {
                            workspace_dir: bound.workspace_dir.clone(),
                            session_id: bound.session_id.clone(),
                            state: None,
                        },
                    )
                    .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
                    if !tasks.iter().any(|task| {
                        task.task_id == thread_id
                            && task
                                .anchor
                                .as_ref()
                                .and_then(|anchor| anchor["file"].as_str())
                                == Some(path)
                    }) {
                        return Err(NativeReviewSessionError::new(
                            "guarded note thread belongs to a different file",
                        ));
                    }
                }
                let current = self.focused_file(&target.file, target.source_id.as_deref())?;
                if current["generation"] != shown["generation"] {
                    return Err(NativeReviewSessionError::new(
                        "native context snapshot changed before the journal write",
                    ));
                }
                let bound = self.bound.as_ref().ok_or_else(|| {
                    NativeReviewSessionError::new("focused native session is not bound")
                })?;
                let anchor = thread.is_none().then_some(anchor);
                let task = post_review_task(PostReviewTaskInput {
                    workspace_dir: bound.workspace_dir.clone(),
                    session_id: bound.session_id.clone(),
                    body,
                    task_id: thread,
                    actor,
                    anchor,
                    now: None,
                })
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
                Ok(
                    json!({ "op": "note", "sessionId": bound.session_id, "task": {
                        "threadId": task.task_id, "anchor": task.anchor, "messages": task.messages,
                        "status": task.status, "queue": task.queue,
                    }})
                    .to_string(),
                )
            }
            NativeAgentOperation::Navigate { command_id, actor } => {
                let current_source = self.bound_history_oid.as_deref().unwrap_or("workingSet");
                if source != current_source {
                    return Err(NativeReviewSessionError::new("select the advertised native source before navigating, then re-enumerate its generation"));
                }
                if let Some(hunk) = hunk {
                    let line = if hunk["newCount"].as_u64().unwrap_or_default() != 0 {
                        &hunk["newStart"]
                    } else {
                        &hunk["oldStart"]
                    };
                    anchor["line"] = line.clone();
                }
                let bound = self.bound.as_ref().ok_or_else(|| {
                    NativeReviewSessionError::new("focused native session is not bound")
                })?;
                let now = review_sessions::current_timestamp()
                    .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
                let command = json!({
                    "schemaVersion": 1, "type": "navigate", "id": command_id,
                    "status": "accepted", "ts": now, "actor": actor, "target": anchor,
                    "origin": {
                        "fileIdentity": { "path": path, "cl": cl },
                        "sourceIdentity": source_identity_value(&self.source_identity),
                        "bindingRevision": self.binding_revision,
                        "inventoryRevision": self.inventory_revision,
                        "snapshotGeneration": generation,
                        "sourceId": source,
                    },
                });
                let _writer = acquire_review_writer_guard(&bound.workspace_dir, &bound.session_id)
                    .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
                match review_sessions::read_review_session(&bound.workspace_dir, &bound.session_id)
                {
                    Ok(Some(snapshot)) if snapshot.dir == bound.session_dir => {}
                    Ok(Some(_)) => {
                        return Err(NativeReviewSessionError::new(
                            "native navigation session directory changed",
                        ))
                    }
                    Ok(None) => {
                        return Err(NativeReviewSessionError::new(
                            "native navigation session was disposed",
                        ))
                    }
                    Err(error) => return Err(NativeReviewSessionError::new(error.to_string())),
                }
                crate::sidecar::write_json_atomic(
                    &bound.session_dir.join("runtime").join("command.json"),
                    &command,
                )
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
                Ok(json!({
                    "op": "navigate", "status": "accepted", "commandId": command_id,
                    "sessionId": self.session_id, "target": anchor, "notifiedWorker": true,
                })
                .to_string())
            }
        }
    }

    pub fn review_context(
        &mut self,
        old_content: &str,
        new_content: &str,
        action: soda_ui_contract::NativeContextAction,
    ) -> Result<soda_ui_contract::NativeContextView, NativeReviewSessionError> {
        use crate::task_journal::threads::{
            list_review_tasks, post_review_task, ListReviewTasksInput, PostReviewTaskInput,
        };
        use soda_ui_contract::{NativeContextAction, NativeContextView};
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
            });
        }
        let bound = self.bound.as_ref().ok_or_else(|| {
            NativeReviewSessionError::new("soda: captured review has no live notes session.")
        })?;
        let list = || {
            list_review_tasks(ListReviewTasksInput {
                workspace_dir: bound.workspace_dir.clone(),
                session_id: bound.session_id.clone(),
                state: None,
            })
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))
        };
        let threads = list()?;
        let reply = match action {
            NativeContextAction::Blame { .. } => unreachable!("blame returned above"),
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
                let mut anchor = json!({ "file": file });
                if let Some(line) = line {
                    anchor["line"] = json!(line);
                }
                Some((body, None, Some(anchor)))
            }
            NativeContextAction::Reply { thread, body } => {
                if !threads.iter().any(|task| {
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
                Some((body, Some(thread), None))
            }
        };
        let mutated = reply.is_some();
        if let Some((body, task_id, anchor)) = reply {
            let fresh = self.fresh_context_body(&file, &cl)?;
            let current = crate::review_display::project_text_file(&fresh)
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
            if current.old.text() != old_content || current.new.text() != new_content {
                return Err(NativeReviewSessionError::new(
                    "soda: review context body changed before the journal write. Refresh and confirm the current file.",
                ));
            }
            post_review_task(PostReviewTaskInput {
                workspace_dir: bound.workspace_dir.clone(),
                session_id: bound.session_id.clone(),
                body,
                task_id,
                actor: Some("human".to_owned()),
                anchor,
                now: None,
            })
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        }
        let threads = if mutated {
            list().map_err(|error| {
                NativeReviewSessionError {
                    message: format!("soda: note applied, but transcript refresh failed: {error}. Do not post again."),
                    mutation_applied: true,
                }
            })?
        } else {
            threads
        };
        let mut text = format!("Review notes — {file} [{cl}]\r\n");
        let mut choices = Vec::new();
        for task in threads.iter().filter(|task| {
            task.anchor
                .as_ref()
                .and_then(|anchor| anchor["file"].as_str())
                == Some(file.as_str())
        }) {
            let label = format!("{} {:?} {:?}", task.task_id, task.status, task.queue);
            choices.push((task.task_id.clone(), label.clone()));
            text.push_str(&format!("\r\n{label}\r\n"));
            if let Some(anchor) = &task.anchor {
                text.push_str(&format!("Anchor: {anchor}\r\n"));
            }
            if let Some(actor) = &task.claimed_by {
                text.push_str(&format!("Claimed by: {actor}\r\n"));
            }
            if let Some(reason) = &task.last_reason {
                text.push_str(&format!("Reason: {reason}\r\n"));
            }
            for message in &task.messages {
                text.push_str(&format!("{}: {}\r\n", message.actor, message.body));
            }
            if task.status == crate::task_journal::events::ReviewTaskStatus::Resolved {
                if let Some(message) = &task.last_message {
                    text.push_str(&format!("Resolution: {message}\r\n"));
                }
            }
        }
        if choices.is_empty() {
            text.push_str("\r\nNo notes for this file. Enter a note and select Post note.");
        }
        Ok(NativeContextView {
            text,
            threads: choices,
        })
    }

    fn fresh_context_body(&self, file: &str, cl: &str) -> Result<Value, NativeReviewSessionError> {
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
        matches!(
            self.action_source,
            ReviewActiveSource::WorkingTree
                | ReviewActiveSource::PendingChangelist(_)
                | ReviewActiveSource::HistoryWorkingSet
        )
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
        let revision_bytes = serde_json::to_vec(&(&records, &manifest, &conflicts))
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
        Ok(NativeActionContext {
            revision,
            file: path.clone(),
            changelist: cl.clone(),
            old_content: body.old.text().to_owned(),
            new_content: body.new.text().to_owned(),
            changelist_files,
            merge_references,
            merge_chunks,
        })
    }

    pub fn apply_file_action(
        &mut self,
        expected: &NativeActionContext,
        action: NativeFileAction,
    ) -> NativeActionResult {
        let current = match self.inspect_file_actions() {
            Ok(current) => current,
            Err(error) => return NativeActionResult::Refused(error.to_string()),
        };
        if &current != expected {
            return NativeActionResult::Refused(
                "soda: native action target changed. Refresh and confirm the current target."
                    .to_owned(),
            );
        }
        let resolution = matches!(
            action,
            NativeFileAction::ResolveFile { .. } | NativeFileAction::ResolveChunk { .. }
        );
        if !current.merge_references.is_empty()
            && !resolution
            && action != NativeFileAction::Inspect
        {
            return NativeActionResult::Refused(
                "soda: a conflicted native file requires a merge resolution action.".to_owned(),
            );
        }
        let (payload, applied) = match action {
            NativeFileAction::Inspect => return NativeActionResult::Available(current),
            NativeFileAction::Assign { changelist } => (
                json!({ "action": "assign", "cl": changelist, "files": [current.file] }),
                format!("File assignment to [{changelist}] applied."),
            ),
            NativeFileAction::Revert => (
                json!({ "action": "revert", "files": [current.file] }),
                "File revert applied.".to_owned(),
            ),
            NativeFileAction::Chunk { changelist, line } => (
                json!({ "action": "chunk", "file": current.file, "cl": changelist, "line": line }),
                format!("Chunk assignment at worktree line {line} to [{changelist}] applied."),
            ),
            NativeFileAction::RevertChangelist => (
                json!({ "action": "revertCl", "cl": current.changelist }),
                format!("Changelist [{}] revert applied.", current.changelist),
            ),
            NativeFileAction::SubmitChangelist => (
                json!({ "action": "submitCl", "cl": current.changelist }),
                format!("Changelist [{}] submit applied.", current.changelist),
            ),
            NativeFileAction::ResolveFile { reference } => {
                if !current
                    .merge_references
                    .iter()
                    .any(|side| side.reference == reference)
                {
                    return NativeActionResult::Refused(
                        "soda: selected native merge reference is unavailable.".to_owned(),
                    );
                }
                (
                    json!({"action":"resolveTakeRef","path":current.file,"ref":reference}),
                    format!("File reference [{reference}] resolution applied."),
                )
            }
            NativeFileAction::ResolveChunk { reference, chunk } => {
                if !current.merge_chunks.iter().any(|entry| {
                    entry.id == chunk && entry.sides.iter().any(|side| side.reference == reference)
                }) {
                    return NativeActionResult::Refused(
                        "soda: selected native canonical chunk or reference is unavailable."
                            .to_owned(),
                    );
                }
                (
                    json!({"action":"resolveTakeChunk","path":current.file,"ref":reference,"chunk":chunk}),
                    format!("Chunk [{chunk}] reference [{reference}] resolution applied."),
                )
            }
        };
        let Some(options) = self.action_options.clone() else {
            return NativeActionResult::Refused(
                "soda: captured review source is read-only.".to_owned(),
            );
        };
        let app = crate::review_app::ReviewApp::new(
            options,
            ReviewActiveSource::PendingChangelist(current.changelist),
        );
        if let Err(error) = app.apply(&payload) {
            return NativeActionResult::Failed(error);
        }
        match self.refresh() {
            Ok(_) => NativeActionResult::Applied(applied),
            Err(error) => NativeActionResult::AppliedRefreshError(format!(
                "{applied} Review refresh failed: {error}"
            )),
        }
    }

    pub fn pending_visible_navigation(&self) -> Option<&(String, Option<u64>)> {
        self.pending_visible_navigation.as_ref()
    }

    pub fn pending_navigation_row(&self) -> Option<usize> {
        self.pending_hunk_row
            .as_ref()
            .filter(|(id, _)| {
                self.pending_visible_navigation
                    .as_ref()
                    .is_some_and(|(pending, _)| pending == id)
            })
            .map(|(_, row)| *row)
    }

    pub fn acknowledge_visible_navigation(
        &mut self,
        command_id: &str,
        applied: bool,
        error: Option<String>,
    ) -> Result<(), NativeReviewSessionError> {
        let Some(session_dir) = self.session_dir().map(PathBuf::from) else {
            return Ok(());
        };
        let timestamp = review_sessions::current_timestamp()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let status = if applied {
            ReviewNavigationAckStatus::Applied
        } else {
            ReviewNavigationAckStatus::Failed
        };
        if self
            .pending_visible_navigation
            .as_ref()
            .is_some_and(|(pending_id, _)| pending_id == command_id)
        {
            self.pending_visible_navigation = None;
        }
        let acknowledged =
            acknowledge_review_navigation(&session_dir, command_id, status, timestamp, error)
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        if acknowledged.is_none() {
            if session_dir.join("runtime").join("command.json").exists() {
                return Ok(());
            }
            return Err(NativeReviewSessionError::new(format!(
                "soda: live native vdiff could not persist navigation acknowledgement for {command_id}."
            )));
        }
        Ok(())
    }

    pub fn repo_root(&self) -> Option<&Path> {
        self.providers.as_ref().map(ReviewProviders::repo_root)
    }

    pub fn workspace_dir(&self) -> Option<&Path> {
        self.providers.as_ref().map(ReviewProviders::workspace_dir)
    }

    pub fn git_dirs(&self) -> Result<(PathBuf, PathBuf), NativeReviewSessionError> {
        self.providers
            .as_ref()
            .ok_or_else(|| {
                NativeReviewSessionError::new("soda: captured native vdiff has no live providers.")
            })?
            .git_dirs()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))
    }

    pub fn snapshot(&self) -> NativeReviewSnapshot {
        NativeReviewSnapshot {
            generation: self.generation,
            binding_revision: self.binding_revision,
            inventory_revision: self.inventory_revision,
            live: self.live.snapshot(),
            session_id: self.session_id.clone(),
            capabilities: advertised_capabilities(self),
            files: self.files.clone(),
            sources: self.sources.clone(),
            selected: self.selected.clone(),
            loading: self.loading,
            error: self.error.clone(),
            bound_history_oid: self.bound_history_oid.clone(),
            source_identity: self.source_identity.clone(),
            pending_history_oid: self.pending_history_oid.clone(),
            history_selector: self.history_selector,
        }
    }

    pub fn refresh_history_catalogue(&mut self) -> Result<bool, NativeReviewSessionError> {
        if !self.history_selector {
            return Ok(false);
        }
        let providers = self.providers.as_ref().ok_or_else(|| {
            NativeReviewSessionError::new("captured native vdiff has no history catalogue")
        })?;
        let sources = providers
            .get_sources()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
            .unwrap_or_default();
        if sources == self.sources {
            return Ok(false);
        }
        self.sources = sources;
        Ok(true)
    }

    pub fn hydrate_selected(
        &self,
        generation: u64,
    ) -> Result<Option<Value>, NativeReviewSessionError> {
        if generation != self.generation {
            return Ok(None);
        }
        let Some((path, cl)) = self.selected.as_ref() else {
            return Ok(None);
        };
        self.read_file_body(path, cl)
    }

    fn read_file_body(
        &self,
        path: &str,
        cl: &str,
    ) -> Result<Option<Value>, NativeReviewSessionError> {
        let Some(providers) = self.providers.as_ref() else {
            return Ok(None);
        };
        if self.bound_history_oid.as_deref() == Some(cl) {
            if let Some((oid, accepted_path, body)) = self.accepted_selected_body.as_ref() {
                if oid == cl && accepted_path == path {
                    return Ok(Some(Value::Object(body.clone())));
                }
            }
            let records = providers
                .native_history_load(cl, Some(path), false)
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
            if let Some(mut record) = records.into_iter().find(|record| {
                record.get("kind") == Some(&Value::String("file".to_owned()))
                    && record.get("path").and_then(Value::as_str) == Some(path)
            }) {
                fill_missing_history_text(&mut record);
                return Ok(Some(Value::Object(record)));
            }
            return Ok(file_record(&self.records, path, cl)
                .cloned()
                .map(Value::Object));
        }
        if self.bound_history_oid.is_none() && self.source_identity == SourceIdentity::WorkingSet {
            if let Some((accepted_cl, accepted_path, body)) = self.accepted_selected_body.as_ref() {
                if accepted_cl == cl && accepted_path == path {
                    return Ok(Some(Value::Object(body.clone())));
                }
            }
        }
        if let Some(records) = providers
            .get_file(path, cl)
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
        {
            if let Some(record) = records
                .into_iter()
                .find(|record| record.get("kind") == Some(&Value::String("file".to_owned())))
            {
                return Ok(Some(Value::Object(record)));
            }
        }
        Ok(file_record(&self.records, path, cl)
            .cloned()
            .map(Value::Object))
    }

    pub fn select_file(&mut self, path: &str, cl: Option<&str>) -> bool {
        let selected = self
            .files
            .iter()
            .find(|file| file.path == path && cl.is_none_or(|changelist| file.cl == changelist));
        if let Some(file) = selected {
            self.selected = Some((file.path.clone(), file.cl.clone()));
            true
        } else {
            false
        }
    }

    pub fn select_history_source(&mut self, oid: &str) -> Result<(), NativeReviewSessionError> {
        self.request_history_source(oid)?;
        self.authorize_pending_history_source()
    }

    pub fn request_history_source(&mut self, oid: &str) -> Result<(), NativeReviewSessionError> {
        self.advertised_history_oid(oid)?;
        self.advance_source_request()?;
        self.pending_history_oid = Some(oid.to_owned());
        self.prepared_restore = None;
        self.prepared_refresh = None;
        Ok(())
    }

    pub fn request_working_set_source(&mut self) -> Result<(), NativeReviewSessionError> {
        self.advance_source_request()
    }

    fn advance_source_request(&mut self) -> Result<(), NativeReviewSessionError> {
        self.source_request_revision = self
            .source_request_revision
            .checked_add(1)
            .ok_or_else(|| NativeReviewSessionError::new("source request revision exhausted"))?;
        Ok(())
    }

    pub fn source_owner_matches(
        &self,
        identity: &SourceIdentity,
        binding_revision: u64,
        inventory_revision: u64,
    ) -> bool {
        *identity != SourceIdentity::Unspecified
            && identity == &self.source_identity
            && binding_revision == self.binding_revision
            && inventory_revision == self.inventory_revision
    }

    pub fn prepared_history_oid(&self) -> Option<&str> {
        self.prepared_history
            .as_ref()
            .map(|prepared| prepared.oid.as_str())
    }

    pub fn select_source_file(
        &mut self,
        source_id: Option<&str>,
        path: &str,
        cl: Option<&str>,
        generation: u64,
    ) -> Result<(), NativeReviewSessionError> {
        let identity = source_id
            .map(|oid| SourceIdentity::History {
                oid: oid.to_owned(),
            })
            .unwrap_or(SourceIdentity::Unspecified);
        let binding_revision = self.binding_revision;
        let inventory_revision = self.inventory_revision;
        self.select_source_file_with_identity(
            identity,
            path,
            cl,
            binding_revision,
            inventory_revision,
            generation,
        )?;
        Ok(())
    }

    pub fn select_source_file_with_identity(
        &mut self,
        source_identity: SourceIdentity,
        path: &str,
        cl: Option<&str>,
        binding_revision: u64,
        inventory_revision: u64,
        generation: u64,
    ) -> Result<SourceSelectionOutcome, NativeReviewSessionError> {
        if generation == 0 {
            return Err(NativeReviewSessionError::new(
                "live viewer requires a generation-bound snapshot",
            ));
        }
        if source_identity == SourceIdentity::Unspecified
            || source_identity != self.source_identity
            || binding_revision != self.binding_revision
            || inventory_revision != self.inventory_revision
            || generation < self.generation
        {
            return Ok(SourceSelectionOutcome::Superseded);
        }
        if !self.select_file(path, cl) {
            return Err(NativeReviewSessionError::new(format!(
                "soda: native vdiff has no open file '{path}'."
            )));
        }
        self.generation = generation;
        self.prepared_history = None;
        self.prepared_restore = None;
        self.prepared_refresh = None;
        Ok(SourceSelectionOutcome::Applied)
    }

    pub fn prepare_pending_history_source(&mut self) -> Result<(), NativeReviewSessionError> {
        if self.prepared_history.as_ref().is_some_and(|prepared| {
            Some(prepared.oid.as_str()) != self.pending_history_oid.as_deref()
                || prepared.binding_revision != self.binding_revision
                || prepared.inventory_revision != self.inventory_revision
        }) {
            self.prepared_history = None;
        }
        if self.prepared_history.is_some() {
            return Ok(());
        }
        let Some(oid) = self.pending_history_oid.clone() else {
            return Ok(());
        };
        let prepared = (|| {
            let providers = self.providers.as_ref().ok_or_else(|| {
                NativeReviewSessionError::new("soda: captured native vdiff has no live providers.")
            })?;
            let records = load_history_records(providers, &oid)?;
            let (selected_path, selected_body) = prepare_history_selected_body(
                providers,
                &oid,
                &records,
                self.selected.as_ref().map(|(path, _)| path.as_str()),
            )?;
            Ok::<_, NativeReviewSessionError>(PreparedHistory {
                oid: oid.clone(),
                records,
                selected_path,
                selected_body,
                binding_revision: self.binding_revision,
                inventory_revision: self.inventory_revision,
            })
        })();
        match prepared {
            Ok(prepared) => {
                self.prepared_history = Some(prepared);
                self.prepared_restore = None;
                self.prepared_refresh = None;
            }
            Err(error) => {
                self.error = Some(error.to_string());
                self.pending_history_oid = None;
                self.loading = false;
                return Err(error);
            }
        }
        Ok(())
    }

    pub fn commit_prepared_history_source(&mut self) -> Result<(), NativeReviewSessionError> {
        let Some(prepared) = self.prepared_history.take() else {
            return Ok(());
        };
        if prepared.binding_revision != self.binding_revision
            || prepared.inventory_revision != self.inventory_revision
        {
            self.prepared_history = Some(prepared);
            return Err(NativeReviewSessionError::new(
                "soda: native vdiff history candidate was superseded before commit.",
            ));
        }
        let next_generation = self.generation.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer requires a generation-bound snapshot")
        })?;
        let next_binding_revision = self.binding_revision.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer source binding revision exhausted")
        })?;
        let next_inventory_revision = self.inventory_revision.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer inventory revision exhausted")
        })?;
        let timestamp = match review_sessions::current_timestamp() {
            Ok(timestamp) => timestamp,
            Err(error) => {
                self.prepared_history = Some(prepared);
                return Err(NativeReviewSessionError::new(error.to_string()));
            }
        };
        if let Some(bound) = self.bound.as_ref() {
            if let Err(error) = publish_native_canonical(
                bound,
                &prepared.records,
                Some(timestamp),
                &SourceIdentity::History {
                    oid: prepared.oid.clone(),
                },
                next_binding_revision,
                next_inventory_revision,
            ) {
                self.prepared_history = Some(prepared);
                return Err(error);
            }
        }
        self.generation = next_generation;
        self.binding_revision = next_binding_revision;
        self.inventory_revision = next_inventory_revision;
        self.accepted_selected_body = Some((
            prepared.oid.clone(),
            prepared.selected_path.clone(),
            prepared.selected_body.clone(),
        ));
        self.selected = (!prepared.selected_path.is_empty())
            .then(|| (prepared.selected_path.clone(), prepared.oid.clone()));
        self.adopt_bound_history_state(&prepared.oid, prepared.records);
        self.source_identity = SourceIdentity::History {
            oid: prepared.oid.clone(),
        };
        if self.pending_history_oid.as_deref() == Some(prepared.oid.as_str()) {
            self.pending_history_oid = None;
        }
        self.prepared_restore = None;
        self.prepared_refresh = None;
        self.loading = false;
        self.error = None;
        Ok(())
    }

    pub fn authorize_pending_history_source(&mut self) -> Result<(), NativeReviewSessionError> {
        self.prepare_pending_history_source()?;
        self.commit_prepared_history_source()
    }

    pub fn restore_history_working_set(&mut self) -> Result<(), NativeReviewSessionError> {
        self.prepare_restore_working_set()?;
        self.commit_prepared_working_set()
    }

    pub fn prepare_restore_working_set(&mut self) -> Result<(), NativeReviewSessionError> {
        let Some(providers) = self.providers.as_ref() else {
            return Err(NativeReviewSessionError::new(
                "soda: captured native vdiff has no live providers.",
            ));
        };
        let records = load_manifest(providers)?;
        let selected_body = prepare_working_set_selected_body(
            providers,
            &records,
            self.selected
                .as_ref()
                .map(|(path, cl)| (path.as_str(), cl.as_str())),
        )?;
        self.prepared_restore = Some(PreparedWorkingSet {
            records,
            selected_body,
            binding_revision: self.binding_revision,
            inventory_revision: self.inventory_revision,
        });
        self.prepared_history = None;
        self.prepared_refresh = None;
        Ok(())
    }

    pub fn commit_prepared_working_set(&mut self) -> Result<(), NativeReviewSessionError> {
        let Some(prepared) = self.prepared_restore.take() else {
            return Ok(());
        };
        if prepared.binding_revision != self.binding_revision
            || prepared.inventory_revision != self.inventory_revision
        {
            self.prepared_restore = Some(prepared);
            return Err(NativeReviewSessionError::new(
                "soda: native vdiff working-set candidate was superseded before commit.",
            ));
        }
        let next_generation = self.generation.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer requires a generation-bound snapshot")
        })?;
        let next_binding_revision = self.binding_revision.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer source binding revision exhausted")
        })?;
        let next_inventory_revision = self.inventory_revision.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer inventory revision exhausted")
        })?;
        let now = review_sessions::current_timestamp()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        if let Some(bound) = &self.bound {
            publish_native_canonical(
                bound,
                &prepared.records,
                Some(now),
                &SourceIdentity::WorkingSet,
                next_binding_revision,
                next_inventory_revision,
            )?;
        }
        self.generation = next_generation;
        self.binding_revision = next_binding_revision;
        self.inventory_revision = next_inventory_revision;
        self.pending_history_oid = None;
        self.prepared_history = None;
        self.prepared_refresh = None;
        self.bound_history_oid = None;
        self.source_identity = SourceIdentity::WorkingSet;
        self.records = prepared.records;
        self.files = inventory_files(&self.records);
        self.install_selected_body(typed_selected_body(prepared.selected_body));
        self.loading = false;
        self.error = None;
        Ok(())
    }

    fn advertised_history_oid(&self, oid: &str) -> Result<(), NativeReviewSessionError> {
        let Some(providers) = self.providers.as_ref() else {
            return Err(NativeReviewSessionError::new(
                "soda: captured native vdiff has no live providers.",
            ));
        };
        let sources = providers
            .get_sources()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
            .unwrap_or_default();
        if sources.iter().any(|source| source.id == oid) {
            Ok(())
        } else {
            Err(NativeReviewSessionError::new(format!(
                "soda: native vdiff has no advertised history source '{oid}'."
            )))
        }
    }

    pub fn select_generation(
        &mut self,
        path: &str,
        cl: Option<&str>,
        generation: u64,
    ) -> Result<(), NativeReviewSessionError> {
        if generation == 0 {
            return Err(NativeReviewSessionError::new(
                "live viewer requires a generation-bound snapshot",
            ));
        }
        if generation < self.generation {
            return Ok(());
        }
        if !self.select_file(path, cl) {
            return Err(NativeReviewSessionError::new(format!(
                "soda: native vdiff has no open file '{path}'."
            )));
        }
        self.generation = generation;
        self.prepared_history = None;
        self.prepared_restore = None;
        self.prepared_refresh = None;
        Ok(())
    }

    pub fn apply_pending_navigation(
        &mut self,
    ) -> Result<Option<NativeReviewSnapshot>, NativeReviewSessionError> {
        let Some(session_dir) = self.session_dir().map(PathBuf::from) else {
            return Ok(None);
        };
        let Some(pending) = read_pending_navigation(&session_dir)? else {
            return Ok(None);
        };
        if let PendingNavigation::Valid { command_id, .. } = &pending {
            if self
                .pending_visible_navigation
                .as_ref()
                .is_some_and(|(id, _)| id == command_id)
            {
                return Ok(None);
            }
        }
        self.generation += 1;
        let timestamp = review_sessions::current_timestamp()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        match pending {
            PendingNavigation::Valid {
                command_id,
                target,
                origin,
            } => {
                if origin
                    .as_ref()
                    .is_some_and(|origin| !self.navigation_origin_matches(origin, &target.file))
                {
                    let error = "soda: native vdiff navigation was superseded by a later source."
                        .to_owned();
                    self.error = Some(error.clone());
                    self.pending_visible_navigation = None;
                    acknowledge_review_navigation(
                        &session_dir,
                        &command_id,
                        ReviewNavigationAckStatus::Failed,
                        timestamp,
                        Some(error),
                    )
                    .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
                    return Ok(Some(self.snapshot()));
                }
                let changelist = origin
                    .as_ref()
                    .map(|origin| origin.file_identity.1.as_str());
                if self.select_file(&target.file, changelist) {
                    if target.hunk_id.is_some()
                        || origin
                            .as_ref()
                            .is_some_and(|origin| origin.snapshot_generation.is_some())
                    {
                        let validation = (|| -> Result<Option<usize>, NativeReviewSessionError> {
                            let origin = origin.as_ref().ok_or_else(|| {
                                NativeReviewSessionError::new(
                                    "canonical hunk navigation requires a guarded source origin",
                                )
                            })?;
                            let generation =
                                origin.snapshot_generation.as_deref().ok_or_else(|| {
                                    NativeReviewSessionError::new(
                                        "canonical hunk navigation requires -g from focused show",
                                    )
                                })?;
                            let file_id = format!("{}\n{}", origin.file_identity.1, target.file);
                            let shown = self.focused_file(&file_id, origin.source_id.as_deref())?;
                            if shown["generation"].as_str() != Some(generation) {
                                return Err(NativeReviewSessionError::new(
                                    "native hunk snapshot changed before application",
                                ));
                            }
                            let Some(hunk) = target.hunk_id.as_deref() else {
                                return Ok(None);
                            };
                            let ordinal = shown["hunks"]
                                .as_array()
                                .and_then(|hunks| {
                                    hunks.iter().position(|entry| entry["id"] == hunk)
                                })
                                .ok_or_else(|| {
                                    NativeReviewSessionError::new(
                                        "hunk is not in the exact current inventory",
                                    )
                                })?;
                            let record =
                                self.hydrate_selected(self.generation)?.ok_or_else(|| {
                                    NativeReviewSessionError::new("native hunk body is unavailable")
                                })?;
                            let projected = crate::review_display::project_text_file(&record)
                                .map_err(|error| {
                                    NativeReviewSessionError::new(error.to_string())
                                })?;
                            let digest = crate::review_hunks::diff_digest(&projected);
                            if shown["diffDigest"].as_str() != Some(digest.as_str()) {
                                return Err(NativeReviewSessionError::new(
                                    "native displayed hunk body changed. Refresh and re-enumerate.",
                                ));
                            }
                            let row = projected.change_rows().nth(ordinal);
                            row.map(Some).ok_or_else(|| {
                                NativeReviewSessionError::new(
                                    "canonical hunk has no exact native display row",
                                )
                            })
                        })();
                        match validation {
                            Ok(Some(row)) => {
                                self.pending_hunk_row = Some((command_id.clone(), row))
                            }
                            Ok(None) => {}
                            Err(error) => {
                                self.error = Some(error.to_string());
                                self.pending_visible_navigation = None;
                                acknowledge_review_navigation(
                                    &session_dir,
                                    &command_id,
                                    ReviewNavigationAckStatus::Failed,
                                    timestamp,
                                    Some(error.to_string()),
                                )
                                .map_err(|error| {
                                    NativeReviewSessionError::new(error.to_string())
                                })?;
                                return Ok(Some(self.snapshot()));
                            }
                        }
                    }
                    self.pending_visible_navigation = Some((command_id, target.line));
                    Ok(Some(self.snapshot()))
                } else {
                    let error = format!("soda: native vdiff has no open file '{}'.", target.file);
                    self.error = Some(error.clone());
                    self.pending_visible_navigation = None;
                    acknowledge_review_navigation(
                        &session_dir,
                        &command_id,
                        ReviewNavigationAckStatus::Failed,
                        timestamp,
                        Some(error),
                    )
                    .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
                    Ok(Some(self.snapshot()))
                }
            }
            PendingNavigation::Invalid { command_id, error } => {
                self.error = Some(error.clone());
                self.pending_visible_navigation = None;
                acknowledge_review_navigation(
                    &session_dir,
                    &command_id,
                    ReviewNavigationAckStatus::Failed,
                    timestamp,
                    Some(error),
                )
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
                Ok(Some(self.snapshot()))
            }
        }
    }

    fn navigation_origin_matches(&self, origin: &NavigationOrigin, target_path: &str) -> bool {
        if origin.file_identity.0 != target_path
            || origin.binding_revision != self.binding_revision
            || origin.inventory_revision != self.inventory_revision
            || !self.files.iter().any(|file| {
                file.path == origin.file_identity.0 && file.cl == origin.file_identity.1
            })
        {
            return false;
        }
        match (&origin.source_identity, &self.source_identity) {
            (SourceIdentity::WorkingSet, SourceIdentity::WorkingSet) => true,
            (
                SourceIdentity::History { oid: origin_oid },
                SourceIdentity::History { oid: current_oid },
            ) => origin_oid == current_oid,
            _ => false,
        }
    }

    pub fn refresh(&mut self) -> Result<NativeReviewSnapshot, NativeReviewSessionError> {
        self.prepare_refresh()?;
        self.commit_prepared_refresh()?;
        Ok(self.snapshot())
    }

    pub fn prepare_refresh(&mut self) -> Result<(), NativeReviewSessionError> {
        let Some(providers) = self.providers.as_ref() else {
            return Err(NativeReviewSessionError::new(
                "soda: captured native vdiff has no live providers.",
            ));
        };
        self.live.begin_refresh();
        self.loading = true;
        self.error = None;
        let prepared = (|| {
            let history_oid = self.bound_history_oid.clone();
            let records = match history_oid.as_deref() {
                Some(oid) => load_history_records(providers, oid)?,
                None => load_manifest(providers)?,
            };
            let sources = providers
                .get_sources()
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
                .unwrap_or_default();
            let selected_body = if let Some(oid) = history_oid.as_deref() {
                let (path, body) = prepare_history_selected_body(
                    providers,
                    oid,
                    &records,
                    self.selected.as_ref().map(|(path, _)| path.as_str()),
                )?;
                Some((path, oid.to_owned(), body))
            } else {
                prepare_working_set_selected_body(
                    providers,
                    &records,
                    self.selected
                        .as_ref()
                        .map(|(path, cl)| (path.as_str(), cl.as_str())),
                )?
            };
            Ok::<_, NativeReviewSessionError>(PreparedRefresh {
                history_oid,
                records,
                sources,
                selected_body,
                binding_revision: self.binding_revision,
                inventory_revision: self.inventory_revision,
            })
        })();
        match prepared {
            Ok(prepared) => {
                self.prepared_refresh = Some(prepared);
                self.prepared_history = None;
                self.prepared_restore = None;
                Ok(())
            }
            Err(error) => {
                self.loading = false;
                self.error = Some(error.to_string());
                self.live.end_refresh_error(error.to_string());
                Err(error)
            }
        }
    }

    pub fn commit_prepared_refresh(&mut self) -> Result<(), NativeReviewSessionError> {
        let Some(prepared) = self.prepared_refresh.take() else {
            return Ok(());
        };
        if prepared.binding_revision != self.binding_revision
            || prepared.inventory_revision != self.inventory_revision
        {
            self.prepared_refresh = Some(prepared);
            return Err(NativeReviewSessionError::new(
                "soda: native vdiff refresh candidate was superseded before commit.",
            ));
        }
        let selected_body = prepared
            .selected_body
            .as_ref()
            .map(|(path, cl, body)| (cl.clone(), path.clone(), body.clone()));
        // Journal and directory notifications can request a refresh without
        // changing any source bytes. Preserve the exact owner in that case.
        if self.bound_history_oid.is_none()
            && prepared.history_oid == self.bound_history_oid
            && prepared.records == self.records
            && prepared.sources == self.sources
            && selected_body == self.accepted_selected_body
            && self.error.is_none()
        {
            self.loading = false;
            self.live.end_refresh_ok(unix_millis()?);
            return Ok(());
        }
        let next_generation = self.generation.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer requires a generation-bound snapshot")
        })?;
        let next_inventory_revision = self.inventory_revision.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer inventory revision exhausted")
        })?;
        let timestamp = review_sessions::current_timestamp()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        let refreshed_at = unix_millis()?;
        let next_identity = match prepared.history_oid.as_ref() {
            Some(oid) => SourceIdentity::History { oid: oid.clone() },
            None => SourceIdentity::WorkingSet,
        };
        if let Some(bound) = &self.bound {
            publish_native_canonical(
                bound,
                &prepared.records,
                Some(timestamp),
                &next_identity,
                self.binding_revision,
                next_inventory_revision,
            )?;
        }
        self.generation = next_generation;
        self.inventory_revision = next_inventory_revision;
        if let Some(oid) = prepared.history_oid.as_deref() {
            if let Some((path, _cl, body)) = prepared.selected_body {
                self.accepted_selected_body = Some((oid.to_owned(), path.clone(), body));
                self.selected = (!path.is_empty()).then(|| (path, oid.to_owned()));
            } else {
                self.accepted_selected_body = None;
            }
            self.adopt_bound_history_state(oid, prepared.records);
            self.source_identity = SourceIdentity::History {
                oid: oid.to_owned(),
            };
        } else {
            self.records = prepared.records;
            self.files = inventory_files(&self.records);
            self.install_selected_body(typed_selected_body(prepared.selected_body));
        }
        self.sources = prepared.sources;
        self.loading = false;
        self.error = None;
        self.live.end_refresh_ok(refreshed_at);
        self.prepared_history = None;
        self.prepared_restore = None;
        Ok(())
    }

    pub fn close(mut self) -> Result<(), NativeReviewSessionError> {
        self.dispose()
    }

    fn dispose(&mut self) -> Result<(), NativeReviewSessionError> {
        review_sessions::try_dispose_bound_review_session(self.bound.as_ref())
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        self.bound = None;
        Ok(())
    }

    fn install_selected_body(&mut self, selected_body: Option<(String, String, VdiffRecord)>) {
        if let Some((path, cl, body)) = selected_body {
            if self
                .files
                .iter()
                .any(|file| file.path == path && file.cl == cl)
            {
                self.selected = Some((path.clone(), cl.clone()));
                self.accepted_selected_body = Some((cl, path, body));
                return;
            }
        }
        self.selected = self
            .selected
            .as_ref()
            .and_then(|selected| {
                self.files
                    .iter()
                    .any(|file| file.path == selected.0 && file.cl == selected.1)
                    .then(|| selected.clone())
            })
            .or_else(|| {
                self.files
                    .first()
                    .map(|file| (file.path.clone(), file.cl.clone()))
            });
        self.accepted_selected_body = None;
    }

    fn adopt_bound_history_state(&mut self, oid: &str, records: Vec<VdiffRecord>) {
        self.records = records;
        self.files = inventory_files(&self.records);
        self.selected = self
            .selected
            .as_ref()
            .and_then(|(path, _)| {
                self.files
                    .iter()
                    .any(|file| file.path == *path && file.cl == oid)
                    .then(|| (path.clone(), oid.to_owned()))
            })
            .or_else(|| {
                self.files
                    .first()
                    .map(|file| (file.path.clone(), file.cl.clone()))
            });
        self.bound_history_oid = Some(oid.to_owned());
    }
}

impl Drop for NativeReviewSession {
    fn drop(&mut self) {
        match self.dispose() {
            Ok(()) => {}
            Err(_error) => {}
        }
    }
}

fn advertised_capabilities(session: &NativeReviewSession) -> Vec<String> {
    let pending = session
        .session_dir()
        .and_then(|dir| read_pending_navigation(dir).ok().flatten());
    if pending.is_some() {
        session
            .capabilities
            .iter()
            .filter(|capability| capability.as_str() != "navigate")
            .cloned()
            .collect()
    } else {
        session.capabilities.clone()
    }
}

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

fn source_identity_value(identity: &SourceIdentity) -> Value {
    match identity {
        SourceIdentity::History { oid } => json!({ "kind": "history", "oid": oid }),
        _ => json!({ "kind": "workingSet" }),
    }
}

fn publish_native_canonical(
    bound: &BoundReviewSession,
    records: &[VdiffRecord],
    generated_at: Option<String>,
    source_identity: &SourceIdentity,
    binding_revision: u64,
    inventory_revision: u64,
) -> Result<(), NativeReviewSessionError> {
    let record_values = typed_records_to_values(records);
    let mut structure = review_sessions::build_review_session_structure(
        bound.session_id.clone(),
        &record_values,
        generated_at,
    )
    .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
    structure.source_identity = Some(source_identity_value(source_identity));
    structure.binding_revision = Some(binding_revision);
    structure.inventory_revision = Some(inventory_revision);
    review_sessions::write_review_session_structure(
        &bound.workspace_dir,
        &bound.session_id,
        &structure,
    )
    .map_err(|error| NativeReviewSessionError::new(error.to_string()))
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

enum PendingNavigation {
    Valid {
        command_id: String,
        target: ReviewNavigationTarget,
        origin: Option<NavigationOrigin>,
    },
    Invalid {
        command_id: String,
        error: String,
    },
}

struct NavigationOrigin {
    file_identity: (String, String),
    source_identity: SourceIdentity,
    binding_revision: u64,
    inventory_revision: u64,
    snapshot_generation: Option<String>,
    source_id: Option<String>,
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

fn read_pending_navigation(
    session_dir: &Path,
) -> Result<Option<PendingNavigation>, NativeReviewSessionError> {
    let path = session_dir.join("runtime").join("command.json");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(NativeReviewSessionError::new(format!(
                "soda: cannot read native navigation at {}: {error}",
                path.display()
            )))
        }
    };
    let command: Value = serde_json::from_str(&text).map_err(|error| {
        NativeReviewSessionError::new(format!(
            "soda: invalid native navigation at {}: {error}",
            path.display()
        ))
    })?;
    if !matches!(
        command.get("status").and_then(Value::as_str),
        Some("pending" | "accepted")
    ) {
        return Ok(None);
    }
    let command_id = command
        .get("id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            NativeReviewSessionError::new(format!(
                "soda: pending native navigation has no command id at {}",
                path.display()
            ))
        })?
        .to_owned();
    if command.get("schemaVersion").and_then(Value::as_u64) != Some(1)
        || command.get("type").and_then(Value::as_str) != Some("navigate")
    {
        return Ok(Some(PendingNavigation::Invalid {
            command_id,
            error: format!(
                "soda: invalid pending native navigation at {}",
                path.display()
            ),
        }));
    }
    let Some(target_value) = command.get("target").cloned() else {
        return Ok(Some(PendingNavigation::Invalid {
            command_id,
            error: "navigation command target is required".to_owned(),
        }));
    };
    match serde_json::from_value::<ReviewNavigationTarget>(target_value) {
        Ok(target) => match read_navigation_origin(command.get("origin")) {
            Ok(origin) => Ok(Some(PendingNavigation::Valid {
                command_id,
                target,
                origin,
            })),
            Err(error) => Ok(Some(PendingNavigation::Invalid { command_id, error })),
        },
        Err(error) => Ok(Some(PendingNavigation::Invalid {
            command_id,
            error: format!("invalid navigation command target: {error}"),
        })),
    }
}

fn read_navigation_origin(value: Option<&Value>) -> Result<Option<NavigationOrigin>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let file_identity = value
        .get("fileIdentity")
        .and_then(Value::as_object)
        .ok_or_else(|| "navigation origin fileIdentity is required".to_owned())?;
    let path = file_identity
        .get("path")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "navigation origin fileIdentity path is required".to_owned())?;
    let cl = file_identity
        .get("cl")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "navigation origin fileIdentity cl is required".to_owned())?;
    let source_identity = value
        .get("sourceIdentity")
        .and_then(Value::as_object)
        .ok_or_else(|| "navigation origin sourceIdentity is required".to_owned())?;
    let source_identity = match source_identity.get("kind").and_then(Value::as_str) {
        Some("workingSet") => SourceIdentity::WorkingSet,
        Some("history") => {
            let oid = source_identity
                .get("oid")
                .and_then(Value::as_str)
                .filter(|oid| !oid.is_empty())
                .ok_or_else(|| "navigation origin history oid is required".to_owned())?;
            if oid != cl {
                return Err(
                    "navigation origin history oid does not match fileIdentity cl".to_owned(),
                );
            }
            SourceIdentity::History {
                oid: oid.to_owned(),
            }
        }
        _ => return Err("navigation origin sourceIdentity kind is invalid".to_owned()),
    };
    let binding_revision = value
        .get("bindingRevision")
        .and_then(Value::as_u64)
        .ok_or_else(|| "navigation origin bindingRevision is required".to_owned())?;
    let inventory_revision = value
        .get("inventoryRevision")
        .and_then(Value::as_u64)
        .ok_or_else(|| "navigation origin inventoryRevision is required".to_owned())?;
    Ok(Some(NavigationOrigin {
        file_identity: (path.to_owned(), cl.to_owned()),
        source_identity,
        binding_revision,
        inventory_revision,
        snapshot_generation: value
            .get("snapshotGeneration")
            .and_then(Value::as_str)
            .map(str::to_owned),
        source_id: value
            .get("sourceId")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }))
}
