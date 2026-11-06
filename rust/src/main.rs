use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;

use serde_json::{Map, Value};
use soda_rs::{output_to_stderr, render};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if matches!(args.as_slice(), [command, mode, ..] if command == "vdiff" && mode == "--__native-capture")
    {
        return run_native_capture(&args);
    }
    #[cfg(windows)]
    if matches!(args.as_slice(), [command, mode, ..] if command == "vdiff" && mode == "--__native-live")
    {
        return run_native_live(&args);
    }
    #[cfg(not(windows))]
    if let [command, mode, ..] = args.as_slice() {
        if command == "vdiff" && (mode == "--__native-capture" || mode == "--__native-live") {
            let kind = if mode.as_str() == "--__native-capture" {
                "captured"
            } else {
                "live"
            };
            return write_cli_output(
                soda_rs::CliOutput {
                    exit_code: 1,
                    stdout: serde_json::json!({
                        "ok": false,
                        "command": "vdiff",
                        "error": soda_rs::review_vdiff::native_requires_windows(kind),
                    })
                    .to_string(),
                    stderr: String::new(),
                },
                true,
            );
        }
    }
    if matches!(args.as_slice(), [command, worker, ..] if command == "vdiff" && worker == "--__vdiff-worker")
    {
        let mut ready_path = None;
        let mut history_depth = None;
        let mut source_args = Vec::new();
        let mut capture_path = None;
        let mut index = 2;
        while index < args.len() {
            match args[index].as_str() {
                "--__ready-file" if ready_path.is_none() => {
                    index += 1;
                    let Some(path) = args.get(index) else {
                        eprintln!("sd vdiff worker: missing ready file path");
                        return ExitCode::from(1);
                    };
                    ready_path = Some(std::path::PathBuf::from(path));
                }
                "--__history-depth" => {
                    index += 1;
                    let Some(depth) = args
                        .get(index)
                        .and_then(|value| value.parse::<usize>().ok())
                    else {
                        eprintln!("sd vdiff worker: invalid history depth");
                        return ExitCode::from(1);
                    };
                    history_depth = Some(depth);
                }
                "--__source-arg" => {
                    index += 1;
                    let Some(argument) = args.get(index) else {
                        eprintln!("sd vdiff worker: missing source argument");
                        return ExitCode::from(1);
                    };
                    source_args.push(argument.clone());
                }
                "--__capture-file" if capture_path.is_none() => {
                    index += 1;
                    let Some(path) = args.get(index) else {
                        eprintln!("sd vdiff worker: missing capture file path");
                        return ExitCode::from(1);
                    };
                    capture_path = Some(std::path::PathBuf::from(path));
                }
                argument => {
                    eprintln!("sd vdiff worker: unsupported private argument {argument}");
                    return ExitCode::from(1);
                }
            }
            index += 1;
        }
        let mode = match (history_depth, source_args.is_empty(), capture_path) {
            (Some(depth), true, None) => {
                soda_rs::review_vdiff_worker::ReviewVdiffWorkerMode::History { depth }
            }
            (None, false, None) => {
                soda_rs::review_vdiff_worker::ReviewVdiffWorkerMode::Source { args: source_args }
            }
            (None, true, Some(path)) => {
                soda_rs::review_vdiff_worker::ReviewVdiffWorkerMode::Captured { path }
            }
            (None, true, None) => soda_rs::review_vdiff_worker::ReviewVdiffWorkerMode::WorkingTree,
            _ => {
                eprintln!(
                    "sd vdiff worker: history, source, and capture arguments cannot be combined"
                );
                return ExitCode::from(1);
            }
        };
        return run_vdiff_worker(ready_path, mode);
    }
    if args
        .iter()
        .take_while(|argument| argument.as_str() != "--")
        .any(|argument| argument == "-h")
    {
        let write_to_stderr = output_to_stderr(&args);
        return write_cli_output(render(args), write_to_stderr);
    }
    if args.first().is_some_and(|command| command == "vdiff")
        && !soda_rs::review_vdiff::is_static_export_request(&args[1..])
        && args[1..].iter().any(|argument| argument == "-i")
    {
        return run_vdiff_stdin(&args[1..]);
    }
    if args.first().is_some_and(|command| command == "tdiff") {
        return run_tdiff(&args[1..]);
    }
    if matches!(args.as_slice(), [command, subcommand] if command == "review" && subcommand == "mcp")
    {
        return run_review_mcp();
    }

    fn run_vdiff_worker(
        ready_path: Option<std::path::PathBuf>,
        mode: soda_rs::review_vdiff_worker::ReviewVdiffWorkerMode,
    ) -> ExitCode {
        let working_dir = match std::env::current_dir() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("sd vdiff worker: cannot determine the working directory: {error}");
                return ExitCode::from(1);
            }
        };
        if let Err(error) = soda_rs::review_vdiff_worker::run(
            &working_dir,
            &mut io::stdout().lock(),
            ready_path.as_deref(),
            mode,
        ) {
            eprintln!("sd vdiff worker: {error}");
            return ExitCode::from(1);
        }
        ExitCode::SUCCESS
    }

    let write_to_stderr = output_to_stderr(&args);
    match soda_rs::render_with_progress(args) {
        Ok(output) => write_cli_output(output, write_to_stderr),
        Err(error) => write_output(soda_rs::CliOutput {
            stdout: String::new(),
            stderr: format!("soda: could not display progress: {error}\n"),
            exit_code: 1,
        }),
    }
}

#[cfg(windows)]
fn run_native_capture(args: &[String]) -> ExitCode {
    let result = (|| -> Result<(), String> {
        let [_, _, capture, ready] = args else {
            return Err("native captured viewer requires capture and readiness paths".to_owned());
        };
        let bytes = std::fs::read(capture).map_err(|error| error.to_string())?;
        let records: Vec<Value> =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        let files = records
            .iter()
            .filter(|record| record["kind"] == "file" || record["kind"] == "merge")
            .map(soda_rs::review_display::project_captured_file)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        let identities = records
            .iter()
            .filter(|record| record["kind"] == "file" || record["kind"] == "merge")
            .map(|record| {
                (
                    record["path"].as_str().unwrap_or_default().to_owned(),
                    record["cl"].as_str().unwrap_or("default").to_owned(),
                )
            })
            .collect();
        soda_windows_ui::run_captured(
            files,
            identities,
            || {
                let data = serde_json::to_vec(&serde_json::json!({
                    "ok":true, "viewerPid":std::process::id(),
                }))
                .map_err(|error| error.to_string())?;
                let temporary = std::path::Path::new(ready).with_extension("tmp");
                std::fs::write(&temporary, data).map_err(|error| error.to_string())?;
                std::fs::rename(temporary, ready).map_err(|error| error.to_string())
            },
            |message| {
                // The launcher owns the child's stderr file (native-*.log).
                // Keep native diagnostics on that durable production channel.
                let event = if message.starts_with("native UIA GetText:") {
                    "text-boundary"
                } else if message.starts_with("native live-observe:") {
                    "live-observe"
                } else if message.starts_with("native action:") {
                    "native-action"
                } else {
                    "renderer-recovery"
                };
                let result = write_cli_output(
                    soda_rs::CliOutput {
                        exit_code: 0,
                        stdout: format!(
                            "{}\n",
                            serde_json::json!({
                                "command": "vdiff", "event": event, "message": message,
                            })
                        ),
                        stderr: String::new(),
                    },
                    true,
                );
                if result == ExitCode::SUCCESS {
                    Ok(())
                } else {
                    Err("writing native diagnostic to owned stderr failed".to_owned())
                }
            },
        )
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => write_cli_output(
            soda_rs::CliOutput {
                exit_code: 1,
                stdout: serde_json::json!({
                    "ok":false, "command":"vdiff", "error":error,
                })
                .to_string(),
                stderr: String::new(),
            },
            true,
        ),
    }
}

#[cfg(windows)]
fn run_native_live(args: &[String]) -> ExitCode {
    let result = (|| -> Result<(), String> {
        if args.len() < 3 {
            return Err("native live viewer requires a readiness path".to_owned());
        }
        let ready = &args[2];
        let source = &args[3..];
        let working_dir = std::env::current_dir().map_err(|error| error.to_string())?;
        let write_ready = |value: Value| -> Result<(), String> {
            let data = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
            let temporary = std::path::Path::new(ready).with_extension("tmp");
            std::fs::write(&temporary, data).map_err(|error| error.to_string())?;
            std::fs::rename(temporary, ready).map_err(|error| error.to_string())
        };
        let fail_ready = |message: String| -> Result<(), String> {
            let _ = write_ready(serde_json::json!({
                "ok": false,
                "error": message,
            }));
            Err(message)
        };
        let mut session = match soda_rs::review_native_session::NativeReviewSession::open_live(
            &working_dir,
            source,
        ) {
            Ok(session) => session,
            Err(error) => return fail_ready(error.to_string()),
        };
        if let Err(error) = session.prepare_initial_presentation() {
            return fail_ready(error.to_string());
        }
        let snapshot = session.snapshot();
        let generation = snapshot.generation;
        if generation == 0 {
            return fail_ready("live viewer requires a generation-bound snapshot".to_owned());
        }
        let Some(session_id) = snapshot.session_id.clone().filter(|id| !id.is_empty()) else {
            return fail_ready("native live viewer did not bind a review session".to_owned());
        };
        let files = match live_presentation_files(&session) {
            Ok(files) => files,
            Err(error) => return fail_ready(error),
        };
        soda_windows_ui::ensure_ui_message_queue();
        let ui_thread = soda_windows_ui::current_ui_thread();
        let ui = {
            let (commands, command_rx) = std::sync::mpsc::channel();
            let ingress_commands = commands.clone();
            let _control =
                soda_rs::review_native_control::NativeReviewControl::start(move |request| {
                    let (reply, result) = std::sync::mpsc::channel();
                    ingress_commands
                        .send(soda_windows_ui::SourceLiveCommand::AgentRequest { request, reply })
                        .map_err(|error| error.to_string())?;
                    result.recv().map_err(|error| {
                        format!("native review actor response unavailable: {error}")
                    })?
                })?;
            session
                .set_control_url(_control.url.clone())
                .map_err(|error| error.to_string())?;
            let initial = soda_ui_contract::ViewerAdopt {
                generation,
                loading: false,
                error: None,
                files: files.clone(),
                selected: live_selected_index(&snapshot),
                destination_line: None,
                navigation_command_id: None,
                active_file_identity: None,
                file_identities: Vec::new(),
            }
            .with_identities(
                snapshot.selected.clone(),
                snapshot
                    .files
                    .iter()
                    .map(|file| (file.path.clone(), file.cl.clone()))
                    .collect(),
            )?;
            let pending =
                std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::from([
                    wrap_source_adopt(&session, initial),
                ])));
            soda_windows_ui::wake_ui_thread(ui_thread)?;
            let worker_pending = pending.clone();
            let worker = std::thread::Builder::new()
                .name("soda-native-live-history".to_owned())
                .spawn(move || {
                    live_history_source_worker(session, command_rx, worker_pending, ui_thread)
                })
                .map_err(|error| error.to_string())?;
            let ui = soda_windows_ui::run_live_sources_supervised(
                files,
                generation,
                || {
                    write_ready(serde_json::json!({
                        "ok": true,
                        "viewerPid": std::process::id(),
                        "sessionId": session_id,
                    }))
                },
                |message| {
                    let event = if message.starts_with("native UIA GetText:") {
                        "text-boundary"
                    } else if message.starts_with("native live-observe:") {
                        "live-observe"
                    } else if message.starts_with("native action:") {
                        "native-action"
                    } else {
                        "renderer-recovery"
                    };
                    let result = write_cli_output(
                        soda_rs::CliOutput {
                            exit_code: 0,
                            stdout: format!(
                                "{}\n",
                                serde_json::json!({
                                    "command": "vdiff", "event": event, "message": message,
                                })
                            ),
                            stderr: String::new(),
                        },
                        true,
                    );
                    if result == ExitCode::SUCCESS {
                        Ok(())
                    } else {
                        Err("writing native diagnostic to owned stderr failed".to_owned())
                    }
                },
                soda_windows_ui::SourceRuntime {
                    generation,
                    commands: commands.clone(),
                    pending,
                    active_file_identity: snapshot.selected.clone(),
                    file_identities: snapshot
                        .files
                        .iter()
                        .map(|file| (file.path.clone(), file.cl.clone()))
                        .collect(),
                    sources: snapshot
                        .sources
                        .iter()
                        .map(|source| (source.id.clone(), source.label.clone()))
                        .collect(),
                    source_identity: live_source_identity_for_ui(&snapshot.source_identity),
                    bound_oid: snapshot.bound_history_oid.clone(),
                    binding_revision: snapshot.binding_revision,
                    inventory_revision: snapshot.inventory_revision,
                },
                &worker,
            );
            let _ = commands.send(soda_windows_ui::SourceLiveCommand::Shutdown);
            match worker.join() {
                Ok(Ok(())) => ui,
                Ok(Err(error)) => match ui {
                    Ok(()) => Err(error),
                    Err(ui_error) => Err(format!("{ui_error}; {error}")),
                },
                Err(_) => Err("native live source worker panicked".to_owned()),
            }
        };
        ui
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => write_cli_output(
            soda_rs::CliOutput {
                exit_code: 1,
                stdout: serde_json::json!({
                    "ok":false, "command":"vdiff", "error":error,
                })
                .to_string(),
                stderr: String::new(),
            },
            true,
        ),
    }
}

