use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::review_sessions;
use crate::review_vdiff_worker::ReviewVdiffWorkerMode;

#[cfg(windows)]
type WorkerChild = windows_spawn::Child;
#[cfg(not(windows))]
type WorkerChild = std::process::Child;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerReadiness {
    ok: bool,
    url: String,
    session_id: Option<String>,
}

// The process-level worker test measured startup and cleanup at 0.22-0.45 s on
// September 29, 2026. Leave headroom for slower CI, but do not wait forever.
const WORKER_READY_TIMEOUT: Duration = Duration::from_secs(10);
const WORKER_READY_POLL: Duration = Duration::from_millis(50);

#[cfg(windows)]
pub fn launch_native_capture(working_dir: &Path, records: &[Value]) -> Result<Value, String> {
    use windows_spawn::{Command, CreationFlags, SpawnOptions, Stdio};

    let diagnostics = std::env::temp_dir().join("soda-vdiff");
    fs::create_dir_all(&diagnostics).map_err(|error| error.to_string())?;
    let launch_id = Uuid::new_v4();
    let (capture, directory) = create_capture_artifact(&diagnostics, launch_id, records)?;
    let ready = diagnostics.join(format!("native-ready-{launch_id}.json"));
    let log_path = diagnostics.join(format!("native-{launch_id}.log"));
    let result = (|| {
        let log = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&log_path)
            .map_err(|error| format!("cannot create native viewer log: {error}"))?;
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let mut child = Command::new(executable)
            .args([
                "vdiff",
                "--__native-capture",
                &capture.to_string_lossy(),
                &ready.to_string_lossy(),
            ])
            .current_dir(working_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log))
            .spawn_with(SpawnOptions::new().creation_flags(CreationFlags::NO_WINDOW))
            .map_err(|error| format!("cannot start native viewer: {error}"))?;
        let deadline = Instant::now() + WORKER_READY_TIMEOUT;
        let readiness = (|| -> Result<Value, String> {
            loop {
                match fs::read(&ready) {
                    Ok(bytes) => {
                        let parsed: Result<Value, _> = serde_json::from_slice(&bytes);
                        fs::remove_file(&ready).map_err(|error| error.to_string())?;
                        match parsed {
                            Ok(value)
                                if value["ok"] == true && value["viewerPid"] == child.id() =>
                            {
                                cleanup_capture_directory(&directory)?;
                                return Ok(json!([{
                                    "window":"native", "viewerPid": child.id(),
                                    "sessionId": Value::Null, "logPath": log_path,
                                }]));
                            }
                            _ => return Err("invalid native readiness".to_owned()),
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(format!("cannot read native readiness: {error}")),
                }
                if child
                    .try_wait()
                    .map_err(|error| error.to_string())?
                    .is_some()
                {
                    return Err("native viewer exited before readiness".to_owned());
                }
                if Instant::now() >= deadline {
                    return Err("native viewer readiness timed out".to_owned());
                }
                std::thread::sleep(WORKER_READY_POLL);
            }
        })();
        match readiness {
            Ok(value) => Ok(value),
            Err(error) => stop_worker(&mut child, &error, &log_path),
        }
    })();
    let cleanup = cleanup_capture_directory(&directory);
    match (result, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(format!("{error}; {cleanup}")),
    }
}

