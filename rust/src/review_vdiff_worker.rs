use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server};
use url::Url;
use uuid::Uuid;

use crate::review_app::ReviewApp;
use crate::review_html::{
    render_live_history_review_html_at_revision, render_live_review_html_at_revision,
};
use crate::review_live_watch::{watch_review_paths, ReviewWatchReceiveError};
use crate::review_navigation::{acknowledge_review_navigation, ReviewNavigationAckStatus};
use crate::review_providers::{
    create_vdiff_providers, ReviewProviderOptions, ReviewProviders, VdiffSource,
};
use crate::review_records::normalize_vdiff_records;
use crate::review_sessions::{
    self, BindReviewSessionInput, ReviewRuntimeKind, ReviewSessionRuntimeInput,
    ReviewSessionSurface,
};
use crate::review_source::ReviewActiveSource;
use crate::task_journal::threads::{
    abandon_review_task, list_review_tasks, normalize_review_task_anchor, post_review_task,
    resolve_review_task, ListReviewTasksInput, PostReviewTaskInput, ReviewThreadError,
    TaskMutationInput,
};

// Preserve the TypeScript VDiff worker's browser handoff policy.
const REVIEW_IDLE_GRACE: Duration = Duration::from_secs(90);
const REVIEW_IDLE_CHECK: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReviewVdiffWorkerMode {
    WorkingTree,
    History { depth: usize },
    Source { args: Vec<String> },
    Captured { path: PathBuf },
}

struct RunWithSourceOptions {
    history_mode: bool,
    options: ReviewProviderOptions,
    active_source: ReviewActiveSource,
    offline_records: Option<Vec<Value>>,
    captured_input: bool,
}

fn load_captured_records(path: &Path) -> Result<Vec<Value>, String> {
    let diagnostics_dir = std::env::temp_dir().join("soda-vdiff");
    let Some(capture_dir) = path.parent() else {
        return Err("soda: captured VDiff artifact has no parent directory.".to_owned());
    };
    let Some(capture_dir_name) = capture_dir.file_name().and_then(|name| name.to_str()) else {
        return Err("soda: captured VDiff artifact directory is not UTF-8.".to_owned());
    };
    let launch_id = capture_dir_name
        .strip_prefix("capture-")
        .ok_or("soda: captured VDiff artifact directory is not owned by the launcher.")?;
    if capture_dir.parent() != Some(diagnostics_dir.as_path())
        || path.file_name().and_then(|name| name.to_str()) != Some("records.json")
        || Uuid::parse_str(launch_id).is_err()
    {
        return Err("soda: captured VDiff artifact path is not owned by the launcher.".to_owned());
    }

    let loaded = (|| {
        let text = fs::read_to_string(path)
            .map_err(|error| format!("cannot read captured VDiff artifact: {error}"))?;
        let records: Vec<Value> = serde_json::from_str(&text)
            .map_err(|error| format!("invalid captured VDiff artifact: {error}"))?;
        if !records
            .iter()
            .all(|record| record.is_object() || record.is_array())
        {
            return Err("invalid captured VDiff artifact records".to_owned());
        }
        Ok(records)
    })();
    let cleanup = (|| {
        fs::remove_file(path)
            .map_err(|error| format!("cannot remove captured VDiff artifact: {error}"))?;
        fs::remove_dir(capture_dir)
            .map_err(|error| format!("cannot remove captured VDiff artifact directory: {error}"))
    })();
    match (loaded, cleanup) {
        (Ok(records), Ok(())) => Ok(records),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup_error)) => Err(format!("{error}; {cleanup_error}")),
    }
}

fn history_sources_json(sources: &[VdiffSource]) -> Vec<Value> {
    sources
        .iter()
        .map(|source| {
            json!({
                "id": source.id,
                "label": source.label,
                "date": source.date,
                "user": source.user,
            })
        })
        .collect()
}

fn history_sources(providers: &ReviewProviders) -> Result<Vec<VdiffSource>, String> {
    providers
        .get_sources()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "soda: VDiff history sources are unavailable".to_owned())
}