#[cfg(windows)]
fn live_presentation_files(
    session: &soda_rs::review_native_session::NativeReviewSession,
) -> Result<Vec<soda_ui_contract::TextFile>, String> {
    let snapshot = session.snapshot();
    let mut files = Vec::new();
    for file in &snapshot.files {
        let selected = snapshot
            .selected
            .as_ref()
            .is_some_and(|(path, cl)| path == &file.path && cl == &file.cl);
        if selected {
            if let Some(record) = session
                .hydrate_selected(snapshot.generation)
                .map_err(|error| error.to_string())?
            {
                files.push(
                    soda_rs::review_display::project_captured_file(&record)
                        .map_err(|error| error.to_string())?,
                );
                continue;
            }
        }
        files.push(
            soda_rs::review_display::project_captured_file(&serde_json::json!({
                "kind": "file",
                "path": file.path,
            }))
            .map_err(|error| error.to_string())?,
        );
    }
    Ok(files)
}

#[cfg(windows)]
fn live_publish_history_snapshot(
    session: &soda_rs::review_native_session::NativeReviewSession,
    pending: &std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>,
    >,
    ui_thread: u32,
    last_adopt: &mut soda_ui_contract::ViewerAdopt,
    error: Option<String>,
) -> Result<(), String> {
    let snapshot = session.snapshot();
    let files = live_presentation_files(session)?;
    let adopt = soda_ui_contract::ViewerAdopt {
        generation: snapshot.generation.max(1),
        loading: false,
        error: error.or(snapshot.error.clone()),
        files,
        selected: live_selected_index(&snapshot),
        destination_line: None,
        navigation_command_id: None,
        active_file_identity: None,
        file_identities: Vec::new(),
    }
    .with_identities(
        snapshot.selected.clone(),
        snapshot
            .files
            .iter()
            .map(|file| (file.path.clone(), file.cl.clone()))
            .collect(),
    )?;
    *last_adopt = adopt.clone();
    publish_source_adopts(pending, ui_thread, [wrap_source_adopt(session, adopt)])
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum LiveHistoryCandidate {
    History,
    Refresh,
    Restore,
}

#[cfg(windows)]
fn live_prepare_drain_commit_history(
    session: &mut soda_rs::review_native_session::NativeReviewSession,
    commands: &std::sync::mpsc::Receiver<soda_windows_ui::SourceLiveCommand>,
    pending: &std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>,
    >,
    ui_thread: u32,
    last_adopt: &mut soda_ui_contract::ViewerAdopt,
    mut candidate: LiveHistoryCandidate,
) -> Result<bool, String> {
    use soda_windows_ui::SourceLiveCommand;
    let mut extras = Vec::new();
    loop {
        let staged = match candidate {
            LiveHistoryCandidate::History => session.prepare_pending_history_source(),
            LiveHistoryCandidate::Refresh => session.prepare_refresh(),
            LiveHistoryCandidate::Restore => session.prepare_restore_working_set(),
        };
        let mut shutdown = false;
        let mut next_candidate = None;
        let mut command_error = None;
        loop {
            match commands.try_recv() {
                Ok(SourceLiveCommand::Shutdown) => {
                    shutdown = true;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    shutdown = true;
                    break;
                }
                Ok(SourceLiveCommand::RequestHistory { oid, .. }) => {
                    match session.request_history_source(&oid) {
                        Ok(()) => next_candidate = Some(LiveHistoryCandidate::History),
                        Err(error) => command_error = Some(error.to_string()),
                    }
                }
                Ok(SourceLiveCommand::RestoreWorkingSet { .. }) => {
                    session
                        .request_working_set_source()
                        .map_err(|error| error.to_string())?;
                    next_candidate = Some(LiveHistoryCandidate::Restore);
                }
                Ok(other) => extras.push(other),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
        }
        if shutdown {
            return Ok(false);
        }
        if let Some(next_candidate) = next_candidate {
            candidate = next_candidate;
            continue;
        }
        if let Err(error) = staged {
            live_publish_history_snapshot(
                session,
                pending,
                ui_thread,
                last_adopt,
                Some(error.to_string()),
            )?;
            for extra in extras.drain(..) {
                if !live_history_handle_command(
                    session, extra, commands, pending, ui_thread, last_adopt,
                )? {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        let committed = match candidate {
            LiveHistoryCandidate::History => session.commit_prepared_history_source(),
            LiveHistoryCandidate::Refresh => session.commit_prepared_refresh(),
            LiveHistoryCandidate::Restore => session.commit_prepared_working_set(),
        };
        match committed {
            Ok(()) => {
                live_publish_history_snapshot(
                    session,
                    pending,
                    ui_thread,
                    last_adopt,
                    command_error,
                )?;
            }
            Err(error) => {
                live_publish_history_snapshot(
                    session,
                    pending,
                    ui_thread,
                    last_adopt,
                    Some(error.to_string()),
                )?;
            }
        }
        for extra in extras {
            if !live_history_handle_command(
                session, extra, commands, pending, ui_thread, last_adopt,
            )? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
}

#[cfg(windows)]
fn live_restore_history_snapshot(
    session: &mut soda_rs::review_native_session::NativeReviewSession,
    commands: &std::sync::mpsc::Receiver<soda_windows_ui::SourceLiveCommand>,
    pending: &std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>,
    >,
    ui_thread: u32,
    last_adopt: &mut soda_ui_contract::ViewerAdopt,
) -> Result<bool, String> {
    session
        .request_working_set_source()
        .map_err(|error| error.to_string())?;
    live_prepare_drain_commit_history(
        session,
        commands,
        pending,
        ui_thread,
        last_adopt,
        LiveHistoryCandidate::Restore,
    )
}

#[cfg(windows)]
fn live_source_snapshot_adopt(
    session: &soda_rs::review_native_session::NativeReviewSession,
    generation: u64,
    error: Option<String>,
) -> Result<soda_ui_contract::ViewerAdopt, String> {
    let snapshot = session.snapshot();
    let selected = live_selected_index(&snapshot);
    soda_ui_contract::ViewerAdopt {
        generation: generation.max(snapshot.generation).max(1),
        loading: false,
        error,
        files: live_presentation_files(session)?,
        selected,
        destination_line: None,
        navigation_command_id: None,
        active_file_identity: None,
        file_identities: Vec::new(),
    }
    .with_identities(
        snapshot.selected.clone(),
        snapshot
            .files
            .iter()
            .map(|file| (file.path.clone(), file.cl.clone()))
            .collect(),
    )
}

#[cfg(windows)]
fn live_select_source_adopt(
    session: &mut soda_rs::review_native_session::NativeReviewSession,
    generation: u64,
    source_identity: soda_windows_ui::SourceIdentity,
    file_identity: Option<(String, String)>,
    binding_revision: u64,
    inventory_revision: u64,
) -> Result<soda_ui_contract::ViewerAdopt, String> {
    let source_identity = live_source_identity_from_ui(source_identity);
    let Some((path, cl)) = file_identity else {
        return live_source_snapshot_adopt(
            session,
            generation,
            Some("soda: native vdiff select has no canonical file identity.".to_owned()),
        );
    };
    match session
        .select_source_file_with_identity(
            source_identity.clone(),
            &path,
            Some(&cl),
            binding_revision,
            inventory_revision,
            generation,
        )
        .map_err(|error| error.to_string())?
    {
        soda_rs::review_native_session::SourceSelectionOutcome::Superseded => {
            live_source_snapshot_adopt(
                session,
                generation,
                Some("soda: native vdiff file selection was superseded.".to_owned()),
            )
        }
        soda_rs::review_native_session::SourceSelectionOutcome::Applied => {
            if session
                .hydrate_selected(generation)
                .map_err(|error| error.to_string())?
                .is_none()
            {
                return live_source_snapshot_adopt(
                    session,
                    generation,
                    Some("soda: native vdiff rejected stale or missing hydration.".to_owned()),
                );
            }
            let snapshot = session.snapshot();
            let selected = snapshot
                .selected
                .as_ref()
                .and_then(|(selected_path, selected_cl)| {
                    snapshot
                        .files
                        .iter()
                        .position(|file| file.path == *selected_path && file.cl == *selected_cl)
                })
                .ok_or_else(|| {
                    "soda: native vdiff selected identity is absent from its inventory.".to_owned()
                })?;
            Ok(soda_ui_contract::ViewerAdopt {
                generation: snapshot.generation,
                loading: false,
                error: None,
                files: live_presentation_files(session)?,
                selected,
                destination_line: None,
                navigation_command_id: None,
                active_file_identity: None,
                file_identities: Vec::new(),
            }
            .with_identities(
                snapshot.selected.clone(),
                snapshot
                    .files
                    .iter()
                    .map(|file| (file.path.clone(), file.cl.clone()))
                    .collect(),
            )?)
        }
    }
}

#[cfg(windows)]
fn live_history_handle_command(
    session: &mut soda_rs::review_native_session::NativeReviewSession,
    command: soda_windows_ui::SourceLiveCommand,
    commands: &std::sync::mpsc::Receiver<soda_windows_ui::SourceLiveCommand>,
    pending: &std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>,
    >,
    ui_thread: u32,
    last_adopt: &mut soda_ui_contract::ViewerAdopt,
) -> Result<bool, String> {
    match command {
        soda_windows_ui::SourceLiveCommand::Refresh => {
            live_publish_history_refresh(session, commands, pending, ui_thread, last_adopt)
        }
        soda_windows_ui::SourceLiveCommand::LoadFileBody { owner, reply } => {
            live_load_file_body(session, owner, reply, ui_thread).map(|()| true)
        }
        soda_windows_ui::SourceLiveCommand::AgentRequest { request, reply } => {
            let navigation = matches!(
                request.operation,
                soda_ui_contract::NativeAgentOperation::Navigate { .. }
            );
            let mut continue_worker = true;
            let result = (|| {
                let transition = session
                    .begin_agent_source_transition(&request)
                    .map_err(|error| error.to_string())?;
                if let Some(transition) = transition {
                    let candidate = if request.target.source_id.as_deref().unwrap_or("workingSet")
                        == "workingSet"
                    {
                        LiveHistoryCandidate::Restore
                    } else {
                        LiveHistoryCandidate::History
                    };
                    if !live_prepare_drain_commit_history(
                        session, commands, pending, ui_thread, last_adopt, candidate,
                    )? {
                        continue_worker = false;
                        return Err("native source transition cancelled by shutdown".to_owned());
                    }
                    session
                        .complete_agent_source_transition(request, transition)
                        .map_err(|error| error.to_string())
                } else {
                    session
                        .agent_request(request)
                        .map_err(|error| error.to_string())
                }
            })();
            if navigation && result.is_ok() {
                live_publish_history_navigation(session, pending, ui_thread, last_adopt)?;
            }
            if reply.send(result).is_err() {
                return Err("soda: native agent result receiver closed. Do not retry a note without checking the journal.".to_owned());
            }
            Ok(continue_worker)
        }
        soda_windows_ui::SourceLiveCommand::ReviewContext {
            owner,
            action,
            reply,
        } => live_review_context_command(session, owner, action, reply, ui_thread).map(|()| true),
        soda_windows_ui::SourceLiveCommand::FileAction {
            owner,
            context,
            action,
            reply,
        } => {
            use soda_ui_contract::{NativeActionResult, NativeFileAction};
            let inspection = action == NativeFileAction::Inspect;
            let snapshot = session.snapshot();
            let identity = live_source_identity_from_ui(owner.source_identity.clone());
            let owner_matches = session.source_owner_matches(
                &identity,
                owner.binding_revision,
                owner.inventory_revision,
            ) && snapshot.generation == owner.generation
                && snapshot.selected.as_ref()
                    == Some(&(owner.file.clone(), owner.changelist.clone()));
            let result = if !owner_matches {
                NativeActionResult::Refused(
                    "soda: native action source or file owner is stale.".to_owned(),
                )
            } else {
                match session.inspect_file_actions() {
                    Ok(current)
                        if current.old_content == owner.old_content
                            && current.new_content == owner.new_content =>
                    {
                        if action == NativeFileAction::Inspect {
                            NativeActionResult::Available(current)
                        } else if let Some(context) = context {
                            session.apply_file_action(&context, action)
                        } else {
                            NativeActionResult::Refused(
                                "soda: native action requires a confirmed target.".to_owned(),
                            )
                        }
                    }
                    Ok(_) => NativeActionResult::Refused(
                        "soda: displayed native source changed. Refresh before acting.".to_owned(),
                    ),
                    Err(error) => NativeActionResult::Refused(error.to_string()),
                }
            };
            if matches!(
                result,
                NativeActionResult::Applied(_) | NativeActionResult::AppliedRefreshError(_)
            ) {
                let error = match &result {
                    NativeActionResult::AppliedRefreshError(error) => Some(error.clone()),
                    _ => None,
                };
                let adopt =
                    live_source_snapshot_adopt(session, session.snapshot().generation, error)?;
                *last_adopt = adopt.clone();
                publish_source_adopts(pending, ui_thread, [wrap_source_adopt(session, adopt)])?;
            }
            reply
                .send(soda_windows_ui::NativeActionReply {
                    owner,
                    result,
                    inspection,
                })
                .map_err(|error| format!("soda: native action result delivery failed: {error}"))?;
            soda_windows_ui::wake_ui_thread(ui_thread).map(|()| true)
        }
        soda_windows_ui::SourceLiveCommand::Select {
            generation,
            source_identity,
            file_identity,
            binding_revision,
            inventory_revision,
            ..
        } => {
            let adopt = match live_select_source_adopt(
                session,
                generation,
                source_identity,
                file_identity,
                binding_revision,
                inventory_revision,
            ) {
                Ok(adopt) => adopt,
                Err(error) => live_source_snapshot_adopt(session, generation, Some(error))?,
            };
            *last_adopt = adopt.clone();
            publish_source_adopts(pending, ui_thread, [wrap_source_adopt(session, adopt)])
                .map(|()| true)
        }
        soda_windows_ui::SourceLiveCommand::AcknowledgeNavigation {
            command_id,
            applied,
            error,
            source_identity,
            file_identity,
            binding_revision,
            inventory_revision,
        } => {
            let identity = live_source_identity_from_ui(source_identity);
            let current_file = session.snapshot().selected;
            let owner_matches =
                session.source_owner_matches(&identity, binding_revision, inventory_revision)
                    && file_identity.as_ref().is_some_and(|(path, cl)| {
                        current_file.as_ref() == Some(&(path.clone(), cl.clone()))
                    });
            let (applied, error) = if owner_matches {
                (applied, error)
            } else {
                (
                    false,
                    Some("soda: native vdiff superseded stale navigation owner.".to_owned()),
                )
            };
            session
                .acknowledge_visible_navigation(&command_id, applied, error)
                .map(|()| true)
                .map_err(|error| error.to_string())
        }
        soda_windows_ui::SourceLiveCommand::RequestHistory { .. }
        | soda_windows_ui::SourceLiveCommand::RestoreWorkingSet { .. } => {
            Err("soda: native vdiff transition escaped the drain pipeline.".to_owned())
        }
        soda_windows_ui::SourceLiveCommand::Shutdown => Ok(false),
    }
}

#[cfg(windows)]
fn live_load_file_body(
    session: &soda_rs::review_native_session::NativeReviewSession,
    owner: soda_windows_ui::FileBodyOwner,
    reply: std::sync::mpsc::Sender<soda_windows_ui::FileBodyReply>,
    ui_thread: u32,
) -> Result<(), String> {
    let identity = live_source_identity_from_ui(owner.source_identity.clone());
    let owner_details = format!(
        " path={:?} cl={:?} source={identity:?} bindingRevision={} inventoryRevision={} expectedContentGeneration={:?} documentRequest={}",
        owner.file_identity.0,
        owner.file_identity.1,
        owner.binding_revision,
        owner.inventory_revision,
        owner.content_generation,
        owner.document_request,
    );
    let loaded = session
        .hydrate_file_with_identity(
            &owner.file_identity.0,
            &owner.file_identity.1,
            &identity,
            owner.binding_revision,
            owner.inventory_revision,
            owner.content_generation,
        )
        .map_err(|error| error.to_string())
        .and_then(|(content_generation, record)| {
            let file = soda_rs::review_display::project_captured_file(&record)
                .map_err(|error| error.to_string())?;
            if file.path != owner.file_identity.0 {
                return Err(
                    "soda: native vdiff file body projection changed the exact path.".to_owned(),
                );
            }
            Ok((content_generation, file))
        });
    let (content_generation, result) = match loaded {
        Ok((content_generation, file)) => (content_generation, Ok(file)),
        Err(error) => (session.snapshot().live.generation, Err(error)),
    };
    let snapshot = session.snapshot();
    let outcome = match result.as_ref() {
        Ok(_) => "file-body-read",
        Err(_) => "file-body-refused",
    };
    emit_live_worker_observe(
        outcome,
        content_generation,
        snapshot.selected.as_ref(),
        &snapshot.files,
        &format!(
            " fileBody={owner_details} error={:?}",
            result.as_ref().err()
        ),
    )?;
    if reply
        .send(soda_windows_ui::FileBodyReply {
            owner,
            content_generation,
            result,
        })
        .is_err()
    {
        emit_live_worker_observe(
            "file-body-reply-dropped",
            content_generation,
            snapshot.selected.as_ref(),
            &snapshot.files,
            &owner_details,
        )?;
        return Ok(());
    }
    if let Err(error) = soda_windows_ui::wake_ui_thread(ui_thread) {
        emit_live_worker_observe(
            "file-body-wake-refused",
            content_generation,
            snapshot.selected.as_ref(),
            &snapshot.files,
            &owner_details,
        )?;
        return Err(error);
    }
    Ok(())
}

#[cfg(windows)]
fn live_review_context_command(
    session: &mut soda_rs::review_native_session::NativeReviewSession,
    owner: soda_windows_ui::NativeActionOwner,
    action: soda_ui_contract::NativeContextAction,
    reply: std::sync::mpsc::Sender<soda_windows_ui::NativeContextReply>,
    ui_thread: u32,
) -> Result<(), String> {
    let snapshot = session.snapshot();
    let mutation = matches!(
        action,
        soda_ui_contract::NativeContextAction::PostNote { .. }
            | soda_ui_contract::NativeContextAction::Reply { .. }
    );
    let composer = !matches!(action, soda_ui_contract::NativeContextAction::Blame { .. });
    let identity = live_source_identity_from_ui(owner.source_identity.clone());
    let result = if snapshot.generation == owner.generation
        && snapshot.selected.as_ref() == Some(&(owner.file.clone(), owner.changelist.clone()))
        && session.source_owner_matches(&identity, owner.binding_revision, owner.inventory_revision)
    {
        session.review_context(&owner.old_content, &owner.new_content, action)
    } else {
        let result =
            Err("soda: review context owner changed. Reopen the current file context.".to_owned());
        reply
            .send(soda_windows_ui::NativeContextReply {
                owner,
                result,
                mutation,
                composer,
                applied: false,
            })
            .map_err(|error| error.to_string())?;
        return soda_windows_ui::wake_ui_thread(ui_thread);
    };
    let applied = mutation
        && (result.is_ok() || result.as_ref().is_err_and(|error| error.mutation_applied()));
    let result = result.map_err(|error| error.to_string());
    reply
        .send(soda_windows_ui::NativeContextReply {
            owner,
            result,
            mutation,
            composer,
            applied,
        })
        .map_err(|error| format!("soda: review context result delivery failed: {error}"))?;
    soda_windows_ui::wake_ui_thread(ui_thread)
}

#[cfg(windows)]
fn wrap_source_adopt(
    session: &soda_rs::review_native_session::NativeReviewSession,
    adopt: soda_ui_contract::ViewerAdopt,
) -> soda_windows_ui::SourceViewerAdopt {
    let snapshot = session.snapshot();
    soda_windows_ui::SourceViewerAdopt {
        actions_enabled: session.supports_actions(),
        navigation_row: session.pending_navigation_row(),
        merge_files: session.merge_file_actions(),
        inventory_revision: snapshot.inventory_revision,
        adopt,
        sources: snapshot
            .sources
            .iter()
            .map(|source| (source.id.clone(), source.label.clone()))
            .collect(),
        source_identity: live_source_identity_for_ui(&snapshot.source_identity),
        bound_oid: snapshot.bound_history_oid.clone(),
        pending_oid: snapshot.pending_history_oid.clone(),
        binding_revision: snapshot.binding_revision,
    }
}

#[cfg(windows)]
fn live_source_identity_for_ui(
    identity: &soda_rs::review_native_session::SourceIdentity,
) -> soda_windows_ui::SourceIdentity {
    match identity {
        soda_rs::review_native_session::SourceIdentity::WorkingSet => {
            soda_windows_ui::SourceIdentity::WorkingSet
        }
        soda_rs::review_native_session::SourceIdentity::History { oid } => {
            soda_windows_ui::SourceIdentity::History { oid: oid.clone() }
        }
        soda_rs::review_native_session::SourceIdentity::Unspecified => {
            soda_windows_ui::SourceIdentity::Unspecified
        }
    }
}

#[cfg(windows)]
fn live_source_identity_from_ui(
    identity: soda_windows_ui::SourceIdentity,
) -> soda_rs::review_native_session::SourceIdentity {
    match identity {
        soda_windows_ui::SourceIdentity::WorkingSet => {
            soda_rs::review_native_session::SourceIdentity::WorkingSet
        }
        soda_windows_ui::SourceIdentity::History { oid } => {
            soda_rs::review_native_session::SourceIdentity::History { oid }
        }
        soda_windows_ui::SourceIdentity::Unspecified => {
            soda_rs::review_native_session::SourceIdentity::Unspecified
        }
    }
}

#[cfg(windows)]
fn publish_source_adopts(
    pending: &std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>,
    >,
    ui_thread: u32,
    adopts: impl IntoIterator<Item = soda_windows_ui::SourceViewerAdopt>,
) -> Result<(), String> {
    {
        let mut queue = pending.lock().map_err(|error| error.to_string())?;
        queue.extend(adopts);
    }
    soda_windows_ui::wake_ui_thread(ui_thread)
}

#[cfg(windows)]
fn live_history_source_worker(
    mut session: soda_rs::review_native_session::NativeReviewSession,
    commands: std::sync::mpsc::Receiver<soda_windows_ui::SourceLiveCommand>,
    pending: std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>,
    >,
    ui_thread: u32,
) -> Result<(), String> {
    let mut last_generation = session.snapshot().generation.max(1);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        live_history_source_worker_loop(
            &mut session,
            &commands,
            &pending,
            ui_thread,
            &mut last_generation,
        )
    }));
    let result = match result {
        Ok(result) => result,
        Err(_) => Err("native live history source worker panicked".to_owned()),
    };
    if let Err(error) = &result {
        let fatal_message = format!("fatal: {error}");
        let mut delivered =
            live_source_snapshot_adopt(&session, last_generation, Some(fatal_message.clone()))
                .and_then(|adopt| {
                    publish_source_adopts(&pending, ui_thread, [wrap_source_adopt(&session, adopt)])
                })
                .is_ok();
        if !delivered {
            let snapshot = session.snapshot();
            let adopt = soda_ui_contract::ViewerAdopt {
                generation: last_generation.max(snapshot.generation).max(1),
                loading: false,
                error: Some(fatal_message),
                files: Vec::new(),
                selected: 0,
                destination_line: None,
                navigation_command_id: None,
                active_file_identity: None,
                file_identities: Vec::new(),
            };
            let source_adopt = soda_windows_ui::SourceViewerAdopt {
                actions_enabled: false,
                navigation_row: None,
                merge_files: Vec::new(),
                inventory_revision: snapshot.inventory_revision,
                adopt,
                sources: snapshot
                    .sources
                    .iter()
                    .map(|source| (source.id.clone(), source.label.clone()))
                    .collect(),
                source_identity: live_source_identity_for_ui(&snapshot.source_identity),
                bound_oid: snapshot.bound_history_oid.clone(),
                pending_oid: snapshot.pending_history_oid.clone(),
                binding_revision: snapshot.binding_revision,
            };
            {
                let mut queue = match pending.lock() {
                    Ok(queue) => queue,
                    Err(poisoned) => {
                        pending.clear_poison();
                        poisoned.into_inner()
                    }
                };
                queue.push_back(source_adopt);
            }
            delivered = soda_windows_ui::wake_ui_thread(ui_thread).is_ok();
        }
        if delivered {
            loop {
                match commands.recv() {
                    Ok(soda_windows_ui::SourceLiveCommand::Shutdown) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        }
    }
    let close = session.close().map_err(|error| error.to_string());
    result.and(close)
}

#[cfg(windows)]
fn live_history_source_worker_loop(
    session: &mut soda_rs::review_native_session::NativeReviewSession,
    commands: &std::sync::mpsc::Receiver<soda_windows_ui::SourceLiveCommand>,
    pending: &std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>,
    >,
    ui_thread: u32,
    last_generation: &mut u64,
) -> Result<(), String> {
    use soda_rs::review_live_watch::{
        watch_review_paths, NativeLiveWatchContext, ReviewWatchReceiveError, REVIEW_WATCH_DEBOUNCE,
    };
    use soda_windows_ui::SourceLiveCommand;
    let repo_root = session
        .repo_root()
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "soda: live native vdiff has no watch roots.".to_owned())?;
    let (git_dir, common_git_dir) = session.git_dirs().map_err(|error| error.to_string())?;
    let mut watch_roots = vec![repo_root.clone()];
    if let Some(dir) = session.session_dir() {
        watch_roots.push(dir.join("runtime"));
    }
    if git_dir.strip_prefix(&repo_root).is_err() {
        watch_roots.push(git_dir.clone());
    }
    if common_git_dir != git_dir && common_git_dir.strip_prefix(&repo_root).is_err() {
        watch_roots.push(common_git_dir.clone());
    }
    let command_path = session
        .session_dir()
        .map(|dir| dir.join("runtime").join("command.json"));
    let watch_context = NativeLiveWatchContext {
        repo_root: &repo_root,
        git_dir: Some(&git_dir),
        common_git_dir: Some(&common_git_dir),
        command_path: command_path.as_deref(),
    };
    let watcher = watch_review_paths(watch_roots).map_err(|error| error.to_string())?;
    if let Some(error) = watcher.setup_errors().first() {
        return Err(format!(
            "soda: live native vdiff could not watch {}: {}",
            error.root.display(),
            error.error
        ));
    }
    let snapshot = session.snapshot();
    let files = live_presentation_files(session)?;
    let mut last_adopt = soda_ui_contract::ViewerAdopt {
        generation: snapshot.generation.max(1),
        loading: false,
        error: None,
        files,
        selected: live_selected_index(&snapshot),
        destination_line: None,
        navigation_command_id: None,
        active_file_identity: None,
        file_identities: Vec::new(),
    }
    .with_identities(
        snapshot.selected.clone(),
        snapshot
            .files
            .iter()
            .map(|file| (file.path.clone(), file.cl.clone()))
            .collect(),
    )?;
    loop {
        // A staged refresh can also drain a body request. Poll at the actor
        // boundary so the next read cannot bypass already-ready watch work.
        match watcher.poll_ready() {
            Ok(Some(event)) => {
                if !live_handle_watch_event(
                    session,
                    event,
                    &watch_context,
                    commands,
                    pending,
                    ui_thread,
                    &mut last_adopt,
                )? {
                    break;
                }
            }
            Ok(None) => {}
            Err(ReviewWatchReceiveError::Closed) => {
                return Err("soda: live native vdiff watch closed.".to_owned());
            }
            Err(ReviewWatchReceiveError::Notify(message)) => {
                return Err(format!("soda: live native vdiff watch failed: {message}"));
            }
            Err(ReviewWatchReceiveError::Timeout) => {
                return Err("soda: nonblocking live native vdiff watch poll timed out.".to_owned());
            }
        }
        match commands.try_recv() {
            Ok(SourceLiveCommand::Shutdown) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                break
            }
            Ok(command @ SourceLiveCommand::FileAction { .. }) => {
                if !live_history_handle_command(
                    session,
                    command,
                    commands,
                    pending,
                    ui_thread,
                    &mut last_adopt,
                )? {
                    break;
                }
            }
            Ok(command @ SourceLiveCommand::ReviewContext { .. }) => {
                if !live_history_handle_command(
                    session,
                    command,
                    commands,
                    pending,
                    ui_thread,
                    &mut last_adopt,
                )? {
                    break;
                }
            }
            Ok(command @ SourceLiveCommand::AgentRequest { .. }) => {
                if !live_history_handle_command(
                    session,
                    command,
                    commands,
                    pending,
                    ui_thread,
                    &mut last_adopt,
                )? {
                    break;
                }
            }
            Ok(command @ SourceLiveCommand::LoadFileBody { .. }) => {
                if !live_history_handle_command(
                    session,
                    command,
                    commands,
                    pending,
                    ui_thread,
                    &mut last_adopt,
                )? {
                    break;
                }
            }
            Ok(SourceLiveCommand::Refresh) => {
                if !live_publish_history_refresh(
                    session,
                    commands,
                    pending,
                    ui_thread,
                    &mut last_adopt,
                )? {
                    break;
                }
            }
            Ok(SourceLiveCommand::AcknowledgeNavigation {
                command_id,
                applied,
                error,
                source_identity,
                file_identity,
                binding_revision,
                inventory_revision,
            }) => {
                let identity = live_source_identity_from_ui(source_identity);
                let current_file = session.snapshot().selected;
                let owner_matches =
                    session.source_owner_matches(&identity, binding_revision, inventory_revision)
                        && file_identity.as_ref().is_some_and(|file_identity| {
                            current_file.as_ref() == Some(file_identity)
                        });
                let (applied, error) = if owner_matches {
                    (applied, error)
                } else {
                    (
                        false,
                        Some("soda: native vdiff superseded stale navigation owner.".to_owned()),
                    )
                };
                session
                    .acknowledge_visible_navigation(&command_id, applied, error)
                    .map_err(|error| error.to_string())?;
            }
            Ok(SourceLiveCommand::Select {
                generation,
                source_identity,
                file_identity,
                binding_revision,
                inventory_revision,
                ..
            }) => {
                *last_generation = generation;
                let adopt = match live_select_source_adopt(
                    session,
                    generation,
                    source_identity,
                    file_identity,
                    binding_revision,
                    inventory_revision,
                ) {
                    Ok(adopt) => adopt,
                    Err(error) => live_source_snapshot_adopt(session, generation, Some(error))?,
                };
                last_adopt = adopt.clone();
                publish_source_adopts(pending, ui_thread, [wrap_source_adopt(session, adopt)])?;
            }
            Ok(SourceLiveCommand::RequestHistory {
                oid, generation, ..
            }) => {
                *last_generation = generation;
                if let Err(error) = session.request_history_source(&oid) {
                    live_publish_history_snapshot(
                        session,
                        pending,
                        ui_thread,
                        &mut last_adopt,
                        Some(error.to_string()),
                    )?;
                    continue;
                }
                if !live_prepare_drain_commit_history(
                    session,
                    commands,
                    pending,
                    ui_thread,
                    &mut last_adopt,
                    LiveHistoryCandidate::History,
                )? {
                    break;
                }
            }
            Ok(SourceLiveCommand::RestoreWorkingSet { generation, .. }) => {
                *last_generation = generation;
                if !live_restore_history_snapshot(
                    session,
                    commands,
                    pending,
                    ui_thread,
                    &mut last_adopt,
                )? {
                    break;
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                match watcher.recv_timeout(REVIEW_WATCH_DEBOUNCE) {
                    Ok(event) => {
                        if !live_handle_watch_event(
                            session,
                            event,
                            &watch_context,
                            commands,
                            pending,
                            ui_thread,
                            &mut last_adopt,
                        )? {
                            break;
                        }
                    }
                    Err(ReviewWatchReceiveError::Timeout) => {
                        live_publish_history_navigation(
                            session,
                            pending,
                            ui_thread,
                            &mut last_adopt,
                        )?;
                    }
                    Err(ReviewWatchReceiveError::Closed) => {
                        return Err("soda: live native vdiff watch closed.".to_owned());
                    }
                    Err(ReviewWatchReceiveError::Notify(message)) => {
                        return Err(format!("soda: live native vdiff watch failed: {message}"));
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn live_handle_watch_event(
    session: &mut soda_rs::review_native_session::NativeReviewSession,
    event: soda_rs::review_live_watch::ReviewWatchEvent,
    context: &soda_rs::review_live_watch::NativeLiveWatchContext<'_>,
    commands: &std::sync::mpsc::Receiver<soda_windows_ui::SourceLiveCommand>,
    pending: &std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>,
    >,
    ui_thread: u32,
    last_adopt: &mut soda_ui_contract::ViewerAdopt,
) -> Result<bool, String> {
    use soda_rs::review_live_watch::{classify_native_live_watch_path, NativeLiveWatchKind};
    let mut navigate = false;
    let mut refresh = false;
    for path in &event.paths {
        match classify_native_live_watch_path(path, context) {
            NativeLiveWatchKind::Navigate => navigate = true,
            NativeLiveWatchKind::Refresh => refresh = true,
            NativeLiveWatchKind::Ignore => {}
        }
    }
    if navigate {
        live_publish_history_navigation(session, pending, ui_thread, last_adopt)?;
    }
    if refresh {
        let snapshot = session.snapshot();
        emit_live_worker_observe(
            "watch-refresh",
            snapshot.generation,
            snapshot.selected.as_ref(),
            &snapshot.files,
            &format!(" paths={:?}", event.paths),
        )?;
        return live_publish_history_refresh(session, commands, pending, ui_thread, last_adopt);
    }
    Ok(true)
}

#[cfg(windows)]
fn live_publish_history_navigation(
    session: &mut soda_rs::review_native_session::NativeReviewSession,
    pending: &std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>,
    >,
    ui_thread: u32,
    last_adopt: &mut soda_ui_contract::ViewerAdopt,
) -> Result<(), String> {
    match live_navigation_adopt(session) {
        Ok(Some(adopt)) => {
            *last_adopt = adopt.clone();
            publish_source_adopts(pending, ui_thread, [wrap_source_adopt(session, adopt)])
        }
        Ok(None) => Ok(()),
        Err(error) => {
            live_publish_history_snapshot(session, pending, ui_thread, last_adopt, Some(error))
        }
    }
}

#[cfg(windows)]
fn live_publish_history_refresh(
    session: &mut soda_rs::review_native_session::NativeReviewSession,
    commands: &std::sync::mpsc::Receiver<soda_windows_ui::SourceLiveCommand>,
    pending: &std::sync::Arc<
        std::sync::Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>,
    >,
    ui_thread: u32,
    last_adopt: &mut soda_ui_contract::ViewerAdopt,
) -> Result<bool, String> {
    live_prepare_drain_commit_history(
        session,
        commands,
        pending,
        ui_thread,
        last_adopt,
        LiveHistoryCandidate::Refresh,
    )
}

#[cfg(windows)]
fn emit_live_worker_observe(
    kind: &str,
    generation: u64,
    selected: Option<&(String, String)>,
    files: &[soda_rs::review_native_session::NativeReviewInventoryFile],
    extra: &str,
) -> Result<(), String> {
    let active = match selected {
        Some((path, cl)) => format!("({path},{cl})"),
        None => "none".to_owned(),
    };
    let files = if files.is_empty() {
        "empty".to_owned()
    } else {
        files
            .iter()
            .map(|file| format!("({},{})", file.path, file.cl))
            .collect::<Vec<_>>()
            .join(";")
    };
    let message = format!(
        "native live-observe: stage=worker-{kind} pid={} hwnd=0 cmd= generation={generation} presentation=0 documentChars=0 view=unified scroll_y=0 range=none destStart=none worker={kind} active={active} files={files}{extra}",
        std::process::id(),
    );
    let written = write_cli_output(
        soda_rs::CliOutput {
            exit_code: 0,
            stdout: format!(
                "{}\n",
                serde_json::json!({
                    "command": "vdiff",
                    "event": "live-observe",
                    "message": message,
                })
            ),
            stderr: String::new(),
        },
        true,
    );
    if written == ExitCode::SUCCESS {
        Ok(())
    } else {
        Err("writing native live-observe diagnostic to owned stderr failed".to_owned())
    }
}

#[cfg(windows)]
fn live_selected_index(snapshot: &soda_rs::review_native_session::NativeReviewSnapshot) -> usize {
    snapshot
        .selected
        .as_ref()
        .and_then(|(path, cl)| {
            snapshot
                .files
                .iter()
                .position(|file| file.path == *path && file.cl == *cl)
        })
        .unwrap_or(0)
}

#[cfg(windows)]
fn live_navigation_adopt(
    session: &mut soda_rs::review_native_session::NativeReviewSession,
) -> Result<Option<soda_ui_contract::ViewerAdopt>, String> {
    let Some(snapshot) = session
        .apply_pending_navigation()
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    if snapshot.generation == 0 {
        return Ok(None);
    }
    let selected = snapshot
        .selected
        .as_ref()
        .and_then(|(path, cl)| {
            snapshot
                .files
                .iter()
                .position(|file| file.path == *path && file.cl == *cl)
        })
        .unwrap_or(0);
    let (navigation_command_id, destination_line) = session
        .pending_visible_navigation()
        .map(|(command_id, line)| (Some(command_id.clone()), *line))
        .unwrap_or((None, None));
    if let Some(error) = snapshot.error.as_ref() {
        return Ok(Some(
            soda_ui_contract::ViewerAdopt {
                generation: snapshot.generation,
                loading: false,
                error: Some(error.clone()),
                files: live_error_files(session, selected, error)?,
                selected,
                destination_line: None,
                navigation_command_id: None,
                active_file_identity: None,
                file_identities: Vec::new(),
            }
            .with_identities(
                snapshot.selected.clone(),
                snapshot
                    .files
                    .iter()
                    .map(|file| (file.path.clone(), file.cl.clone()))
                    .collect(),
            )?,
        ));
    }
    if session
        .hydrate_selected(snapshot.generation)
        .map_err(|error| error.to_string())?
        .is_none()
    {
        if let Some(command_id) = navigation_command_id.as_deref() {
            session
                .acknowledge_visible_navigation(
                    command_id,
                    false,
                    Some("soda: live native vdiff rejected stale or missing hydration.".to_owned()),
                )
                .map_err(|error| error.to_string())?;
        }
        return Ok(None);
    }
    Ok(Some(
        soda_ui_contract::ViewerAdopt {
            generation: snapshot.generation,
            loading: false,
            error: None,
            files: live_presentation_files(session)?,
            selected,
            destination_line,
            navigation_command_id,
            active_file_identity: None,
            file_identities: Vec::new(),
        }
        .with_identities(
            snapshot.selected.clone(),
            snapshot
                .files
                .iter()
                .map(|file| (file.path.clone(), file.cl.clone()))
                .collect(),
        )?,
    ))
}

#[cfg(windows)]
fn live_error_files(
    session: &soda_rs::review_native_session::NativeReviewSession,
    index: usize,
    error: &str,
) -> Result<Vec<soda_ui_contract::TextFile>, String> {
    let mut files = live_presentation_files(session)?;
    if let Some(file) = files.get_mut(index) {
        file.notice = Some(format!("Source error — {}\n{error}", file.path));
    }
    Ok(files)
}

fn run_vdiff_stdin(args: &[String]) -> ExitCode {
    let working_dir = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("sd vdiff: cannot determine the working directory: {error}");
            return ExitCode::from(1);
        }
    };
    let mut text = String::new();
    if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
        eprintln!("sd vdiff: cannot read stdin: {error}");
        return ExitCode::from(1);
    }
    write_output(soda_rs::render_vdiff_at(&working_dir, args, Some(&text)))
}

fn run_tdiff(args: &[String]) -> ExitCode {
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        let working_dir = match std::env::current_dir() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("sd tdiff: cannot determine the working directory: {error}");
                return ExitCode::from(1);
            }
        };
        let stdin_text = if args.iter().any(|argument| argument == "-i") {
            let mut text = String::new();
            if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
                eprintln!("sd tdiff: cannot read stdin: {error}");
                return ExitCode::from(1);
            }
            Some(text)
        } else {
            None
        };
        return match soda_rs::review_tdiff_interactive::run(
            args,
            &working_dir,
            stdin_text.as_deref(),
        ) {
            Ok(outcome) => {
                if let Some(message) = outcome.message() {
                    eprintln!("{message}");
                }
                ExitCode::from(outcome.exit_code())
            }
            Err(error) => {
                eprintln!("{error}");
                ExitCode::from(1)
            }
        };
    }
    let working_dir = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("sd tdiff: cannot determine the working directory: {error}");
            return ExitCode::from(1);
        }
    };
    let stdin_text = if args.iter().any(|argument| argument == "-i") {
        let mut text = String::new();
        if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
            eprintln!("sd tdiff: cannot read stdin: {error}");
            return ExitCode::from(1);
        }
        Some(text)
    } else {
        None
    };
    write_output(soda_rs::render_tdiff_at(
        &working_dir,
        args,
        stdin_text.as_deref(),
    ))
}

fn run_review_mcp() -> ExitCode {
    let repo_root = match std::env::current_dir() {
        Ok(path) => path,
        Err(_) => return write_output(render(["review", "mcp"])),
    };
    match soda_rs::review_sessions::is_workspace_initialized(&repo_root) {
        Ok(true) => {}
        Ok(false) | Err(_) => return write_output(render(["review", "mcp"])),
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut runner =
        |verb: &str, target: Option<&str>, options: &Map<String, Value>| -> Result<Value, String> {
            let args = review_command_args(verb, target, options)?;
            soda_rs::review_command::run(&args, &repo_root).map_err(|error| match error {
                soda_rs::review_command::ReviewCommandError::Invalid(message)
                | soda_rs::review_command::ReviewCommandError::Failed(message) => message,
                soda_rs::review_command::ReviewCommandError::InvalidSubcommand {
                    message, ..
                } => message,
            })
        };
    match soda_rs::review_mcp::run_review_mcp_stdio(stdin.lock(), stdout.lock(), &mut runner) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("sd review mcp: {error}");
            ExitCode::from(1)
        }
    }
}