#[cfg(windows)]
pub fn launch_native_live(working_dir: &Path, source_args: &[String]) -> Result<Value, String> {
    use windows_spawn::{Command, CreationFlags, SpawnOptions, Stdio};

    if !review_sessions::is_workspace_initialized(working_dir).map_err(|error| error.to_string())? {
        return Err("soda: native VDiff requires an initialized Soda workspace.".to_owned());
    }
    let diagnostics = std::env::temp_dir().join("soda-vdiff");
    fs::create_dir_all(&diagnostics).map_err(|error| error.to_string())?;
    let launch_id = Uuid::new_v4();
    let ready = diagnostics.join(format!("native-live-ready-{launch_id}.json"));
    let log_path = diagnostics.join(format!("native-live-{launch_id}.log"));
    let log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&log_path)
        .map_err(|error| format!("cannot create native live viewer log: {error}"))?;
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let ready_arg = ready.to_string_lossy().into_owned();
    let mut arguments = vec!["vdiff".to_owned(), "--__native-live".to_owned(), ready_arg];
    arguments.extend(source_args.iter().cloned());
    let mut child = Command::new(executable)
        .args(&arguments)
        .current_dir(working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn_with(SpawnOptions::new().creation_flags(CreationFlags::NO_WINDOW))
        .map_err(|error| format!("cannot start native live viewer: {error}"))?;
    let deadline = Instant::now() + WORKER_READY_TIMEOUT;
    let readiness = (|| -> Result<Value, String> {
        loop {
            match fs::read(&ready) {
                Ok(bytes) => {
                    let parsed: Result<Value, _> = serde_json::from_slice(&bytes);
                    fs::remove_file(&ready).map_err(|error| error.to_string())?;
                    match parsed {
                        Ok(value)
                            if value["ok"] == true
                                && value["viewerPid"] == child.id()
                                && value["sessionId"].as_str().is_some_and(|id| !id.is_empty()) =>
                        {
                            return Ok(json!([{
                                "window": "native",
                                "viewerPid": child.id(),
                                "sessionId": value["sessionId"].clone(),
                                "logPath": log_path,
                            }]));
                        }
                        Ok(value) if value["ok"] == false => {
                            return Err(value["error"]
                                .as_str()
                                .unwrap_or("native live source failed")
                                .to_owned());
                        }
                        _ => return Err("invalid native live readiness".to_owned()),
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("cannot read native live readiness: {error}")),
            }
            if child
                .try_wait()
                .map_err(|error| error.to_string())?
                .is_some()
            {
                return Err("native live viewer exited before readiness".to_owned());
            }
            if Instant::now() >= deadline {
                return Err("native live viewer readiness timed out".to_owned());
            }
            std::thread::sleep(WORKER_READY_POLL);
        }
    })();
    match readiness {
        Ok(value) => Ok(value),
        Err(error) => stop_worker(&mut child, &error, &log_path),
    }
}

enum WorkerLaunch<'a> {
    Mode(ReviewVdiffWorkerMode),
    Captured(&'a [Value]),
}

fn cleanup_capture_directory(path: &Path) -> Result<(), String> {
    let mut errors = Vec::new();
    for file_name in ["records.json.tmp", "records.json"] {
        match fs::remove_file(path.join(file_name)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => errors.push(format!(
                "cannot remove VDiff capture artifact {}: {error}",
                path.join(file_name).display()
            )),
        }
    }
    match fs::remove_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => errors.push(format!(
            "cannot remove VDiff capture directory {}: {error}",
            path.display()
        )),
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn create_capture_artifact(
    diagnostics_dir: &Path,
    launch_id: Uuid,
    records: &[Value],
) -> Result<(PathBuf, PathBuf), String> {
    let capture_dir = diagnostics_dir.join(format!("capture-{launch_id}"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;

        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&capture_dir).map_err(|error| {
            format!(
                "cannot create VDiff capture directory {}: {error}",
                capture_dir.display()
            )
        })?;
    }
    #[cfg(not(unix))]
    fs::create_dir(&capture_dir).map_err(|error| {
        format!(
            "cannot create VDiff capture directory {}: {error}",
            capture_dir.display()
        )
    })?;

    let artifact_path = capture_dir.join("records.json");
    let temporary_path = capture_dir.join("records.json.tmp");
    let write_result = (|| {
        let bytes = serde_json::to_vec(records)
            .map_err(|error| format!("cannot encode VDiff capture artifact: {error}"))?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;

            options.mode(0o600);
        }
        let mut file = options.open(&temporary_path).map_err(|error| {
            format!(
                "cannot create VDiff capture artifact {}: {error}",
                temporary_path.display()
            )
        })?;
        file.write_all(&bytes).map_err(|error| {
            format!(
                "cannot write VDiff capture artifact {}: {error}",
                temporary_path.display()
            )
        })?;
        file.sync_all().map_err(|error| {
            format!(
                "cannot sync VDiff capture artifact {}: {error}",
                temporary_path.display()
            )
        })?;
        drop(file);
        fs::rename(&temporary_path, &artifact_path).map_err(|error| {
            format!(
                "cannot publish VDiff capture artifact {}: {error}",
                artifact_path.display()
            )
        })
    })();
    match write_result {
        Ok(()) => Ok((artifact_path, capture_dir)),
        Err(error) => match cleanup_capture_directory(&capture_dir) {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(format!("{error}; {cleanup_error}")),
        },
    }
}

fn stop_worker(child: &mut WorkerChild, reason: &str, log_path: &Path) -> Result<Value, String> {
    if child
        .try_wait()
        .map_err(|error| format!("cannot inspect VDiff worker: {error}"))?
        .is_none()
    {
        child
            .kill()
            .map_err(|error| format!("cannot stop VDiff worker after {reason}: {error}"))?;
    }
    child
        .wait()
        .map_err(|error| format!("cannot reap VDiff worker: {error}"))?;
    Err(format!("{reason}. Worker log: {}", log_path.display()))
}

#[cfg(windows)]
fn spawn_worker(
    executable: &Path,
    working_dir: &Path,
    log: std::fs::File,
    mode: &ReviewVdiffWorkerMode,
    ready_path: &Path,
) -> io::Result<WorkerChild> {
    use windows_spawn::{Command, CreationFlags, SpawnOptions, Stdio};

    let mut command = Command::new(executable);
    let mut args = vec![
        "vdiff".to_owned(),
        "--__vdiff-worker".to_owned(),
        "--__ready-file".to_owned(),
        ready_path.to_string_lossy().into_owned(),
    ];
    match mode {
        ReviewVdiffWorkerMode::WorkingTree => {}
        ReviewVdiffWorkerMode::History { depth } => {
            args.extend(["--__history-depth".to_owned(), depth.to_string()]);
        }
        ReviewVdiffWorkerMode::Source { args: source_args } => {
            for argument in source_args {
                args.extend(["--__source-arg".to_owned(), argument.clone()]);
            }
        }
        ReviewVdiffWorkerMode::Captured { path } => {
            args.extend([
                "--__capture-file".to_owned(),
                path.to_string_lossy().into_owned(),
            ]);
        }
    }
    command
        .args(args)
        .current_dir(working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log));
    command.spawn_with(SpawnOptions::new().creation_flags(CreationFlags::DETACHED_PROCESS))
}