fn response(
    status: u16,
    body: String,
    content_type: &str,
) -> Result<Response<io::Cursor<Vec<u8>>>, String> {
    let mut response = Response::from_string(body).with_status_code(status);
    for (name, value) in [
        ("Content-Type", content_type),
        ("Cache-Control", "no-store"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Content-Type-Options", "nosniff"),
    ] {
        response.add_header(
            Header::from_bytes(name, value)
                .map_err(|_| format!("invalid VDiff HTTP response header: {name}"))?,
        );
    }
    Ok(response)
}

fn authorized(path: &str, token: &str) -> bool {
    let Some((_, query)) = path.split_once('?') else {
        return false;
    };
    let mut tokens = query
        .split('&')
        .filter_map(|part| part.strip_prefix("token="));
    tokens.next() == Some(token) && tokens.next().is_none()
}

fn respond(request: Request, status: u16, body: &Value) -> Result<(), String> {
    request
        .respond(response(
            status,
            body.to_string(),
            "application/json; charset=utf-8",
        )?)
        .map_err(|error| format!("could not send review response: {error}"))
}

fn respond_html(request: Request, html: String) -> Result<(), String> {
    request
        .respond(response(200, html, "text/html; charset=utf-8")?)
        .map_err(|error| format!("could not send review page: {error}"))
}

fn live_records(providers: &ReviewProviders) -> Result<Vec<Value>, String> {
    let mut changelists: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for record in providers
        .get_manifest()
        .map_err(|error| error.to_string())?
    {
        if record.get("kind").and_then(Value::as_str) == Some("file") {
            let path = record
                .get("path")
                .and_then(Value::as_str)
                .ok_or("review manifest file has no path")?;
            let cl = record
                .get("cl")
                .and_then(Value::as_str)
                .ok_or("review manifest file has no changelist")?;
            changelists
                .entry(path.to_owned())
                .or_default()
                .insert(cl.to_owned());
        }
    }
    let mut records = Vec::new();
    for mut record in providers.get_bundle().map_err(|error| error.to_string())? {
        let path = record.get("path").and_then(Value::as_str);
        if record.get("kind").and_then(Value::as_str) != Some("file") {
            records.push(Value::Object(record));
            continue;
        }
        let Some((path, selected)) = path.and_then(|path| changelists.get_key_value(path)) else {
            records.push(Value::Object(record));
            continue;
        };
        if selected.len() == 1 {
            record.insert(
                "cl".to_owned(),
                Value::String(selected.iter().next().unwrap().clone()),
            );
            records.push(Value::Object(record));
            continue;
        }
        for cl in selected {
            let detail = providers
                .get_file(path, cl)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| format!("review file {path} in {cl} has no detail provider"))?;
            let file = detail
                .into_iter()
                .find(|entry| entry.get("kind").and_then(Value::as_str) == Some("file"))
                .ok_or_else(|| format!("review file {path} in {cl} has no detail record"))?;
            records.push(Value::Object(file));
        }
    }
    Ok(records)
}

fn current_records(
    providers: Option<&ReviewProviders>,
    offline_records: Option<&[Value]>,
) -> Result<Vec<Value>, String> {
    match offline_records {
        Some(records) => Ok(records.to_vec()),
        None => live_records(providers.ok_or("soda: VDiff providers are unavailable")?),
    }
}

fn pending_navigation(session_dir: &Path) -> Result<Option<Value>, String> {
    let path = session_dir.join("runtime").join("command.json");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot read review navigation: {error}")),
    };
    let command: Value = serde_json::from_str(&text)
        .map_err(|error| format!("invalid review navigation: {error}"))?;
    let status = command.get("status").and_then(Value::as_str);
    if !matches!(status, Some("pending" | "accepted")) {
        return Ok(None);
    }
    if command.get("type").and_then(Value::as_str) != Some("navigate")
        || command
            .get("id")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        || command
            .pointer("/target/file")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
    {
        return Err("invalid pending review navigation command".to_owned());
    }
    Ok(Some(command))
}

fn worktree_event(paths: &[std::path::PathBuf], repo_root: &Path, workspace_dir: &Path) -> bool {
    paths.iter().any(|path| {
        if let Ok(relative) = path.strip_prefix(repo_root) {
            let mut components = relative.components();
            return match components.next() {
                Some(Component::Normal(name)) if name == ".git" => false,
                Some(Component::Normal(name)) if name == ".sd" => {
                    // Session and lock writes must not trigger their own live reloads.
                    !matches!(components.next(), Some(Component::Normal(name)) if name == "review" || name == "locks")
                }
                Some(_) => true,
                None => false,
            };
        }
        path.strip_prefix(workspace_dir)
            .ok()
            .and_then(|relative| relative.components().next())
            .is_some_and(|component| {
                !matches!(component, Component::Normal(name) if name == "review" || name == "locks")
            })
    })
}

fn review_query(request: &Request) -> Result<BTreeMap<String, String>, String> {
    let url = Url::parse(&format!("http://127.0.0.1{}", request.url()))
        .map_err(|error| format!("invalid review request URL: {error}"))?;
    let mut fields = BTreeMap::new();
    for (key, value) in url.query_pairs() {
        fields
            .entry(key.into_owned())
            .or_insert_with(|| value.into_owned());
    }
    Ok(fields)
}

