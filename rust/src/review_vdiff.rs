use std::fmt;
use std::path::Path;

use serde_json::Value;

use crate::review_captured::{resolve_offline_review_source, ReviewCapturedError};
use crate::review_source::ReviewSourceOptions;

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
    args.iter().any(|argument| argument == "-o")
}

pub fn native_requires_windows(_context: &str) -> bool {
    cfg!(target_os = "windows")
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
    launch.map_err(ReviewVdiffError::Invalid)
}