fn review_command_args(
    verb: &str,
    target: Option<&str>,
    options: &Map<String, Value>,
) -> Result<Vec<String>, String> {
    let mut args = vec![verb.to_owned()];
    if let Some(target) = target {
        args.push(target.to_owned());
    }
    for (name, value) in options {
        let option = match name.as_str() {
            "thread" | "body" | "rev" => continue,
            "sessionId" => "--session",
            "file" => "--file",
            "patch" => {
                if value != &Value::Bool(true) {
                    continue;
                }
                "--patch"
            }
            "session" => "--session",
            "state" => "--state",
            "message" => "--message",
            "ifMatch" => "--if-match",
            "actor" => "--actor",
            "line" => "--line",
            "hunk" => "--hunk",
            "sourceId" => "-i",
            "generation" => "-g",
            _ => return Err(format!("unsupported review option '{name}'")),
        };
        args.push(option.to_owned());
        if option != "--patch" {
            args.push(review_option_value(value));
        }
    }
    Ok(args)
}

fn review_option_value(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(values) => values
            .iter()
            .map(|value| match value {
                Value::Null => String::new(),
                _ => review_option_value(value),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

fn write_output(output: soda_rs::CliOutput) -> ExitCode {
    write_cli_output(output, false)
}

fn write_cli_output(output: soda_rs::CliOutput, write_to_stderr: bool) -> ExitCode {
    let exit_code = output.exit_code;
    let mut stderr = io::stderr().lock();
    if stderr.write_all(output.stderr.as_bytes()).is_err() {
        return ExitCode::from(1);
    }
    let stdout_write = if write_to_stderr {
        stderr.write_all(output.stdout.as_bytes())
    } else {
        io::stdout().lock().write_all(output.stdout.as_bytes())
    };
    match stdout_write {
        Ok(()) => ExitCode::from(exit_code),
        Err(_) => ExitCode::from(1),
    }
}

#[cfg(all(test, windows))]
mod native_source_live_tests {
    use super::{
        live_history_source_worker, live_prepare_drain_commit_history, live_presentation_files,
        live_source_identity_for_ui, live_source_snapshot_adopt, LiveHistoryCandidate,
    };
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{mpsc, Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use git2::{Repository, Signature};
    use serde_json::json;
    use soda_rs::review_native_session::{NativeReviewSession, SourceIdentity};
    use soda_rs::sidecar::OpenedFile;
    use soda_rs::workspace_paths::WorkspacePaths;
    use soda_rs::workspace_store::WorkspaceStore;
    use uuid::Uuid;

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn history_source_repo() -> (Fixture, String, String) {
        let root = std::env::temp_dir().join(format!("soda-native-main-live-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).expect("create history fixture");
        let repository = Repository::init(&root).expect("initialize git repository");
        fs::write(root.join("tracked.txt"), "history-one\n").expect("write first source");
        let mut index = repository.index().expect("read index");
        index
            .add_path(Path::new("tracked.txt"))
            .expect("add first source");
        index.write().expect("persist first index");
        let first_tree = repository
            .find_tree(index.write_tree().expect("write first tree"))
            .expect("read first tree");
        let signature =
            Signature::now("Review Test", "review@example.invalid").expect("create signature");
        let first = repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "history-one",
                &first_tree,
                &[],
            )
            .expect("commit first source");
        fs::write(root.join("tracked.txt"), "history-two\n").expect("write second source");
        index
            .add_path(Path::new("tracked.txt"))
            .expect("add second source");
        index.write().expect("persist second index");
        let second_tree = repository
            .find_tree(index.write_tree().expect("write second tree"))
            .expect("read second tree");
        let first_commit = repository.find_commit(first).expect("read first commit");
        let second = repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "history-two",
                &second_tree,
                &[&first_commit],
            )
            .expect("commit second source");
        let have_rev = second_tree
            .get_path(Path::new("tracked.txt"))
            .expect("read second blob")
            .id()
            .to_string();
        soda_rs::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
            .expect("initialize soda workspace");
        fs::write(root.join("tracked.txt"), "history-worktree\n")
            .expect("write working-set content");
        let status =
            soda_rs::status::run(&["--summary".to_owned()], &root).expect("read worktree status");
        let worktree = status["summary"]["worktree"]
            .as_str()
            .expect("read worktree name");
        WorkspaceStore::new(WorkspacePaths::new(root.join(".sd")), worktree)
            .open_file(
                "default",
                OpenedFile {
                    workspace_path: "tracked.txt".to_owned(),
                    depot_path: "//depot/tracked.txt".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "2026-01-01T00:00:00.000Z".to_owned(),
                    auto: None,
                },
                "2026-01-01T00:00:00.000Z",
            )
            .expect("open working-set file");
        (Fixture(root), first.to_string(), second.to_string())
    }

    struct SourceUi {
        ui_thread: u32,
        commands: mpsc::Sender<soda_windows_ui::SourceLiveCommand>,
        pending: Arc<Mutex<std::collections::VecDeque<soda_windows_ui::SourceViewerAdopt>>>,
        resume: Option<mpsc::Sender<()>>,
        done: mpsc::Receiver<Result<(), String>>,
        done_result: Option<Result<(), String>>,
        join: Option<JoinHandle<()>>,
        _desktop: soda_native_test_support::ActiveDesktop,
    }

    impl SourceUi {
        fn release(&mut self) {
            if let Some(resume) = self.resume.take() {
                let _ = resume.send(());
            }
        }

        fn wait_until_done(&mut self) -> Result<Result<(), String>, String> {
            if let Some(result) = self.done_result.as_ref() {
                return Ok(result.clone());
            }
            let result = self
                .done
                .recv_timeout(Duration::from_secs(10))
                .map_err(|error| format!("live UI did not close: {error}"))?;
            self.done_result = Some(result.clone());
            Ok(result)
        }

        fn close(&mut self) {
            self.release();
            let _ = soda_native_test_support::close_review_frame(std::process::id());
            let _ = self.wait_until_done();
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    impl Drop for SourceUi {
        fn drop(&mut self) {
            self.release();
            let _ = self
                .commands
                .send(soda_windows_ui::SourceLiveCommand::Shutdown);
            let _ = soda_native_test_support::close_review_frame(std::process::id());
            let _ = self.wait_until_done();
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    fn start_source_ui(
        session: &NativeReviewSession,
        commands: mpsc::Sender<soda_windows_ui::SourceLiveCommand>,
        hold_ready_callback: bool,
    ) -> SourceUi {
        let desktop =
            soda_native_test_support::ActiveDesktop::reserve().expect("reserve live test desktop");
        let snapshot = session.snapshot();
        let generation = snapshot.generation.max(1);
        let files = live_presentation_files(session).expect("prepare initial live presentation");
        let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let runtime = soda_windows_ui::SourceRuntime {
            generation,
            commands: commands.clone(),
            pending: pending.clone(),
            active_file_identity: snapshot.selected.clone(),
            file_identities: snapshot
                .files
                .iter()
                .map(|file| (file.path.clone(), file.cl.clone()))
                .collect(),
            sources: snapshot
                .sources
                .iter()
                .map(|source| (source.id.clone(), source.label.clone()))
                .collect(),
            source_identity: live_source_identity_for_ui(&snapshot.source_identity),
            bound_oid: snapshot.bound_history_oid.clone(),
            binding_revision: snapshot.binding_revision,
            inventory_revision: snapshot.inventory_revision,
        };
        let (ready_tx, ready_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("soda-native-source-live-test-ui".to_owned())
            .spawn(move || {
                let result = soda_windows_ui::run_live_sources(
                    files,
                    generation,
                    move || {
                        ready_tx
                            .send(soda_windows_ui::current_ui_thread())
                            .map_err(|error| error.to_string())?;
                        if hold_ready_callback {
                            resume_rx
                                .recv_timeout(Duration::from_secs(10))
                                .map_err(|error| error.to_string())?;
                        }
                        Ok(())
                    },
                    |_| Ok(()),
                    runtime,
                );
                let _ = done_tx.send(result);
            })
            .expect("spawn live UI thread");
        let ui_thread = ready_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("live UI did not become ready");
        SourceUi {
            ui_thread,
            commands,
            pending,
            resume: hold_ready_callback.then_some(resume_tx),
            done: done_rx,
            done_result: None,
            join: Some(join),
            _desktop: desktop,
        }
    }

    #[test]
    fn continuous_actor_staged_shutdown_conserves_queued_request_replies() {
        let (fixture, _, second) = history_source_repo();
        let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
            .expect("open real actor source");
        session
            .prepare_initial_presentation()
            .expect("prepare actual working-set body");
        let snapshot = session.snapshot();
        let shown = session
            .focused_file("tracked.txt", Some("workingSet"))
            .expect("resolve actual foreground target");
        let first_owner = soda_windows_ui::FileBodyOwner {
            source_identity: live_source_identity_for_ui(&snapshot.source_identity),
            binding_revision: snapshot.binding_revision,
            inventory_revision: snapshot.inventory_revision,
            content_generation: Some(snapshot.live.generation),
            file_identity: snapshot.selected.clone().expect("selected source file"),
            document_request: 1,
        };
        let queued_owner = soda_windows_ui::FileBodyOwner {
            document_request: 2,
            ..first_owner.clone()
        };
        let (commands, command_rx) = mpsc::channel();
        let (body_reply, bodies) = mpsc::channel();
        let (foreground_reply, foreground) = mpsc::channel();
        for command in [
            soda_windows_ui::SourceLiveCommand::LoadFileBody {
                owner: first_owner.clone(),
                reply: body_reply.clone(),
            },
            soda_windows_ui::SourceLiveCommand::RequestHistory {
                oid: second,
                source_identity: first_owner.source_identity.clone(),
                binding_revision: snapshot.binding_revision,
                inventory_revision: snapshot.inventory_revision,
                generation: snapshot.generation + 1,
            },
            soda_windows_ui::SourceLiveCommand::LoadFileBody {
                owner: queued_owner.clone(),
                reply: body_reply.clone(),
            },
            soda_windows_ui::SourceLiveCommand::AgentRequest {
                request: soda_ui_contract::NativeAgentRequest {
                    target: soda_ui_contract::NativeAgentTarget {
                        file: shown["fileId"].as_str().expect("canonical file").to_owned(),
                        source_id: Some("workingSet".to_owned()),
                        generation: Some(
                            shown["generation"]
                                .as_str()
                                .expect("actual source generation")
                                .to_owned(),
                        ),
                        line: None,
                        hunk_id: None,
                    },
                    operation: soda_ui_contract::NativeAgentOperation::Show,
                },
                reply: foreground_reply,
            },
            soda_windows_ui::SourceLiveCommand::Shutdown,
        ] {
            commands.send(command).expect("queue ordered actor request");
        }
        soda_windows_ui::ensure_ui_message_queue();
        let ui_thread = soda_windows_ui::current_ui_thread();
        let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        thread::Builder::new()
            .name("soda-continuous-actor-conservation".to_owned())
            .spawn(move || live_history_source_worker(session, command_rx, pending, ui_thread))
            .expect("start existing source actor")
            .join()
            .expect("join existing source actor")
            .expect("source actor completed shutdown");
        let replies: Vec<_> = bodies.try_iter().collect();
        let first = replies
            .first()
            .expect("first body reply qualifies the probe");
        let file = first
            .result
            .as_ref()
            .expect("first real provider read succeeded before staged drain");
        eprintln!(
            "qualified real actor read: path={} source={:?} contentGeneration={} newContent={:?}",
            file.path,
            first.owner.source_identity,
            first.content_generation,
            file.new.text()
        );
        assert_eq!(
            (
                replies.into_iter().map(|reply| reply.owner).collect::<Vec<_>>(),
                foreground.try_recv().map(|_| "foreground terminal reply"),
            ),
            (
                vec![first_owner, queued_owner],
                Ok("foreground terminal reply"),
            ),
            "the existing actor must deliver source-owned success or refusal for reply-bearing requests queued before shutdown, including requests held by a staged drain"
        );
    }

    #[test]
    fn agent_source_navigation_refuses_a_restore_queued_during_prepare() {
        let (fixture, _, second) = history_source_repo();
        let original = fs::read(fixture.0.join("tracked.txt")).expect("original worktree");
        let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
            .expect("history session");
        session
            .prepare_initial_presentation()
            .expect("accepted source");
        let shown = session
            .focused_file("tracked.txt", Some(&second))
            .expect("advertised target");
        let request = soda_ui_contract::NativeAgentRequest {
            target: soda_ui_contract::NativeAgentTarget {
                file: shown["fileId"].as_str().expect("exact file").to_owned(),
                source_id: Some(second),
                generation: Some(shown["generation"].as_str().expect("generation").to_owned()),
                line: None,
                hunk_id: Some(shown["hunks"][0]["id"].as_str().expect("hunk").to_owned()),
            },
            operation: soda_ui_contract::NativeAgentOperation::Navigate {
                command_id: Uuid::new_v4().to_string(),
                actor: "phase3-agent".to_owned(),
            },
        };
        let transition = session
            .begin_agent_source_transition(&request)
            .expect("valid target")
            .expect("source binding");
        let snapshot = session.snapshot();
        let (commands, command_rx) = mpsc::channel();
        let mut ui = start_source_ui(&session, commands.clone(), true);
        commands
            .send(soda_windows_ui::SourceLiveCommand::RestoreWorkingSet {
                source_identity: soda_windows_ui::SourceIdentity::WorkingSet,
                binding_revision: snapshot.binding_revision,
                inventory_revision: snapshot.inventory_revision,
                generation: snapshot.generation + 1,
            })
            .expect("later explicit source request");
        let mut last_adopt =
            live_source_snapshot_adopt(&session, snapshot.generation, None).expect("snapshot");
        assert!(live_prepare_drain_commit_history(
            &mut session,
            &command_rx,
            &ui.pending,
            ui.ui_thread,
            &mut last_adopt,
            LiveHistoryCandidate::History
        )
        .expect("ordered drain"));
        let error = session
            .complete_agent_source_transition(request, transition)
            .expect_err("later source wins");
        assert!(error.to_string().contains("superseded"), "{error}");
        assert_eq!(
            session.snapshot().source_identity,
            SourceIdentity::WorkingSet
        );
        assert_eq!(
            fs::read(fixture.0.join("tracked.txt")).expect("actual worktree"),
            original
        );
        ui.close();
        session.close().expect("dispose session");
    }

    #[test]
    fn live_target_transition_accepts_restore_during_history_prepare() {
        let (fixture, first, second) = history_source_repo();
        let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
            .expect("open history session");
        session
            .select_history_source(&first)
            .expect("commit first history source");
        session
            .request_history_source(&second)
            .expect("stage second history source");
        let snapshot = session.snapshot();
        let (commands, command_rx) = mpsc::channel();
        let mut ui = start_source_ui(&session, commands.clone(), true);
        commands
            .send(soda_windows_ui::SourceLiveCommand::RestoreWorkingSet {
                source_identity: soda_windows_ui::SourceIdentity::WorkingSet,
                binding_revision: snapshot.binding_revision,
                inventory_revision: snapshot.inventory_revision,
                generation: snapshot.generation + 1,
            })
            .expect("queue restore target transition");
        let mut last_adopt =
            live_source_snapshot_adopt(&session, snapshot.generation, None).expect("snapshot");
        let continued = live_prepare_drain_commit_history(
            &mut session,
            &command_rx,
            &ui.pending,
            ui.ui_thread,
            &mut last_adopt,
            LiveHistoryCandidate::History,
        )
        .expect("drain target transition");
        assert!(continued);
        let after = session.snapshot();
        assert_eq!(after.bound_history_oid, None);
        assert_eq!(after.source_identity, SourceIdentity::WorkingSet);
        let queued = ui.pending.lock().expect("read pending adopts");
        assert!(queued.iter().any(|adopt| {
            adopt.bound_oid.is_none()
                && adopt.source_identity == soda_windows_ui::SourceIdentity::WorkingSet
        }));
        drop(queued);
        ui.close();
        session.close().expect("dispose restore-transition session");
    }

    #[test]
    fn live_drain_conserves_select_and_ack_across_history_restage() {
        let (fixture, first, second) = history_source_repo();
        let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
            .expect("open history session");
        session
            .select_history_source(&first)
            .expect("commit first history source");
        let session_dir = session
            .session_dir()
            .expect("bound session directory")
            .to_path_buf();
        fs::write(
            session_dir.join("runtime").join("command.json"),
            serde_json::to_vec(&json!({
                "schemaVersion": 1,
                "type": "navigate",
                "id": "nav-restage",
                "ts": "2026-01-01T00:00:00.000Z",
                "status": "accepted",
                "target": { "file": "tracked.txt", "line": 1 }
            }))
            .expect("serialize navigation"),
        )
        .expect("write pending navigation");
        session
            .apply_pending_navigation()
            .expect("apply pending navigation")
            .expect("pending navigation snapshot");
        let snapshot = session.snapshot();
        let file_identity = snapshot.selected.clone();
        let source_identity = live_source_identity_for_ui(&snapshot.source_identity);
        let (commands, command_rx) = mpsc::channel();
        let mut ui = start_source_ui(&session, commands.clone(), true);
        commands
            .send(soda_windows_ui::SourceLiveCommand::AcknowledgeNavigation {
                command_id: "nav-restage".to_owned(),
                applied: true,
                error: None,
                source_identity: source_identity.clone(),
                file_identity: file_identity.clone(),
                binding_revision: snapshot.binding_revision,
                inventory_revision: snapshot.inventory_revision,
            })
            .expect("queue navigation acknowledgement");
        commands
            .send(soda_windows_ui::SourceLiveCommand::Select {
                index: 0,
                generation: snapshot.generation,
                source_identity: source_identity.clone(),
                file_identity,
                binding_revision: snapshot.binding_revision,
                inventory_revision: snapshot.inventory_revision,
            })
            .expect("queue select");
        commands
            .send(soda_windows_ui::SourceLiveCommand::RequestHistory {
                oid: second.clone(),
                source_identity,
                binding_revision: snapshot.binding_revision,
                inventory_revision: snapshot.inventory_revision,
                generation: snapshot.generation + 1,
            })
            .expect("queue history restage");
        let mut last_adopt =
            live_source_snapshot_adopt(&session, snapshot.generation, None).expect("snapshot");
        let continued = live_prepare_drain_commit_history(
            &mut session,
            &command_rx,
            &ui.pending,
            ui.ui_thread,
            &mut last_adopt,
            LiveHistoryCandidate::History,
        )
        .expect("drain restaged history");
        assert!(continued);
        assert_eq!(
            session.snapshot().bound_history_oid.as_deref(),
            Some(second.as_str())
        );
        let command: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(session_dir.join("runtime").join("command.json"))
                .expect("read navigation acknowledgement"),
        )
        .expect("parse navigation acknowledgement");
        assert_eq!(
            command["status"], "failed",
            "stale navigation acknowledgement must be settled: {command}"
        );
        assert!(
            fs::read_to_string(session_dir.join("journal.ndjson"))
                .expect("read navigation journal")
                .contains("nav-restage"),
            "navigation acknowledgement journal entry must be conserved"
        );
        let queued = ui.pending.lock().expect("read pending adopts");
        assert!(
            queued.len() >= 2,
            "committed source and drained Select must both be published, got {}",
            queued.len()
        );
        drop(queued);
        ui.close();
        session.close().expect("dispose restaged session");
    }

    #[test]
    fn live_fatal_delivery_closes_without_successful_hydrate() {
        let session = NativeReviewSession::captured(vec![json!({
            "kind": "file",
            "path": "captured.txt",
            "cl": "default",
            "action": "edit",
            "oldContent": "before\n",
            "newContent": "after\n"
        })]);
        let (commands, command_rx) = mpsc::channel();
        let mut ui = start_source_ui(&session, commands.clone(), false);
        let poisoner = ui.pending.clone();
        let poison_join = thread::Builder::new()
            .name("soda-native-source-live-pending-poison".to_owned())
            .spawn(move || {
                let _guard = poisoner.lock().expect("hold pending mutex");
                panic!("poison pending queue before worker fatal");
            })
            .expect("spawn pending poisoner");
        assert!(poison_join.join().is_err());
        let pending = ui.pending.clone();
        let ui_thread = ui.ui_thread;
        let worker = thread::Builder::new()
            .name("soda-native-source-live-fatal-worker".to_owned())
            .spawn(move || live_history_source_worker(session, command_rx, pending, ui_thread))
            .expect("spawn source worker");
        let ui_result = ui
            .wait_until_done()
            .expect("fatal delivery must close the UI without a hydrated body");
        let _ = commands.send(soda_windows_ui::SourceLiveCommand::Shutdown);
        let worker_result = worker.join().expect("join fatal worker");
        assert!(worker_result
            .expect_err("captured session has no watch roots")
            .contains("no watch roots"));
        let ui_error = ui_result.expect_err("fatal delivery must report the close reason");
        assert!(
            ui_error.contains("fatal:"),
            "fatal delivery should include the fatal cause: {ui_error}"
        );
        assert!(
            ui_error.contains("no watch roots"),
            "fatal delivery should include the watch-root error: {ui_error}"
        );
        ui.close();
    }

    #[test]
    fn live_failed_wake_returns_fatal_without_shutdown_wait() {
        let session = NativeReviewSession::captured(vec![json!({
            "kind": "file",
            "path": "captured.txt",
            "cl": "default",
            "action": "edit",
            "oldContent": "before\n",
            "newContent": "after\n"
        })]);
        let (_commands, command_rx) = mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let worker = thread::Builder::new()
            .name("soda-native-source-live-failed-wake".to_owned())
            .spawn(move || live_history_source_worker(session, command_rx, pending, 0))
            .expect("spawn failed-wake worker");
        let worker_result = worker.join().expect("join failed-wake worker");
        let error = worker_result.expect_err("failed wake must return the fatal error");
        assert!(
            error.contains("no watch roots"),
            "failed-wake fatal should include the watch-root error: {error}"
        );
    }

    #[test]
    fn por363_live_failed_wake_closes_owned_ui() {
        let _desktop =
            soda_native_test_support::ActiveDesktop::reserve().expect("reserve live test desktop");
        let session = NativeReviewSession::captured(vec![json!({
            "kind": "file",
            "path": "captured.txt",
            "cl": "default",
            "action": "edit",
            "oldContent": "before\n",
            "newContent": "after\n"
        })]);
        let snapshot = session.snapshot();
        let generation = snapshot.generation.max(1);
        let files = live_presentation_files(&session).expect("prepare failed-wake presentation");
        let (commands, command_rx) = mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let worker_pending = pending.clone();
        soda_windows_ui::ensure_ui_message_queue();
        let worker = thread::Builder::new()
            .name("soda-native-source-live-failed-wake-owned-ui".to_owned())
            .spawn(move || live_history_source_worker(session, command_rx, worker_pending, 0))
            .expect("spawn owned failed-wake worker");
        let ui_result = soda_windows_ui::run_live_sources_supervised(
            files,
            generation,
            || Ok(()),
            |_| Ok(()),
            soda_windows_ui::SourceRuntime {
                generation,
                commands: commands.clone(),
                pending,
                active_file_identity: snapshot.selected.clone(),
                file_identities: snapshot
                    .files
                    .iter()
                    .map(|file| (file.path.clone(), file.cl.clone()))
                    .collect(),
                sources: snapshot
                    .sources
                    .iter()
                    .map(|source| (source.id.clone(), source.label.clone()))
                    .collect(),
                source_identity: live_source_identity_for_ui(&snapshot.source_identity),
                bound_oid: snapshot.bound_history_oid.clone(),
                binding_revision: snapshot.binding_revision,
                inventory_revision: snapshot.inventory_revision,
            },
            &worker,
        );
        let worker_result = worker.join().expect("join owned failed-wake worker");
        let worker_error = worker_result.expect_err("failed wake must return the worker error");
        assert!(
            worker_error.contains("could not wake") || worker_error.contains("no watch roots"),
            "failed-wake worker must keep the fatal error: {worker_error}"
        );
        ui_result.expect("owned UI must complete after failed wake");
    }

    fn por363_failed_wake_during_owned_modal(
        name: &'static str,
        request: fn() -> Result<(), String>,
    ) {
        let _desktop =
            soda_native_test_support::ActiveDesktop::reserve().expect("reserve live test desktop");
        let session = NativeReviewSession::captured(vec![json!({
            "kind": "file",
            "path": "captured.txt",
            "cl": "default",
            "action": "edit",
            "oldContent": "before\n",
            "newContent": "after\n"
        })]);
        let snapshot = session.snapshot();
        let generation = snapshot.generation.max(1);
        let files =
            live_presentation_files(&session).expect("prepare modal failed-wake presentation");
        let (commands, _command_rx) = mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let modal = soda_windows_ui::capture_owned_modal_entered();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name(format!("soda-native-por363-{name}-worker"))
            .spawn(move || {
                let _ = modal.recv();
                Err(format!("fatal: test worker exit during {name}"))
            })
            .expect("spawn modal failed-wake worker");
        thread::Builder::new()
            .name(format!("soda-native-por363-{name}-ui"))
            .spawn(move || {
                soda_windows_ui::ensure_ui_message_queue();
                let ui_result = soda_windows_ui::run_live_sources_supervised(
                    files,
                    generation,
                    request,
                    |_| Ok(()),
                    soda_windows_ui::SourceRuntime {
                        generation,
                        commands: commands.clone(),
                        pending,
                        active_file_identity: snapshot.selected.clone(),
                        file_identities: snapshot
                            .files
                            .iter()
                            .map(|file| (file.path.clone(), file.cl.clone()))
                            .collect(),
                        sources: snapshot
                            .sources
                            .iter()
                            .map(|source| (source.id.clone(), source.label.clone()))
                            .collect(),
                        source_identity: live_source_identity_for_ui(&snapshot.source_identity),
                        bound_oid: snapshot.bound_history_oid.clone(),
                        binding_revision: snapshot.binding_revision,
                        inventory_revision: snapshot.inventory_revision,
                    },
                    &worker,
                );
                let worker_result = worker.join();
                let _ = done_tx.send((ui_result, worker_result));
            })
            .expect("spawn modal failed-wake UI");
        let (ui_result, worker_result) = done_rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|error| {
                panic!("owned UI must complete after failed wake during {name}: {error}")
            });
        let worker_result = worker_result.expect("join modal failed-wake worker");
        let worker_error = worker_result.expect_err("modal failed-wake worker must return fatal");
        assert!(
            worker_error.contains("fatal: test worker exit"),
            "modal failed-wake worker must keep the fatal error: {worker_error}"
        );
        ui_result.unwrap_or_else(|error| {
            panic!("owned UI must complete after failed wake during {name}: {error}")
        });
    }

    #[test]
    fn por363_live_failed_wake_closes_owned_ui_during_context_menu() {
        por363_failed_wake_during_owned_modal(
            "context-menu",
            soda_windows_ui::request_owned_context_menu,
        );
    }

    #[test]
    fn por363_live_failed_wake_closes_owned_ui_during_source_details() {
        por363_failed_wake_during_owned_modal(
            "source-details",
            soda_windows_ui::request_owned_source_details,
        );
    }
}