fn idle_expired(armed: bool, last_seen: Instant, now: Instant) -> bool {
    armed && now.duration_since(last_seen) >= REVIEW_IDLE_GRACE
}

fn note_error(error: ReviewThreadError) -> (u16, String) {
    let status = match error {
        ReviewThreadError::InvalidInput(_) => 400,
        ReviewThreadError::NotFound => 404,
        ReviewThreadError::Conflict | ReviewThreadError::State => 409,
        _ => 500,
    };
    (status, error.to_string())
}

fn review_note(
    action: &Value,
    workspace_dir: &Path,
    session_id: &str,
) -> Result<Value, (u16, String)> {
    let object = action
        .as_object()
        .ok_or((400, "review note must be a JSON object".to_owned()))?;
    let kind = object
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("note");
    let body = object
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let task_id = object
        .get("taskId")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty());
    let actor = object
        .get("actor")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let task = match kind {
        "note" => {
            if body.is_empty() {
                return Err((400, "note body is required".to_owned()));
            }
            let anchor = ["file", "line", "hunkId"]
                .into_iter()
                .filter_map(|name| {
                    object
                        .get(name)
                        .map(|value| (name.to_owned(), value.clone()))
                })
                .collect();
            post_review_task(PostReviewTaskInput {
                workspace_dir: workspace_dir.to_path_buf(),
                session_id: session_id.to_owned(),
                body: body.to_owned(),
                task_id: task_id.map(str::to_owned),
                actor,
                anchor: normalize_review_task_anchor(Some(Value::Object(anchor)))
                    .map_err(note_error)?,
                now: None,
            })
        }
        "resolve" | "abandon" => {
            let task_id =
                task_id.ok_or((400, "taskId is required for resolve/abandon".to_owned()))?;
            let input = TaskMutationInput {
                workspace_dir: workspace_dir.to_path_buf(),
                session_id: session_id.to_owned(),
                task_id: task_id.to_owned(),
                actor,
                message: (!body.is_empty()).then(|| body.to_owned()),
                reason: None,
                if_match_rev: None,
                now: None,
            };
            if kind == "resolve" {
                resolve_review_task(input)
            } else {
                abandon_review_task(input)
            }
        }
        _ => {
            return Err((
                400,
                "note action must be note, resolve, or abandon".to_owned(),
            ))
        }
    }
    .map_err(note_error)?;
    let session = review_sessions::read_review_session(workspace_dir, session_id)
        .map_err(|error| (500, error.to_string()))?
        .ok_or((
            500,
            "review session vanished after note mutation".to_owned(),
        ))?;
    let thread_rev = crate::task_journal::review_thread_revision(workspace_dir, session_id)
        .map_err(|error| (500, error.to_string()))?;
    Ok(json!({
        "taskId": task.task_id,
        "threadId": task.thread_id,
        "status": task.status,
        "state": task.state,
        "queue": task.queue,
        "body": task.body,
        "messages": task.messages,
        "anchor": task.anchor,
        "openTaskCount": session.manifest.open_task_count,
        "rev": session.manifest.rev,
        "threadRev": thread_rev,
        "sessionId": session_id,
    }))
}

