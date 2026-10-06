use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::review_captured::{resolve_offline_review_source, ReviewCapturedError};
use crate::review_records::normalize_vdiff_records;
use crate::review_source::ReviewSourceOptions;

#[derive(Debug)]
pub enum ReviewVdiffError {
    Invalid(String),
    Captured(ReviewCapturedError),
    Html(crate::review_html::ReviewHtmlError),
    Io(std::io::Error),
}

impl fmt::Display for ReviewVdiffError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::Captured(error) => error.fmt(formatter),
            Self::Html(error) => error.fmt(formatter),
            Self::Io(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ReviewVdiffError {}

pub fn run(
    args: &[String],
    working_dir: &Path,
    stdin_text: Option<&str>,
) -> Result<Value, ReviewVdiffError> {
    if !args.iter().any(|argument| argument == "-o") {
        let mut no_window = false;
        let mut live_args = Vec::new();
        for argument in args {
            if argument == "-w" {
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
        let request = crate::review_tdiff::parse_request(&live_args).map_err(|error| {
            ReviewVdiffError::Invalid(
                error
                    .to_string()
                    .replace("soda: tdiff", "soda: vdiff")
                    .replace("`sd tdiff", "`sd vdiff"),
            )
        })?;
        if request.source.stdin || request.source.from_diff.is_some() {
            let captured = resolve_offline_review_source(
                "vdiff",
                request.target.as_deref(),
                &request.source,
                stdin_text,
                working_dir,
            )
            .map_err(ReviewVdiffError::Captured)?
            .ok_or_else(|| {
                ReviewVdiffError::Invalid("soda: no captured diff was supplied.".to_owned())
            })?;
            let launch = if no_window {
                crate::review_worker_process::launch_no_window_with_capture(
                    working_dir,
                    &captured.records,
                )
            } else {
                crate::review_worker_process::launch_default_with_capture(
                    working_dir,
                    &captured.records,
                )
            };
            return launch.map_err(ReviewVdiffError::Invalid);
        }
        let mode = if request.history_alias {
            let depth = crate::review_source::resolve_review_history_depth(&request.source);
            if depth > usize::MAX as f64 {
                return Err(ReviewVdiffError::Invalid(
                    "soda: vdiff history depth is too large.".to_owned(),
                ));
            }
            crate::review_vdiff_worker::ReviewVdiffWorkerMode::History {
                depth: depth as usize,
            }
        } else if request.target.is_none() && request.source == ReviewSourceOptions::default() {
            crate::review_vdiff_worker::ReviewVdiffWorkerMode::WorkingTree
        } else {
            let offline_dpk = request
                .target
                .as_deref()
                .is_some_and(|target| target.to_ascii_lowercase().ends_with(".dpk"));
            if !offline_dpk {
                crate::review_tdiff::provider_options_for_request(working_dir, &request).map_err(
                    |error| {
                        ReviewVdiffError::Invalid(
                            error
                                .to_string()
                                .replace("soda: tdiff", "soda: vdiff")
                                .replace("`sd tdiff", "`sd vdiff"),
                        )
                    },
                )?;
            }
            crate::review_vdiff_worker::ReviewVdiffWorkerMode::Source { args: live_args }
        };
        let launch = if no_window {
            crate::review_worker_process::launch_no_window_with_mode(working_dir, mode)
        } else {
            crate::review_worker_process::launch_default_with_mode(working_dir, mode)
        };
        return launch.map_err(ReviewVdiffError::Invalid);
    }
    let mut source = ReviewSourceOptions::default();
    let mut target = None;
    let mut html_path = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-i" => source.stdin = true,
            "-p" | "-o" => {
                let flag = args[index].as_str();
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    ReviewVdiffError::Invalid(format!("soda: vdiff {flag} requires a file."))
                })?;
                if flag == "-p" {
                    source.from_diff = Some(value.clone());
                } else {
                    html_path = Some(value.clone());
                }
            }
            argument if target.is_none() && argument.to_ascii_lowercase().ends_with(".dpk") => {
                target = Some(argument.to_owned());
            }
            argument => {
                return Err(ReviewVdiffError::Invalid(format!(
                    "soda: vdiff source '{argument}' is not yet supported by the Rust renderer."
                )));
            }
        }
        index += 1;
    }
    crate::review_source::assert_review_source_selector("vdiff", target.as_deref(), &source)
        .map_err(|error| ReviewVdiffError::Invalid(error.message))?;
    let html_path = html_path.ok_or_else(|| {
        ReviewVdiffError::Invalid(
            "soda: the Rust vdiff renderer requires -o for static HTML output.".to_owned(),
        )
    })?;
    let records = if !source.stdin && source.from_diff.is_none() && target.is_none() {
        let (provider_options, initialized) = crate::review_tdiff::provider_options(working_dir)
            .map_err(|error| ReviewVdiffError::Invalid(error.to_string()))?;
        if !initialized {
            return Err(ReviewVdiffError::Invalid(
                "soda: the current repository is not a soda workspace.".to_owned(),
            ));
        }
        crate::review_providers::create_vdiff_providers(provider_options)
            .get_bundle()
            .map_err(|error| ReviewVdiffError::Invalid(error.to_string()))?
            .into_iter()
            .map(Value::Object)
            .collect::<Vec<_>>()
    } else {
        resolve_offline_review_source("vdiff", target.as_deref(), &source, stdin_text, working_dir)
            .map_err(ReviewVdiffError::Captured)?
            .ok_or_else(|| {
                ReviewVdiffError::Invalid("soda: no captured diff was supplied.".to_owned())
            })?
            .records
    };
    let record_count = records.len();
    let normalized = normalize_vdiff_records(&records, None);
    let html = crate::review_html::render_review_html(&normalized, "sd vdiff")
        .map_err(ReviewVdiffError::Html)?;
    let path = PathBuf::from(html_path);
    let absolute = if path.is_absolute() {
        path
    } else {
        working_dir.join(path)
    };
    if let Some(parent) = absolute.parent() {
        fs::create_dir_all(parent).map_err(ReviewVdiffError::Io)?;
    }
    fs::write(&absolute, html).map_err(ReviewVdiffError::Io)?;
    let display = absolute
        .strip_prefix(working_dir)
        .unwrap_or(&absolute)
        .to_string_lossy()
        .replace('\\', "/");
    Ok(json!([{
        "path": display,
        "recordCount": record_count,
    }]))
}