#[cfg(not(windows))]
fn spawn_worker(
    executable: &Path,
    working_dir: &Path,
    log: std::fs::File,
    mode: &ReviewVdiffWorkerMode,
    ready_path: &Path,
) -> io::Result<WorkerChild> {
    use std::process::{Command, Stdio};

    let mut args = vec![
        "vdiff".to_owned(),
        "--__vdiff-worker".to_owned(),
        "--__ready-file".to_owned(),
        ready_path.to_string_lossy().into_owned(),
    ];
    match mode {
        ReviewVdiffWorkerMode::WorkingTree => {}
        ReviewVdiffWorkerMode::History { depth } => {
            args.extend(["--__history-depth".to_owned(), depth.to_string()]);
        }
        ReviewVdiffWorkerMode::Source { args: source_args } => {
            for argument in source_args {
                args.extend(["--__source-arg".to_owned(), argument.clone()]);
            }
        }
        ReviewVdiffWorkerMode::Captured { path } => {
            args.extend([
                "--__capture-file".to_owned(),
                path.to_string_lossy().into_owned(),
            ]);
        }
    }
    Command::new(executable)
        .args(args)
        .current_dir(working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
}

pub fn launch_no_window(working_dir: &Path) -> Result<Value, String> {
    launch_no_window_with_mode(working_dir, ReviewVdiffWorkerMode::WorkingTree)
}

pub fn launch_no_window_with_capture(
    working_dir: &Path,
    records: &[Value],
) -> Result<Value, String> {
    launch_no_window_internal(working_dir, WorkerLaunch::Captured(records))
}

pub fn launch_no_window_with_mode(
    working_dir: &Path,
    mode: ReviewVdiffWorkerMode,
) -> Result<Value, String> {
    launch_no_window_internal(working_dir, WorkerLaunch::Mode(mode))
}

fn launch_no_window_internal(
    working_dir: &Path,
    launch: WorkerLaunch<'_>,
) -> Result<Value, String> {
    let offline_source = match &launch {
        WorkerLaunch::Captured(_) => true,
        WorkerLaunch::Mode(ReviewVdiffWorkerMode::Captured { .. }) => true,
        WorkerLaunch::Mode(ReviewVdiffWorkerMode::Source { args }) => {
            crate::review_tdiff::parse_request(args)
                .ok()
                .and_then(|request| request.target)
                .is_some_and(|target| target.to_ascii_lowercase().ends_with(".dpk"))
        }
        WorkerLaunch::Mode(
            ReviewVdiffWorkerMode::WorkingTree | ReviewVdiffWorkerMode::History { .. },
        ) => false,
    };
    let diagnostics_dir = if offline_source {
        std::env::temp_dir().join("soda-vdiff")
    } else {
        if !review_sessions::is_workspace_initialized(working_dir)
            .map_err(|error| error.to_string())?
        {
            return Err("soda: native VDiff requires an initialized Soda workspace.".to_owned());
        }
        review_sessions::repo_workspace_dir(working_dir)
            .map_err(|error| error.to_string())?
            .join("vdiff")
    };
    fs::create_dir_all(&diagnostics_dir)
        .map_err(|error| format!("cannot create VDiff diagnostics directory: {error}"))?;
    let launch_id = Uuid::new_v4();
    let log_path = diagnostics_dir.join(format!("worker-{launch_id}.log"));
    let ready_path = diagnostics_dir.join(format!("ready-{launch_id}.json"));
    let (mode, capture_dir) = match launch {
        WorkerLaunch::Mode(mode) => (mode, None),
        WorkerLaunch::Captured(records) => {
            let (path, directory) = create_capture_artifact(&diagnostics_dir, launch_id, records)?;
            (ReviewVdiffWorkerMode::Captured { path }, Some(directory))
        }
    };
    let result = launch_worker_and_wait(working_dir, &mode, offline_source, &log_path, &ready_path);
    let cleanup = match capture_dir {
        Some(path) => cleanup_capture_directory(&path),
        None => Ok(()),
    };
    match (result, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup_error)) => Err(format!("{error}; {cleanup_error}")),
    }
}