pub fn run(
    working_dir: &Path,
    readiness: &mut impl Write,
    ready_path: Option<&Path>,
    mode: ReviewVdiffWorkerMode,
) -> Result<(), String> {
    let history_mode = matches!(&mode, ReviewVdiffWorkerMode::History { .. });
    let (options, active_source, offline_records) = match mode {
        ReviewVdiffWorkerMode::WorkingTree => {
            let (options, initialized) = crate::review_tdiff::provider_options(working_dir)
                .map_err(|error| error.to_string())?;
            if !initialized {
                return Err("soda: native VDiff requires an initialized Soda workspace.".to_owned());
            }
            (options, ReviewActiveSource::WorkingTree, None)
        }
        ReviewVdiffWorkerMode::History { depth } => {
            let (mut options, initialized) = crate::review_tdiff::provider_options(working_dir)
                .map_err(|error| error.to_string())?;
            if !initialized {
                return Err("soda: native VDiff requires an initialized Soda workspace.".to_owned());
            }
            options.ellipsis_alias = true;
            options.history_depth = depth;
            (options, ReviewActiveSource::HistoryWorkingSet, None)
        }
        ReviewVdiffWorkerMode::Source { args } => {
            let request = crate::review_tdiff::parse_request(&args)
                .map_err(|error| error.to_string().replace("soda: tdiff", "soda: vdiff"))?;
            if request
                .target
                .as_deref()
                .is_some_and(|target| target.to_ascii_lowercase().ends_with(".dpk"))
            {
                let captured = crate::review_captured::resolve_offline_review_source(
                    "vdiff",
                    request.target.as_deref(),
                    &request.source,
                    None,
                    working_dir,
                )
                .map_err(|error| error.to_string())?
                .ok_or("soda: no offline DPK review source was resolved")?;
                let active_source = ReviewActiveSource::from_resolved(captured.source.as_ref());
                let home_dir =
                    crate::config::platform_home_dir().map_err(|error| error.to_string())?;
                let mut options =
                    ReviewProviderOptions::for_repository(working_dir, home_dir, "offline");
                options.resolved_source = captured.source;
                return run_with_source(
                    working_dir,
                    readiness,
                    ready_path,
                    RunWithSourceOptions {
                        history_mode,
                        options,
                        active_source,
                        offline_records: Some(captured.records),
                        captured_input: false,
                    },
                );
            }
            let (mut options, active_source) =
                crate::review_tdiff::provider_options_for_request(working_dir, &request)
                    .map_err(|error| error.to_string().replace("soda: tdiff", "soda: vdiff"))?;
            if options.resolved_source.is_none() {
                let state = crate::review_tdiff::read_source_state(&options)
                    .map_err(|error| error.to_string().replace("soda: tdiff", "soda: vdiff"))?;
                options.resolved_source = crate::review_source::resolve_review_source(
                    request.target.as_deref(),
                    &request.source,
                    &state,
                );
            }
            (options, active_source, None)
        }
        ReviewVdiffWorkerMode::Captured { path } => {
            let records = load_captured_records(&path)?;
            let home_dir = crate::config::platform_home_dir().map_err(|error| error.to_string())?;
            let options = ReviewProviderOptions::for_repository(working_dir, home_dir, "offline");
            return run_with_source(
                working_dir,
                readiness,
                ready_path,
                RunWithSourceOptions {
                    history_mode,
                    options,
                    active_source: ReviewActiveSource::Captured,
                    offline_records: Some(records),
                    captured_input: true,
                },
            );
        }
    };
    run_with_source(
        working_dir,
        readiness,
        ready_path,
        RunWithSourceOptions {
            history_mode,
            options,
            active_source,
            offline_records,
            captured_input: false,
        },
    )
}

