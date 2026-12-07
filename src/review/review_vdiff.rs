use std::fmt;
use std::path::Path;
#[cfg(windows)]
use std::{
    collections::VecDeque,
    fs,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

use serde_json::Value;

use crate::review_captured::{resolve_offline_review_source, ReviewCapturedError};
#[cfg(windows)]
use crate::review_display::project_captured_file;
#[cfg(windows)]
use crate::review_native_session::{NativeReviewSession, SourceIdentity as NativeSourceIdentity};
#[cfg(windows)]
use soda_ui_contract::TextFile;
#[cfg(windows)]
use soda_ui_contract::ViewerAdopt;
#[cfg(windows)]
use soda_windows::{
    SourceIdentity as WindowsSourceIdentity, SourceLiveCommand, SourceRuntime, SourceViewerAdopt,
};

#[cfg(windows)]
type NativeLiveInventory = (Vec<TextFile>, usize, Vec<(String, String)>);

#[derive(Debug)]
pub enum ReviewVdiffError {
    Invalid(String),
    Captured(ReviewCapturedError),
}

impl fmt::Display for ReviewVdiffError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::Captured(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ReviewVdiffError {}

const STATIC_EXPORT_REMOVED_ERROR: &str = "soda: vdiff -o static HTML export has been removed. Remove -o <file> to open the viewer; captured JSON (-p/-i) and DPK inputs remain supported. Use sd diff for JSON capture.";

pub fn is_static_export_request(args: &[String]) -> bool {
    args.iter()
        .take_while(|argument| argument.as_str() != "--")
        .any(|argument| argument == "-o")
}

pub fn native_requires_windows(_context: &str) -> bool {
    cfg!(target_os = "windows")
}

#[cfg(windows)]
fn windows_source_identity(identity: &WindowsSourceIdentity) -> NativeSourceIdentity {
    match identity {
        WindowsSourceIdentity::WorkingSet => NativeSourceIdentity::WorkingSet,
        WindowsSourceIdentity::History { oid } => {
            NativeSourceIdentity::History { oid: oid.clone() }
        }
        WindowsSourceIdentity::Unspecified => NativeSourceIdentity::Unspecified,
    }
}

#[cfg(windows)]
fn native_source_identity(identity: &NativeSourceIdentity) -> WindowsSourceIdentity {
    match identity {
        NativeSourceIdentity::WorkingSet => WindowsSourceIdentity::WorkingSet,
        NativeSourceIdentity::History { oid } => {
            WindowsSourceIdentity::History { oid: oid.clone() }
        }
        NativeSourceIdentity::Unspecified => WindowsSourceIdentity::Unspecified,
    }
}

#[cfg(windows)]
fn native_captured_files(records: &[serde_json::Value]) -> Vec<TextFile> {
    records
        .iter()
        .filter(|record| {
            matches!(
                record.get("kind").and_then(Value::as_str),
                Some("file") | Some("merge")
            )
        })
        .filter_map(|record| project_captured_file(record).ok())
        .collect()
}

#[cfg(windows)]
fn native_live_files(session: &mut NativeReviewSession) -> Result<NativeLiveInventory, String> {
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
            Some(record) => project_captured_file(&record)
                .or_else(|_| {
                    project_captured_file(&serde_json::json!({
                        "kind": "file",
                        "path": file.path,
                        "action": file.action,
                    }))
                })
                .map_err(|error| error.to_string())?,
            None => project_captured_file(&serde_json::json!({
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

#[cfg(windows)]
fn selected_working_file_changed(
    session: &NativeReviewSession,
    watch_root: &Path,
    event: &crate::review_live_watch::ReviewWatchEvent,
) -> bool {
    let snapshot = session.snapshot();
    if snapshot.source_identity != NativeSourceIdentity::WorkingSet {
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

#[cfg(windows)]
fn pending_metadata_changed(
    session: &NativeReviewSession,
    event: &crate::review_live_watch::ReviewWatchEvent,
) -> bool {
    if session.snapshot().source_identity != NativeSourceIdentity::WorkingSet {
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

#[cfg(windows)]
fn live_watch_refresh_required(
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

#[cfg(windows)]
fn native_source_adopt(session: &mut NativeReviewSession) -> Result<SourceViewerAdopt, String> {
    session
        .prepare_initial_presentation()
        .map_err(|error| error.to_string())?;
    let snapshot = session.snapshot();
    let (files, selected, file_identities) = native_live_files(session)?;
    let active_file_identity = snapshot.selected.clone();
    let viewer = ViewerAdopt {
        generation: snapshot.generation.max(1),
        loading: snapshot.loading,
        error: snapshot.error.clone(),
        files,
        selected,
        destination_line: None,
        navigation_command_id: None,
        active_file_identity: active_file_identity.clone(),
        file_identities: file_identities.clone(),
    };
    Ok(SourceViewerAdopt {
        actions_enabled: session.supports_actions(),
        navigation_row: None,
        merge_files: session.merge_file_actions(),
        merge_transaction: session.merge_transaction(),
        inline_notes: session.inline_notes_snapshot(),
        adopt: viewer,
        sources: snapshot
            .sources
            .iter()
            .map(|source| soda_ui_contract::NativeSourceEntry {
                id: source.id.clone(),
                label: source.label.clone(),
                author: source.user.clone(),
                date: source.date.clone(),
            })
            .collect(),
        source_identity: native_source_identity(&snapshot.source_identity),
        bound_oid: snapshot.bound_history_oid.clone(),
        pending_oid: snapshot.pending_history_oid.clone(),
        binding_revision: snapshot.binding_revision,
        inventory_revision: snapshot.inventory_revision,
    })
}

#[cfg(windows)]
type NativeSourceRuntime = (
    mpsc::Sender<SourceLiveCommand>,
    std::thread::JoinHandle<Result<(), String>>,
);

#[cfg(all(windows, test))]
fn spawn_native_source_runtime(
    session: NativeReviewSession,
    pending: Arc<Mutex<VecDeque<SourceViewerAdopt>>>,
) -> Result<NativeSourceRuntime, String> {
    spawn_native_source_runtime_with_diagnostics(session, pending, None)
}

#[cfg(windows)]
fn spawn_native_source_runtime_with_diagnostics(
    mut session: NativeReviewSession,
    pending: Arc<Mutex<VecDeque<SourceViewerAdopt>>>,
    diagnostic_ready_path: Option<std::path::PathBuf>,
) -> Result<NativeSourceRuntime, String> {
    let (sender, receiver) = mpsc::channel::<SourceLiveCommand>();
    let watch_root = session
        .repo_root()
        .or_else(|| session.workspace_dir())
        .map(Path::to_path_buf);
    let git_dirs = session.git_dirs().ok();
    let pending_path = session.pending_path();
    let mut watch_roots = Vec::new();
    if let Some(root) = watch_root.as_ref() {
        watch_roots.push(root.clone());
    }
    if let Some((git_dir, common_git_dir)) = git_dirs.as_ref() {
        for git_dir in [git_dir, common_git_dir] {
            if !watch_roots.iter().any(|root| root == git_dir) {
                watch_roots.push(git_dir.clone());
            }
        }
    }
    if let Some(pending) = pending_path.as_deref() {
        let covered = watch_roots.iter().any(|root| pending.starts_with(root));
        if !covered {
            let candidate = pending
                .parent()
                .filter(|parent| parent.exists())
                .or_else(|| session.workspace_dir().filter(|dir| dir.exists()));
            if let Some(dir) = candidate {
                if !watch_roots.iter().any(|root| root == dir) {
                    watch_roots.push(dir.to_path_buf());
                }
            }
        }
    }
    let watch_root_for_filter = watch_root.clone();
    let git_dirs_for_filter = git_dirs.clone();
    let pending_path_for_filter = pending_path.clone();
    let watch_roots_count = watch_roots.len();
    let worker = std::thread::Builder::new()
        .name("soda-native-vdiff-runtime".to_owned())
        .spawn(move || -> Result<(), String> {
            let mut watcher = if watch_roots.is_empty() {
                None
            } else {
                match crate::review_live_watch::watch_review_paths_filtered(
                    watch_roots,
                    move |path| {
                        let Some(repo_root) = watch_root_for_filter.as_deref() else {
                            return true;
                        };
                        let context = crate::review_live_watch::NativeLiveWatchContext {
                            repo_root,
                            git_dir: git_dirs_for_filter
                                .as_ref()
                                .map(|(git_dir, _)| git_dir.as_path()),
                            common_git_dir: git_dirs_for_filter
                                .as_ref()
                                .map(|(_, common)| common.as_path()),
                            pending_path: pending_path_for_filter.as_deref(),
                            command_path: None,
                        };
                        crate::review_live_watch::classify_native_live_watch_path(path, &context)
                            != crate::review_live_watch::NativeLiveWatchKind::Ignore
                    },
                ) {
                    Ok(handle) => {
                        if !handle.setup_errors().is_empty() {
                            let details = handle
                                .setup_errors()
                                .iter()
                                .map(|entry| format!("{}: {}", entry.root.display(), entry.error))
                                .collect::<Vec<_>>()
                                .join("; ");
                            push_watch_error_adopt(
                                &mut session,
                                &pending,
                                diagnostic_ready_path.as_deref(),
                                format!("Live file watch unavailable ({details}). Use Refresh (F5) to reload."),
                            )?;
                            if handle.setup_errors().len() >= watch_roots_count {
                                None
                            } else {
                                Some(handle)
                            }
                        } else {
                            Some(handle)
                        }
                    }
                    Err(error) => {
                        push_watch_error_adopt(
                            &mut session,
                            &pending,
                            diagnostic_ready_path.as_deref(),
                            format!("Live file watch failed to start: {error}. Use Refresh (F5) to reload."),
                        )?;
                        None
                    }
                }
            };
            loop {
                let command = match receiver.recv_timeout(Duration::from_millis(50)) {
                    Ok(command) => Some(command),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                if let Some(command) = command {
                    match command {
                    SourceLiveCommand::RefreshHistory => {
                        match session.refresh_history_catalogue() {
                            Ok(true) => {
                                let adopt = native_source_adopt(&mut session)?;
                                pending
                                    .lock()
                                    .map_err(|_| "native adopt queue is poisoned".to_owned())?
                                    .push_back(adopt);
                            }
                            Ok(false) => {}
                            Err(error) => {
                                if let Some(ready_path) = diagnostic_ready_path.as_deref() {
                                    let _ = append_native_diagnostic(
                                        ready_path,
                                        &format!(
                                            "soda: deferred native vdiff history discovery failed: {error}"
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    SourceLiveCommand::Refresh => {
                        let _ = session.refresh();
                        if let Ok(adopt) = native_source_adopt(&mut session) {
                            pending
                                .lock()
                                .map_err(|_| "native adopt queue is poisoned".to_owned())?
                                .push_back(adopt);
                        }
                    }
                    SourceLiveCommand::Select {
                        index,
                        generation,
                        source_identity,
                        file_identity,
                        binding_revision,
                        inventory_revision,
                    } => {
                        let native_identity = windows_source_identity(&source_identity);
                        let path = file_identity
                            .as_ref()
                            .map(|identity| identity.0.clone())
                            .or_else(|| {
                                session
                                    .snapshot()
                                    .files
                                    .get(index)
                                    .map(|file| file.path.clone())
                            });
                        let cl = file_identity
                            .as_ref()
                            .map(|identity| identity.1.clone());
                        if let (Some(path), Some(cl)) = (path, cl) {
                            let applied = session.select_source_file_with_identity(
                                native_identity,
                                &path,
                                Some(&cl),
                                binding_revision,
                                inventory_revision,
                                generation,
                            );
                            match applied {
                                Ok(crate::review_native_session::SourceSelectionOutcome::Applied) => {
                                    let adopt = native_source_adopt(&mut session)?;
                                    pending
                                        .lock()
                                        .map_err(|_| "native adopt queue is poisoned".to_owned())?
                                        .push_back(adopt);
                                }
                                Ok(_) => {}
                                Err(error) => return Err(error.to_string()),
                            }
                        }
                    }
                    SourceLiveCommand::RequestHistory {
                        oid,
                        source_identity: _,
                        binding_revision: _,
                        inventory_revision: _,
                        generation: _,
                    } => {
                        if session.select_history_source(&oid).is_err() {
                            let adopt = native_source_adopt(&mut session)?;
                            pending
                                .lock()
                                .map_err(|_| "native adopt queue is poisoned".to_owned())?
                                .push_back(adopt);
                        } else {
                            let adopt = native_source_adopt(&mut session)?;
                            pending
                                .lock()
                                .map_err(|_| "native adopt queue is poisoned".to_owned())?
                                .push_back(adopt);
                        }
                    }
                    SourceLiveCommand::RestoreWorkingSet { .. } => {
                        if let Err(error) = session.restore_history_working_set() {
                            return Err(error.to_string());
                        }
                        let adopt = native_source_adopt(&mut session)?;
                        pending
                            .lock()
                            .map_err(|_| "native adopt queue is poisoned".to_owned())?
                            .push_back(adopt);
                    }
                    SourceLiveCommand::AcknowledgeNavigation { .. } => {}
                    SourceLiveCommand::AgentRequest { reply, .. } => {
                        let _ = reply.send(Err(
                            "soda: live review agent control has been removed.".to_owned(),
                        ));
                    }
                    SourceLiveCommand::ReviewContext { owner, action, reply } => {
                        let mutation = matches!(
                            action,
                            soda_ui_contract::NativeContextAction::PostNote { .. }
                                | soda_ui_contract::NativeContextAction::PostRangeNote { .. }
                                | soda_ui_contract::NativeContextAction::Reply { .. }
                                | soda_ui_contract::NativeContextAction::ResolveThread { .. }
                                | soda_ui_contract::NativeContextAction::AbandonThread { .. }
                                | soda_ui_contract::NativeContextAction::ReleaseThread { .. }
                        );
                        let composer =
                            !matches!(action, soda_ui_contract::NativeContextAction::Blame { .. });
                        let result = session
                            .review_context(&owner.old_content, &owner.new_content, action);
                        let applied = mutation
                            && (result.is_ok()
                                || result.as_ref().is_err_and(|error| error.mutation_applied()));
                        let _ = reply.send(soda_windows::NativeContextReply {
                            owner,
                            result: result.map_err(|error| error.to_string()),
                            mutation,
                            applied,
                            composer,
                        });
                    }
                    SourceLiveCommand::FileAction { owner, context, action, reply } => {
                        let inspection =
                            matches!(&action, soda_ui_contract::NativeFileAction::Inspect);
                        let is_merge_tx = matches!(
                            &action,
                            soda_ui_contract::NativeFileAction::ContinueMerge { .. }
                                | soda_ui_contract::NativeFileAction::AbortMerge { .. }
                        );
                        let result = if is_merge_tx && context.is_none() {
                            session.apply_merge_transaction_action(action)
                        } else {
                            match context {
                                Some(context) => session.apply_file_action(&context, action),
                                None => {
                                    let inspection = session.inspect_file_actions();
                                    match inspection {
                                        Ok(context) => session.apply_file_action(&context, action),
                                        Err(error) => {
                                            soda_ui_contract::NativeActionResult::Refused(
                                                error.to_string(),
                                            )
                                        }
                                    }
                                }
                            }
                        };
                        if !inspection
                            && matches!(
                                &result,
                                soda_ui_contract::NativeActionResult::Applied(_)
                            )
                        {
                            if let Ok(adopt) = native_source_adopt(&mut session) {
                                if let Ok(mut queue) = pending.lock() {
                                    queue.push_back(adopt);
                                }
                            }
                        }
                        let _ = reply.send(soda_windows::NativeActionReply {
                            owner,
                            result,
                            inspection,
                        });
                    }
                    SourceLiveCommand::Shutdown => break,
                    }
                }
                let watch_poll = watcher.as_ref().map(|handle| handle.poll_ready());
                match watch_poll {
                    Some(Ok(Some(event))) => {
                        let refresh_selected = watch_root
                            .as_deref()
                            .is_some_and(|root| {
                                live_watch_refresh_required(&session, root, &event)
                            });
                        if !refresh_selected {
                            continue;
                        }
                        let before = session.snapshot();
                        let before_key = (
                            before.generation,
                            before.binding_revision,
                            before.inventory_revision,
                            before.error.is_some(),
                        );
                        match session.refresh() {
                            Ok(after) => {
                                let after_key = (
                                    after.generation,
                                    after.binding_revision,
                                    after.inventory_revision,
                                    after.error.is_some(),
                                );
                                if after_key != before_key {
                                    let adopt = native_source_adopt(&mut session)?;
                                    pending
                                        .lock()
                                        .map_err(|_| "native adopt queue is poisoned".to_owned())?
                                        .push_back(adopt);
                                }
                            }
                            Err(_) => {
                                let adopt = native_source_adopt(&mut session)?;
                                pending
                                    .lock()
                                    .map_err(|_| "native adopt queue is poisoned".to_owned())?
                                    .push_back(adopt);
                            }
                        }
                    }
                    Some(Ok(None)) | None => {}
                    Some(Err(error)) => {
                        watcher = None;
                        push_watch_error_adopt(
                            &mut session,
                            &pending,
                            diagnostic_ready_path.as_deref(),
                            format!(
                                "Live file watch stopped ({error:?}). Use Refresh (F5) to reload."
                            ),
                        )?;
                    }
                }
            }
            drop(receiver);
            Ok(())
        })
        .map_err(|error| format!("cannot spawn native vdiff runtime: {error}"))?;
    Ok((sender, worker))
}

#[cfg(windows)]
fn push_watch_error_adopt(
    session: &mut NativeReviewSession,
    pending: &Arc<Mutex<VecDeque<SourceViewerAdopt>>>,
    diagnostic_ready_path: Option<&Path>,
    message: String,
) -> Result<(), String> {
    if let Some(ready_path) = diagnostic_ready_path {
        let _ = append_native_diagnostic(ready_path, &format!("soda: {message}"));
    }
    if let Ok(mut adopt) = native_source_adopt(session) {
        adopt.adopt.error = Some(message);
        pending
            .lock()
            .map_err(|_| "native adopt queue is poisoned".to_owned())?
            .push_back(adopt);
    }
    Ok(())
}

#[cfg(windows)]
fn append_native_diagnostic(ready_path: &Path, message: &str) -> Result<(), String> {
    use std::io::Write;
    let log_path = ready_path.with_extension("log");
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|error| error.to_string())?;
    writeln!(log, "{message}").map_err(|error| error.to_string())
}

#[cfg(windows)]
fn native_ready_path() -> Result<std::path::PathBuf, String> {
    let dir = std::env::temp_dir().join("soda-vdiff");
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    Ok(dir.join(format!("native-ready-{}.json", uuid::Uuid::new_v4())))
}

#[cfg(windows)]
struct TempFileGuard(Option<std::path::PathBuf>);

#[cfg(windows)]
impl TempFileGuard {
    fn new(path: std::path::PathBuf) -> Self {
        Self(Some(path))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

#[cfg(windows)]
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(windows)]
fn native_ready_event_name(ready_path: &Path) -> String {
    let stem = ready_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("default");
    format!("Local\\soda-vdiff-ready-{stem}")
}

#[cfg(windows)]
fn write_native_ready(
    ready_path: &Path,
    session_id: Option<&str>,
    generation: u64,
    source: &str,
) -> Result<(), String> {
    let ready = serde_json::json!([{
        "window": "native",
        "sessionId": session_id,
        "generation": generation,
        "source": source
    }]);
    crate::sidecar::write_json_atomic(ready_path, &ready).map_err(|error| error.to_string())?;
    // Wake a waiting parent via its named manual-reset event when one exists.
    let _ = soda_windows::process::signal_native_ready(&native_ready_event_name(ready_path));
    Ok(())
}

#[cfg(windows)]
fn read_native_ready_payload(
    ready_path: &Path,
    child_pid: u32,
    log_path: &Path,
) -> Result<Option<Value>, String> {
    match fs::read(ready_path) {
        Ok(bytes) => {
            let ready: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            if ready
                .get(0)
                .and_then(|details| details.get("window"))
                .and_then(Value::as_str)
                != Some("native")
            {
                return Err("native vdiff worker returned a non-native readiness".to_owned());
            }
            let mut result = ready;
            if let Some(details) = result.get_mut(0).and_then(Value::as_object_mut) {
                details.insert("viewerPid".to_owned(), serde_json::json!(child_pid));
                details.insert(
                    "logPath".to_owned(),
                    serde_json::json!(log_path.to_string_lossy()),
                );
            }
            Ok(Some(result))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read native vdiff readiness: {error}")),
    }
}

#[cfg(windows)]
fn wait_for_native_ready(
    child: &mut windows_spawn::Child,
    ready_signal: &soda_windows::process::NativeReadySignal,
    ready_path: &Path,
    log_path: &Path,
) -> Result<Value, String> {
    // 10s accommodates cold Win32 DirectWrite/UI startup while bounding wedged workers.
    const NATIVE_READY_TIMEOUT: Duration = Duration::from_secs(10);
    if let Some(result) = read_native_ready_payload(ready_path, child.id(), log_path)? {
        return Ok(result);
    }
    match ready_signal.wait_with_process(child.id(), NATIVE_READY_TIMEOUT)? {
        soda_windows::process::ReadyWaitOutcome::Signaled => {
            if let Some(result) = read_native_ready_payload(ready_path, child.id(), log_path)? {
                return Ok(result);
            }
            Err("native vdiff worker signaled readiness without writing readiness file".to_owned())
        }
        soda_windows::process::ReadyWaitOutcome::ProcessExited => {
            if let Some(result) = read_native_ready_payload(ready_path, child.id(), log_path)? {
                return Ok(result);
            }
            let _ = child.try_wait();
            let log = fs::read_to_string(log_path)
                .ok()
                .filter(|text| !text.trim().is_empty())
                .map(|text| format!("; log: {}", text.trim()))
                .unwrap_or_default();
            Err(format!("native vdiff worker exited before readiness{log}"))
        }
        soda_windows::process::ReadyWaitOutcome::TimedOut => {
            let _ = child.kill();
            let _ = child.wait();
            Err("native vdiff worker readiness timed out".to_owned())
        }
    }
}

#[cfg(windows)]
fn publish_native_ready_then_discover_history(
    publish_ready: impl FnOnce() -> Result<(), String>,
    discover_history: &mpsc::Sender<SourceLiveCommand>,
) -> Result<(), String> {
    publish_ready()?;
    discover_history
        .send(SourceLiveCommand::RefreshHistory)
        .map_err(|error| error.to_string())
}

#[cfg(windows)]
const VDIFF_WINDOW_STATE_VERSION: u32 = 1;

#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredVdiffWindowPlacement {
    version: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    maximized: bool,
}

#[cfg(windows)]
fn vdiff_window_placement_path() -> Result<std::path::PathBuf, String> {
    crate::config::platform_home_dir()
        .map(|home| home.join(".sd").join("vdiff-window.json"))
        .map_err(|error| error.to_string())
}

#[cfg(windows)]
fn load_vdiff_window_placement_from_path(
    path: &Path,
) -> Result<Option<soda_windows::WindowPlacement>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "cannot read vdiff window placement {}: {error}",
                path.display()
            ));
        }
    };
    let stored: StoredVdiffWindowPlacement = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid vdiff window placement {}: {error}", path.display()))?;
    if stored.version != VDIFF_WINDOW_STATE_VERSION {
        return Err(format!(
            "unsupported vdiff window placement version {} in {}",
            stored.version,
            path.display()
        ));
    }
    if stored.width <= 0 || stored.height <= 0 {
        return Err(format!(
            "invalid vdiff window dimensions {}x{} in {}",
            stored.width,
            stored.height,
            path.display()
        ));
    }
    Ok(Some(soda_windows::WindowPlacement {
        x: stored.x,
        y: stored.y,
        width: stored.width,
        height: stored.height,
        maximized: stored.maximized,
    }))
}

#[cfg(windows)]
fn save_vdiff_window_placement_to_path(
    path: &Path,
    placement: soda_windows::WindowPlacement,
) -> Result<(), String> {
    if placement.width <= 0 || placement.height <= 0 {
        return Err(format!(
            "refusing to save non-positive vdiff window dimensions {}x{}",
            placement.width, placement.height
        ));
    }
    let stored = StoredVdiffWindowPlacement {
        version: VDIFF_WINDOW_STATE_VERSION,
        x: placement.x,
        y: placement.y,
        width: placement.width,
        height: placement.height,
        maximized: placement.maximized,
    };
    crate::sidecar::write_json_atomic(path, &stored).map_err(|error| error.to_string())
}

#[cfg(windows)]
fn native_window_placement_persistence(
    ready_path: &Path,
) -> Option<soda_windows::WindowPlacementPersistence> {
    let path = match vdiff_window_placement_path() {
        Ok(path) => path,
        Err(error) => {
            let _ = append_native_diagnostic(
                ready_path,
                &format!("native vdiff window placement disabled: {error}"),
            );
            return None;
        }
    };
    let initial = match load_vdiff_window_placement_from_path(&path) {
        Ok(placement) => placement,
        Err(error) => {
            let _ = append_native_diagnostic(ready_path, &error);
            None
        }
    };
    Some(soda_windows::WindowPlacementPersistence {
        initial,
        on_save: Box::new(move |placement| save_vdiff_window_placement_to_path(&path, placement)),
    })
}

#[cfg(windows)]
fn forward_global_config_overrides(command: &mut windows_spawn::Command) {
    if let Some(home) = crate::config::explicit_home_dir() {
        let mut pair = std::ffi::OsString::from(format!("{}=", crate::config::PROFILE_HOME_KEY));
        pair.push(home.as_os_str());
        command.arg("-g").arg(pair);
    }
    for (key, value) in crate::config::active_cli_overrides() {
        command.arg("-g").arg(format!("{key}={value}"));
    }
}

#[cfg(windows)]
fn spawn_native_live_worker(working_dir: &Path, source_args: &[String]) -> Result<Value, String> {
    let ready_path = native_ready_path()?;
    let _ready_guard = TempFileGuard::new(ready_path.clone());
    let ready_signal =
        soda_windows::process::NativeReadySignal::create(&native_ready_event_name(&ready_path))?;
    let log_path = ready_path.with_extension("log");
    let mut log_guard = TempFileGuard::new(log_path.clone());
    let log = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&log_path)
        .map_err(|error| error.to_string())?;
    let executable =
        std::env::current_exe().map_err(|error| format!("cannot locate sd executable: {error}"))?;
    let mut command = windows_spawn::Command::new(executable);
    forward_global_config_overrides(&mut command);
    command
        .arg("vdiff")
        .arg("--__native-vdiff-worker")
        .arg("--__ready-file")
        .arg(&ready_path)
        .current_dir(working_dir)
        .stdin(windows_spawn::Stdio::null())
        .stdout(windows_spawn::Stdio::null())
        .stderr(windows_spawn::Stdio::from(log));
    for argument in source_args {
        command.arg("--__source-arg").arg(argument);
    }
    let mut child = command
        .spawn_with(
            windows_spawn::SpawnOptions::new().drop_policy(windows_spawn::DropPolicy::Detach),
        )
        .map_err(|error| format!("cannot start native vdiff: {error}"))?;
    let ready = wait_for_native_ready(&mut child, &ready_signal, &ready_path, &log_path);
    if ready.is_ok() {
        log_guard.disarm();
    } else {
        let _ = child.kill();
        let _ = child.wait();
    }
    ready
}

#[cfg(windows)]
fn spawn_native_captured_worker(
    working_dir: &Path,
    records: &[serde_json::Value],
) -> Result<Value, String> {
    let ready_path = native_ready_path()?;
    let _ready_guard = TempFileGuard::new(ready_path.clone());
    let ready_signal =
        soda_windows::process::NativeReadySignal::create(&native_ready_event_name(&ready_path))?;
    let log_path = ready_path.with_extension("log");
    let mut log_guard = TempFileGuard::new(log_path.clone());
    let log = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&log_path)
        .map_err(|error| error.to_string())?;
    let capture_path = std::env::temp_dir().join(format!(
        "soda-native-vdiff-capture-{}.json",
        uuid::Uuid::new_v4()
    ));
    let _capture_guard = TempFileGuard::new(capture_path.clone());
    fs::write(
        &capture_path,
        serde_json::to_vec(records).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    let executable =
        std::env::current_exe().map_err(|error| format!("cannot locate sd executable: {error}"))?;
    let mut command = windows_spawn::Command::new(executable);
    forward_global_config_overrides(&mut command);
    command
        .arg("vdiff")
        .arg("--__native-vdiff-worker")
        .arg("--__ready-file")
        .arg(&ready_path)
        .arg("--__capture-file")
        .arg(&capture_path)
        .current_dir(working_dir)
        .stdin(windows_spawn::Stdio::null())
        .stdout(windows_spawn::Stdio::null())
        .stderr(windows_spawn::Stdio::from(log));
    let mut child = command
        .spawn_with(
            windows_spawn::SpawnOptions::new().drop_policy(windows_spawn::DropPolicy::Detach),
        )
        .map_err(|error| format!("cannot start native vdiff: {error}"))?;
    let ready = wait_for_native_ready(&mut child, &ready_signal, &ready_path, &log_path);
    if ready.is_ok() {
        log_guard.disarm();
    } else {
        let _ = child.kill();
        let _ = child.wait();
    }
    ready
}

#[cfg(windows)]
pub fn run_native_vdiff_worker(
    working_dir: &Path,
    source_args: &[String],
    ready_path: &Path,
    capture_path: Option<&Path>,
) -> Result<(), String> {
    let placement = native_window_placement_persistence(ready_path);
    if let Some(capture_path) = capture_path {
        let bytes = fs::read(capture_path).map_err(|error| error.to_string())?;
        let records: Vec<Value> =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        let files = native_captured_files(&records);
        let identities = records
            .iter()
            .filter(|record| {
                matches!(
                    record.get("kind").and_then(Value::as_str),
                    Some("file") | Some("merge")
                )
            })
            .filter_map(|record| {
                let path = record.get("path").and_then(Value::as_str)?.to_owned();
                let cl = record
                    .get("cl")
                    .and_then(Value::as_str)
                    .unwrap_or("default")
                    .to_owned();
                Some((path, cl))
            })
            .collect::<Vec<_>>();
        let diagnostic_ready_path = ready_path.to_path_buf();
        let result = soda_windows::run_captured_with_placement(
            files,
            identities,
            || write_native_ready(ready_path, None, 1, "captured"),
            move |error| append_native_diagnostic(&diagnostic_ready_path, error),
            placement,
        )
        .map_err(|error| error.to_string());
        return result;
    }

    let mut session = NativeReviewSession::open_live(working_dir, source_args)
        .map_err(|error| error.to_string())?;
    session
        .prepare_initial_presentation()
        .map_err(|error| error.to_string())?;
    let initial = native_source_adopt(&mut session)?;
    let generation = initial.adopt.generation;
    let files = initial.adopt.files.clone();
    let repository = session.repo_root().map(std::path::Path::to_path_buf);
    let pending = Arc::new(Mutex::new(VecDeque::from(vec![initial])));
    let (sender, worker) = spawn_native_source_runtime_with_diagnostics(
        session,
        pending.clone(),
        Some(ready_path.to_path_buf()),
    )?;
    let shutdown = sender.clone();
    let discover_history = sender.clone();
    let initial_adopt = pending
        .lock()
        .map_err(|_| "native source adopt queue is poisoned".to_owned())?
        .front()
        .cloned()
        .ok_or("native vdiff has no initial source adopt")?;
    let runtime = SourceRuntime {
        generation,
        commands: sender,
        pending,
        active_file_identity: initial_adopt.adopt.active_file_identity.clone(),
        file_identities: initial_adopt.adopt.file_identities.clone(),
        sources: initial_adopt.sources.clone(),
        source_identity: initial_adopt.source_identity,
        bound_oid: initial_adopt.bound_oid,
        binding_revision: initial_adopt.binding_revision,
        inventory_revision: initial_adopt.inventory_revision,
    };
    let diagnostic_ready_path = ready_path.to_path_buf();
    let result = soda_windows::run_live_sources_with_options(
        files,
        generation,
        || {
            publish_native_ready_then_discover_history(
                || write_native_ready(ready_path, None, generation, "live"),
                &discover_history,
            )
        },
        move |error| append_native_diagnostic(&diagnostic_ready_path, error),
        runtime,
        Some(&worker),
        soda_windows::LiveWindowOptions {
            repository,
            placement,
        },
    )
    .map_err(|error| error.to_string());
    let _ = shutdown.send(SourceLiveCommand::Shutdown);
    let _ = worker.join();
    result
}

#[cfg(windows)]
fn launch_native_captured(records: &[serde_json::Value], no_window: bool) -> Result<Value, String> {
    if no_window {
        return Ok(serde_json::json!([{
            "window": "native",
            "generation": 1,
            "source": "captured"
        }]));
    }
    spawn_native_captured_worker(
        &std::env::current_dir().map_err(|error| error.to_string())?,
        records,
    )
}

#[cfg(windows)]
fn launch_native_live(working_dir: &Path, args: &[String]) -> Result<Value, String> {
    spawn_native_live_worker(working_dir, args)
}
#[cfg(windows)]
fn association_status_json(status: soda_windows::dpk_association::DpkAssociationStatus) -> Value {
    serde_json::json!({
        "action": status.action,
        "registered": status.registered,
        "extension": status.extension,
        "progId": status.prog_id,
        "command": status.command,
        "icon": status.icon,
        "userChoiceProgId": status.user_choice_prog_id,
        "userChoiceConflict": status.user_choice_conflict,
        "hint": status.hint,
    })
}

fn run_dpk_association(register: bool) -> Result<Value, ReviewVdiffError> {
    #[cfg(windows)]
    {
        let status = if register {
            let executable = std::env::current_exe().map_err(|error| {
                ReviewVdiffError::Invalid(format!("soda: cannot locate sd executable: {error}"))
            })?;
            soda_windows::dpk_association::register_dpk(&executable)
                .map_err(|error| ReviewVdiffError::Invalid(format!("soda: {error}")))?
        } else {
            soda_windows::dpk_association::unregister_dpk()
                .map_err(|error| ReviewVdiffError::Invalid(format!("soda: {error}")))?
        };
        Ok(association_status_json(status))
    }
    #[cfg(not(windows))]
    {
        let _ = register;
        Err(ReviewVdiffError::Invalid(
            "soda: vdiff .dpk file association requires Windows.".to_owned(),
        ))
    }
}

pub fn run(
    args: &[String],
    working_dir: &Path,
    stdin_text: Option<&str>,
) -> Result<Value, ReviewVdiffError> {
    if is_static_export_request(args) {
        return Err(ReviewVdiffError::Invalid(
            STATIC_EXPORT_REMOVED_ERROR.to_owned(),
        ));
    }
    let mut register_dpk = false;
    let mut unregister_dpk = false;
    let mut no_window = false;
    let mut live_args = Vec::new();
    let mut after_double_dash = false;
    for argument in args {
        if !after_double_dash && argument == "--" {
            after_double_dash = true;
            live_args.push(argument.clone());
        } else if !after_double_dash && argument == "-r" {
            if register_dpk {
                return Err(ReviewVdiffError::Invalid(
                    "soda: vdiff -r may be specified only once.".to_owned(),
                ));
            }
            register_dpk = true;
        } else if !after_double_dash && argument == "-u" {
            if unregister_dpk {
                return Err(ReviewVdiffError::Invalid(
                    "soda: vdiff -u may be specified only once.".to_owned(),
                ));
            }
            unregister_dpk = true;
        } else if !after_double_dash && argument == "-w" {
            if no_window {
                return Err(ReviewVdiffError::Invalid(
                    "soda: vdiff -w may be specified only once.".to_owned(),
                ));
            }
            no_window = true;
        } else {
            live_args.push(argument.clone());
        }
    }
    if register_dpk && unregister_dpk {
        return Err(ReviewVdiffError::Invalid(
            "soda: vdiff -r and -u cannot be combined.".to_owned(),
        ));
    }
    if register_dpk || unregister_dpk {
        if no_window || !live_args.is_empty() {
            let flag = if register_dpk { "-r" } else { "-u" };
            return Err(ReviewVdiffError::Invalid(format!(
                "soda: vdiff {flag} cannot be combined with other options or targets."
            )));
        }
        return run_dpk_association(register_dpk);
    }

    let request = crate::review_tdiff::parse_request(&live_args).map_err(|error| {
        ReviewVdiffError::Invalid(
            error
                .to_string()
                .replace("soda: tdiff", "soda: vdiff")
                .replace("`sd tdiff", "`sd vdiff"),
        )
    })?;
    if let Some(captured) = resolve_offline_review_source(
        "vdiff",
        request.target.as_deref(),
        &request.source,
        stdin_text,
        working_dir,
    )
    .map_err(ReviewVdiffError::Captured)?
    {
        #[cfg(windows)]
        {
            return launch_native_captured(&captured.records, no_window)
                .map_err(ReviewVdiffError::Invalid);
        }
        #[cfg(not(windows))]
        {
            let _ = (captured, no_window);
            return Err(ReviewVdiffError::Invalid(
                "soda: native vdiff requires Windows.".to_owned(),
            ));
        }
    }

    #[cfg(windows)]
    {
        if no_window {
            let session = crate::review_native_session::NativeReviewSession::open_live(
                working_dir,
                &live_args,
            )
            .map_err(|error| ReviewVdiffError::Invalid(error.to_string()))?;
            let snapshot = session.snapshot();
            return Ok(serde_json::json!([{
                "window": "native",
                "generation": snapshot.generation,
                "source": "live"
            }]));
        }
        launch_native_live(working_dir, &live_args).map_err(ReviewVdiffError::Invalid)
    }
    #[cfg(not(windows))]
    {
        let _ = (working_dir, live_args);
        Err(ReviewVdiffError::Invalid(
            "soda: native vdiff requires Windows.".to_owned(),
        ))
    }
}

#[cfg(all(test, windows))]
#[path = "review_vdiff_runtime_tests.rs"]
mod runtime_tests;