fn launch_worker_and_wait(
    working_dir: &Path,
    mode: &ReviewVdiffWorkerMode,
    offline_source: bool,
    log_path: &Path,
    ready_path: &Path,
) -> Result<Value, String> {
    let log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(log_path)
        .map_err(|error| format!("cannot open VDiff worker log: {error}"))?;
    let executable = std::env::current_exe()
        .map_err(|error| format!("cannot locate the Rust sd executable: {error}"))?;
    let mut child = spawn_worker(&executable, working_dir, log, mode, ready_path)
        .map_err(|error| format!("cannot start VDiff worker: {error}"))?;
    let pid = child.id();
    let deadline = Instant::now() + WORKER_READY_TIMEOUT;
    let ready = loop {
        match fs::read_to_string(ready_path) {
            Ok(text) => break text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return stop_worker(
                    &mut child,
                    &format!("cannot read VDiff worker readiness: {error}"),
                    log_path,
                );
            }
        }
        if child
            .try_wait()
            .map_err(|error| format!("cannot inspect VDiff worker: {error}"))?
            .is_some()
        {
            return stop_worker(&mut child, "VDiff worker exited before readiness", log_path);
        }
        if Instant::now() >= deadline {
            return stop_worker(&mut child, "VDiff worker readiness timed out", log_path);
        }
        std::thread::sleep(WORKER_READY_POLL);
    };
    if let Err(error) = fs::remove_file(ready_path) {
        return stop_worker(
            &mut child,
            &format!("cannot remove VDiff worker readiness: {error}"),
            log_path,
        );
    }
    let readiness: WorkerReadiness = match serde_json::from_str(&ready) {
        Ok(value) => value,
        Err(error) => {
            return stop_worker(
                &mut child,
                &format!("invalid VDiff worker readiness: {error}"),
                log_path,
            );
        }
    };
    if !readiness.ok
        || !readiness.url.starts_with("http://127.0.0.1:")
        || !readiness.url.contains("/?token=")
        || (!offline_source
            && readiness.session_id.as_deref() != Some(format!("vdiff-worker-{pid}").as_str()))
        || (offline_source && readiness.session_id.is_some())
    {
        return stop_worker(
            &mut child,
            "VDiff worker returned invalid readiness",
            log_path,
        );
    }
    Ok(json!([{
        "window": "skipped",
        "url": readiness.url,
        "sessionId": readiness.session_id,
        "workerPid": pid,
        "logPath": log_path
    }]))
}