fn run_with_source(
    working_dir: &Path,
    readiness: &mut impl Write,
    ready_path: Option<&Path>,
    source: RunWithSourceOptions,
) -> Result<(), String> {
    let RunWithSourceOptions {
        history_mode,
        options,
        active_source,
        offline_records,
        captured_input,
    } = source;
    let offline_mode = offline_records.is_some();
    let providers = (!offline_mode).then(|| create_vdiff_providers(options.clone()));
    let records = current_records(providers.as_ref(), offline_records.as_deref())?;
    let watcher = if offline_mode {
        None
    } else {
        let mut roots = vec![options.repo_root.clone()];
        if !options.workspace_dir.starts_with(&options.repo_root) {
            roots.push(options.workspace_dir.clone());
        }
        let watcher = watch_review_paths(&roots).map_err(|error| error.to_string())?;
        if let Some(error) = watcher.setup_errors().first() {
            return Err(format!(
                "cannot watch review root {}: {}",
                error.root.display(),
                error.error
            ));
        }
        Some(watcher)
    };
    let watching = watcher.is_some();
    let mut live_revision = 0_u64;
    let server = Server::http("127.0.0.1:0")
        .map_err(|error| format!("cannot bind VDiff loopback listener: {error}"))?;
    let port = server
        .server_addr()
        .to_ip()
        .ok_or("VDiff listener is not a TCP address")?
        .port();
    let token = Uuid::new_v4().simple().to_string();
    let session_id = format!("vdiff-worker-{}", std::process::id());
    let url = format!("http://127.0.0.1:{port}/?token={token}");
    let now = review_sessions::current_timestamp().map_err(|error| error.to_string())?;
    let mut runtime = ReviewSessionRuntimeInput::new(
        ReviewRuntimeKind::VdiffWorker,
        std::process::id(),
        &now,
        &now,
    );
    runtime.url = Some(url.clone());
    runtime.capabilities.push("navigate".to_owned());
    let bound = if offline_mode {
        None
    } else {
        Some(
            review_sessions::try_bind_review_session(BindReviewSessionInput {
                session_id: session_id.clone(),
                surface: ReviewSessionSurface::Vdiff,
                cwd: working_dir.to_path_buf(),
                repo_root_hint: Some(options.repo_root.clone()),
                runtime,
                records: Some(records),
                open_task_count: 0,
                title: None,
                now: Some(now),
                generated_at: None,
            })
            .map_err(|error| error.to_string())?
            .ok_or("soda: native VDiff could not bind a review session")?,
        )
    };
    let serving = (|| -> Result<(), String> {
        let message = json!({
            "ok": true,
            "url": url,
            "sessionId": bound.as_ref().map(|bound| bound.session_id.as_str()),
        })
        .to_string();
        if let Some(ready_path) = ready_path {
            let temporary = ready_path.with_extension("json.tmp");
            fs::write(&temporary, &message)
                .map_err(|error| format!("could not write worker readiness: {error}"))?;
            fs::rename(&temporary, ready_path)
                .map_err(|error| format!("could not publish worker readiness: {error}"))?;
        } else {
            writeln!(readiness, "{message}")
                .map_err(|error| format!("could not send worker readiness: {error}"))?;
            readiness
                .flush()
                .map_err(|error| format!("could not flush worker readiness: {error}"))?;
        }

        let mut armed = false;
        let mut last_seen = Instant::now();
        loop {
            let Some(request) = server
                .recv_timeout(REVIEW_IDLE_CHECK)
                .map_err(|error| format!("cannot receive review request: {error}"))?
            else {
                if idle_expired(armed, last_seen, Instant::now()) {
                    break;
                }
                continue;
            };
            let (path, _) = request.url().split_once('?').unwrap_or((request.url(), ""));
            let method = request.method().clone();
            let auth = authorized(request.url(), &token);
            if auth && path != "/healthz" && path != "/shutdown" {
                armed = true;
                last_seen = Instant::now();
            }
            match (method, path) {
                (Method::Get, "/healthz") => respond(request, 200, &json!({"ok": true}))?,
                (Method::Get, "/") if !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Get, "/") => {
                    let records = current_records(providers.as_ref(), offline_records.as_deref())?;
                    if let Some(bound) = bound.as_ref() {
                        review_sessions::try_refresh_review_session_structure(
                            bound, &records, None,
                        )
                        .map_err(|error| error.to_string())?;
                    }
                    let normalized = normalize_vdiff_records(&records, None);
                    let html = if history_mode {
                        render_live_history_review_html_at_revision(
                            &normalized,
                            "sd vdiff",
                            live_revision,
                        )
                    } else {
                        render_live_review_html_at_revision(&normalized, "sd vdiff", live_revision)
                    }
                    .map_err(|error| error.to_string())?;
                    respond_html(request, html)?;
                }
                (Method::Get, "/data") if !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Get, "/data") => {
                    let records = current_records(providers.as_ref(), offline_records.as_deref())?;
                    if let Some(bound) = bound.as_ref() {
                        review_sessions::try_refresh_review_session_structure(
                            bound, &records, None,
                        )
                        .map_err(|error| error.to_string())?;
                    }
                    respond(
                        request,
                        200,
                        &json!({
                            "ok": true,
                            "data": normalize_vdiff_records(&records, None),
                            "liveRevision": live_revision,
                            "watching": watching,
                        }),
                    )?;
                }
                (Method::Get, "/sources") if history_mode && !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Get, "/sources") if history_mode => {
                    let providers = providers
                        .as_ref()
                        .ok_or("soda: VDiff history providers are unavailable")?;
                    let sources = history_sources(providers)?;
                    respond(
                        request,
                        200,
                        &json!({"ok": true, "data": history_sources_json(&sources)}),
                    )?
                }
                (Method::Get, "/source") if history_mode && !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Get, "/source") if history_mode => match review_query(&request) {
                    Ok(fields) => {
                        let id = fields.get("id").map(String::as_str).unwrap_or("");
                        let providers = providers
                            .as_ref()
                            .ok_or("soda: VDiff history providers are unavailable")?;
                        let sources = history_sources(providers)?;
                        if !sources.iter().any(|source| source.id == id) {
                            respond(
                                request,
                                200,
                                &json!({"ok": false, "error": format!("unknown source id: {id}")}),
                            )?;
                            continue;
                        }
                        match providers.get_source(id) {
                            Ok(Some(records)) => {
                                let records =
                                    records.into_iter().map(Value::Object).collect::<Vec<_>>();
                                respond(
                                    request,
                                    200,
                                    &json!({
                                        "ok": true,
                                        "data": normalize_vdiff_records(&records, None),
                                    }),
                                )?;
                            }
                            Ok(None) => respond(
                                request,
                                200,
                                &json!({"ok": false, "error": format!("no diff available for source: {id}")}),
                            )?,
                            Err(error) => respond(
                                request,
                                500,
                                &json!({"ok": false, "error": error.to_string()}),
                            )?,
                        }
                    }
                    Err(error) => respond(request, 400, &json!({"ok": false, "error": error}))?,
                },
                (Method::Get, "/file" | "/blame") if !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Get, "/file") => match review_query(&request) {
                    Ok(fields) => {
                        let path = fields.get("path").map(String::as_str).unwrap_or("");
                        let cl = fields.get("cl").map(String::as_str).unwrap_or("default");
                        if let Some(providers) = providers.as_ref() {
                            match providers.get_file(path, cl) {
                                Ok(data) => {
                                    respond(request, 200, &json!({"ok": true, "data": data}))?
                                }
                                Err(error) => respond(
                                    request,
                                    500,
                                    &json!({"ok": false, "error": error.to_string()}),
                                )?,
                            }
                        } else if captured_input {
                            respond(
                                request,
                                400,
                                &json!({"ok": false, "error": "vdiff file content is unavailable for captured input"}),
                            )?
                        } else {
                            let data = offline_records
                                .as_deref()
                                .unwrap_or_default()
                                .iter()
                                .filter(|record| {
                                    record.get("kind").and_then(Value::as_str) == Some("file")
                                        && record.get("path").and_then(Value::as_str) == Some(path)
                                })
                                .cloned()
                                .collect::<Vec<_>>();
                            respond(request, 200, &json!({"ok": true, "data": data}))?
                        }
                    }
                    Err(error) => respond(request, 400, &json!({"ok": false, "error": error}))?,
                },
                (Method::Get, "/blame") => match review_query(&request) {
                    Ok(fields) => {
                        let path = fields.get("path").map(String::as_str).unwrap_or("");
                        let cl = fields.get("cl").map(String::as_str).unwrap_or("default");
                        let side = fields
                            .get("side")
                            .map(String::as_str)
                            .unwrap_or("target")
                            .to_ascii_lowercase();
                        if !matches!(
                            side.as_str(),
                            "target" | "old" | "base" | "new" | "current" | "worktree"
                        ) {
                            respond(
                                request,
                                400,
                                &json!({"ok": false, "error": format!("unsupported blame side: {side}")}),
                            )?;
                            continue;
                        }
                        let Some(providers) = providers.as_ref() else {
                            respond(
                                request,
                                400,
                                &json!({"ok": false, "error": "vdiff blame is unavailable for this input"}),
                            )?;
                            continue;
                        };
                        match providers.get_blame(path, cl, &side) {
                            Ok(Some(entries)) => {
                                let data = entries
                                    .iter()
                                    .map(|entry| {
                                        json!({
                                            "line": entry.line,
                                            "sha": entry.sha,
                                            "author": entry.author,
                                            "email": entry.email,
                                            "date": entry.date,
                                            "summary": entry.summary,
                                        })
                                    })
                                    .collect::<Vec<_>>();
                                respond(request, 200, &json!({"ok": true, "data": data}))?
                            }
                            Ok(None) => respond(
                                request,
                                400,
                                &json!({"ok": false, "error": "vdiff blame is unavailable for this input"}),
                            )?,
                            Err(error) => respond(
                                request,
                                500,
                                &json!({"ok": false, "error": error.to_string()}),
                            )?,
                        }
                    }
                    Err(error) => respond(request, 400, &json!({"ok": false, "error": error}))?,
                },
                (Method::Get, "/live") if !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Get, "/live") => {
                    if let Some(watcher) = watcher.as_ref() {
                        match watcher.recv_timeout(Duration::from_millis(1)) {
                            Ok(event) => {
                                if worktree_event(
                                    &event.paths,
                                    &options.repo_root,
                                    &options.workspace_dir,
                                ) {
                                    live_revision += 1;
                                }
                            }
                            Err(ReviewWatchReceiveError::Timeout) => {}
                            Err(error) => {
                                respond(
                                    request,
                                    500,
                                    &json!({"ok": false, "error": format!("review watch failed: {error:?}")}),
                                )?;
                                continue;
                            }
                        }
                    }
                    let pending = match bound.as_ref() {
                        Some(bound) => pending_navigation(&bound.session_dir),
                        None => Ok(None),
                    };
                    match pending {
                        Ok(pending) => {
                            let thread_rev = if bound.is_some() {
                                crate::task_journal::review_thread_revision(
                                    &options.workspace_dir,
                                    &session_id,
                                )
                                .map_err(|error| error.to_string())?
                            } else {
                                0
                            };
                            respond(
                                request,
                                200,
                                &json!({
                                    "ok": true, "liveRevision": live_revision, "threadRev": thread_rev,
                                    "watching": watching, "pendingNavigate": pending
                                }),
                            )?
                        }
                        Err(error) => respond(request, 500, &json!({"ok": false, "error": error}))?,
                    }
                }
                (Method::Get, "/threads") if !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Get, "/threads") => {
                    if bound.is_none() {
                        respond(
                            request,
                            409,
                            &json!({"ok": false, "error": "review threads require an initialized Soda workspace"}),
                        )?;
                        continue;
                    }
                    match list_review_tasks(ListReviewTasksInput {
                        workspace_dir: options.workspace_dir.clone(),
                        session_id: session_id.clone(),
                        state: None,
                    }) {
                        Ok(threads) => {
                            let thread_rev = crate::task_journal::review_thread_revision(
                                &options.workspace_dir,
                                &session_id,
                            )
                            .map_err(|error| error.to_string())?;
                            respond(
                                request,
                                200,
                                &json!({"ok": true, "data": {
                                    "threads": threads, "threadRev": thread_rev, "sessionId": session_id,
                                }}),
                            )?
                        }
                        Err(error) => respond(
                            request,
                            500,
                            &json!({"ok": false, "error": error.to_string()}),
                        )?,
                    }
                }
                (Method::Post, "/note") if !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Post, "/note") => {
                    if bound.is_none() {
                        respond(
                            request,
                            409,
                            &json!({"ok": false, "error": "review notes require an initialized Soda workspace"}),
                        )?;
                        continue;
                    }
                    let mut request = request;
                    let mut body = Vec::new();
                    request
                        .as_reader()
                        .read_to_end(&mut body)
                        .map_err(|error| format!("cannot read review note: {error}"))?;
                    match serde_json::from_slice::<Value>(&body) {
                        Ok(note) => match review_note(&note, &options.workspace_dir, &session_id) {
                            Ok(data) => respond(request, 200, &json!({"ok": true, "data": data}))?,
                            Err((status, error)) => {
                                respond(request, status, &json!({"ok": false, "error": error}))?
                            }
                        },
                        Err(error) => respond(
                            request,
                            400,
                            &json!({"ok": false, "error": format!("invalid review note JSON: {error}")}),
                        )?,
                    }
                }
                (Method::Post, "/navigate") if !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Post, "/navigate") => {
                    let Some(bound) = bound.as_ref() else {
                        respond(
                            request,
                            409,
                            &json!({"ok": false, "error": "review navigation requires an initialized Soda workspace"}),
                        )?;
                        continue;
                    };
                    let mut request = request;
                    let mut body = Vec::new();
                    request
                        .as_reader()
                        .read_to_end(&mut body)
                        .map_err(|error| format!("cannot read review navigation: {error}"))?;
                    match serde_json::from_slice::<Value>(&body) {
                        Ok(message) if message.get("ack") == Some(&Value::Bool(true)) => {
                            let id = message.get("id").and_then(Value::as_str).unwrap_or("");
                            let status = match message.get("status").and_then(Value::as_str) {
                                Some("applied") => Some(ReviewNavigationAckStatus::Applied),
                                Some("failed") => Some(ReviewNavigationAckStatus::Failed),
                                _ => None,
                            };
                            if id.is_empty() || status.is_none() {
                                respond(
                                    request,
                                    400,
                                    &json!({"ok": false, "error": "navigate ack requires id and applied|failed status"}),
                                )?;
                                continue;
                            }
                            let error = message
                                .get("error")
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                            let now = review_sessions::current_timestamp()
                                .map_err(|error| error.to_string())?;
                            match acknowledge_review_navigation(
                                &bound.session_dir,
                                id,
                                status.expect("checked above"),
                                now,
                                error,
                            ) {
                                Ok(Some(_)) => respond(request, 200, &json!({"ok": true}))?,
                                Ok(None) => respond(
                                    request,
                                    409,
                                    &json!({"ok": false, "error": "navigation command no longer matches"}),
                                )?,
                                Err(error) => respond(
                                    request,
                                    500,
                                    &json!({"ok": false, "error": error.to_string()}),
                                )?,
                            }
                        }
                        Ok(command)
                            if command.get("type").and_then(Value::as_str) == Some("navigate") =>
                        {
                            match pending_navigation(&bound.session_dir) {
                                Ok(Some(pending)) if pending.get("id") == command.get("id") => {
                                    respond(request, 200, &json!({"ok": true, "data": pending}))?
                                }
                                Ok(_) => respond(
                                    request,
                                    409,
                                    &json!({"ok": false, "error": "navigation command not in session"}),
                                )?,
                                Err(error) => {
                                    respond(request, 500, &json!({"ok": false, "error": error}))?
                                }
                            }
                        }
                        _ => respond(
                            request,
                            400,
                            &json!({"ok": false, "error": "invalid review navigation JSON"}),
                        )?,
                    }
                }
                (Method::Post, "/action") if !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Post, "/action") => {
                    if offline_mode {
                        let error = active_source
                            .mutation_authority(&crate::review_source::ReviewSourceState::default())
                            .expect_err("offline VDiff input must be read-only");
                        respond(request, 409, &json!({"ok": false, "error": error.message}))?;
                        continue;
                    }
                    let action_source = match review_query(&request) {
                        Ok(fields) => match fields.get("source").filter(|id| !id.is_empty()) {
                            None if history_mode => ReviewActiveSource::HistoryWorkingSet,
                            None => active_source.clone(),
                            Some(_) if !history_mode => {
                                respond(
                                    request,
                                    400,
                                    &json!({"ok": false, "error": "vdiff source identity is unavailable outside history mode"}),
                                )?;
                                continue;
                            }
                            Some(id) => {
                                let providers = providers
                                    .as_ref()
                                    .ok_or("soda: VDiff history providers are unavailable")?;
                                let sources = history_sources(providers)?;
                                if !sources.iter().any(|source| source.id == id.as_str()) {
                                    respond(
                                        request,
                                        400,
                                        &json!({"ok": false, "error": format!("unknown source id: {id}")}),
                                    )?;
                                    continue;
                                }
                                ReviewActiveSource::HistoryCommit(id.clone())
                            }
                        },
                        Err(error) => {
                            respond(request, 400, &json!({"ok": false, "error": error}))?;
                            continue;
                        }
                    };
                    let mut request = request;
                    let mut body = Vec::new();
                    request
                        .as_reader()
                        .read_to_end(&mut body)
                        .map_err(|error| format!("cannot read review action: {error}"))?;
                    match serde_json::from_slice::<Value>(&body) {
                        Ok(action) => {
                            match ReviewApp::new(options.clone(), action_source).dispatch(&action) {
                                Ok(records) => match bound.as_ref() {
                                    None => respond(
                                        request,
                                        200,
                                        &json!({"ok": true, "data": records}),
                                    )?,
                                    Some(bound) => {
                                        match review_sessions::try_refresh_review_session_structure(
                                            bound, &records, None,
                                        ) {
                                            Ok(_) => respond(
                                                request,
                                                200,
                                                &json!({"ok": true, "data": records}),
                                            )?,
                                            Err(error) => respond(
                                                request,
                                                500,
                                                &json!({"ok": false, "error": format!("review action applied but structure refresh failed: {error}")}),
                                            )?,
                                        }
                                    }
                                },
                                Err(error) => {
                                    respond(request, 500, &json!({"ok": false, "error": error}))?
                                }
                            }
                        }
                        Err(error) => respond(
                            request,
                            400,
                            &json!({"ok": false, "error": format!("invalid review action JSON: {error}")}),
                        )?,
                    }
                }
                (Method::Post, "/shutdown") if !auth => {
                    respond(request, 403, &json!({"ok": false, "error": "forbidden"}))?
                }
                (Method::Post, "/shutdown") => {
                    respond(request, 200, &json!({"ok": true}))?;
                    break;
                }
                (_, "/sources" | "/source") if history_mode => respond(
                    request,
                    405,
                    &json!({"ok": false, "error": "method not allowed"}),
                )?,
                (
                    _,
                    "/" | "/data" | "/file" | "/blame" | "/live" | "/threads" | "/note"
                    | "/navigate" | "/action" | "/shutdown" | "/healthz",
                ) => respond(
                    request,
                    405,
                    &json!({"ok": false, "error": "method not allowed"}),
                )?,
                _ => respond(request, 404, &json!({"ok": false, "error": "not found"}))?,
            }
        }
        Ok(())
    })();
    let cleanup = review_sessions::try_dispose_bound_review_session(bound.as_ref())
        .map_err(|error| format!("could not dispose review session: {error}"));
    match (serving, cleanup) {
        (Ok(()), Ok(_)) => Ok(()),
        (Err(error), Ok(_)) => Err(error),
        (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(cleanup_error)) => Err(format!("{error}; {cleanup_error}")),
    }
}

#[cfg(test)]
mod idle_tests {
    use super::idle_expired;
    use std::time::{Duration, Instant};

    #[test]
    fn inactive_review_worker_exits_only_after_a_page_was_opened_and_the_idle_grace_elapsed() {
        let now = Instant::now();
        let last_seen = now - Duration::from_secs(90);
        assert!(idle_expired(true, last_seen, now));
        assert!(!idle_expired(false, last_seen, now));
        assert!(!idle_expired(true, now - Duration::from_secs(89), now));
    }
}