pub fn launch_default(working_dir: &Path) -> Result<Value, String> {
    launch_default_with_mode(working_dir, ReviewVdiffWorkerMode::WorkingTree)
}

pub fn launch_default_with_capture(working_dir: &Path, records: &[Value]) -> Result<Value, String> {
    let result = launch_no_window_with_capture(working_dir, records)?;
    launch_browser_for_worker(result, open_default_browser)
}

pub fn launch_default_with_mode(
    working_dir: &Path,
    mode: ReviewVdiffWorkerMode,
) -> Result<Value, String> {
    let result = launch_no_window_with_mode(working_dir, mode)?;
    launch_browser_for_worker(result, open_default_browser)
}

fn launch_browser_for_worker(
    mut result: Value,
    browser: impl FnOnce(&str) -> Result<(), String>,
) -> Result<Value, String> {
    let details = result
        .get_mut(0)
        .and_then(Value::as_object_mut)
        .ok_or("VDiff worker returned no launch details")?;
    let url = details
        .get("url")
        .and_then(Value::as_str)
        .ok_or("VDiff worker returned no browser URL")?
        .to_owned();
    browser(&url).map_err(|error| {
        format!("soda: could not open the review browser: {error}. Review remains at {url}")
    })?;
    details.insert("window".to_owned(), json!("launched"));
    Ok(result)
}

fn open_default_browser(url: &str) -> Result<(), String> {
    opener::open(url).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::launch_browser_for_worker;

    #[test]
    fn default_browser_launch_preserves_the_live_worker_url() {
        let url = "http://127.0.0.1:1234/?token=test";
        let result = launch_browser_for_worker(
            json!([{"window": "skipped", "url": url, "sessionId": "review"}]),
            |actual| {
                assert_eq!(actual, url);
                Ok(())
            },
        )
        .expect("launch browser");
        assert_eq!(result[0]["window"], "launched");
        assert_eq!(result[0]["url"], url);
        assert_eq!(result[0]["sessionId"], "review");
    }

    #[test]
    fn browser_launch_failure_reports_the_still_live_url() {
        let url = "http://127.0.0.1:1234/?token=test";
        let error = launch_browser_for_worker(json!([{"url": url}]), |_| {
            Err("default app refused URL".to_owned())
        })
        .expect_err("browser launch failure must reach the caller");
        assert!(error.contains("default app refused URL"));
        assert!(error.contains(url));
    }
}
