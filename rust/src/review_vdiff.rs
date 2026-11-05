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

pub fn native_requires_windows(kind: &str) -> String {
    format!(
        "soda: {kind} native vdiff is unsupported on this platform until a native port is available. Windows is required."
    )
}

pub fn run(
    args: &[String],
    working_dir: &Path,
    stdin_text: Option<&str>,
) -> Result<Value, ReviewVdiffError> {
    if args.iter().any(|argument| argument == "-o") {
        return Err(ReviewVdiffError::Invalid(
            "soda: vdiff export -o is removed; use the existing DPK workflows.".to_owned(),
        ));
    }
    {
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
        let offline_dpk = request
            .target
            .as_deref()
            .is_some_and(|target| target.to_ascii_lowercase().ends_with(".dpk"));
        if request.source.stdin || request.source.from_diff.is_some() || offline_dpk {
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
            #[cfg(windows)]
            {
                if no_window {
                    return Err(ReviewVdiffError::Invalid(
                        "soda: captured native vdiff does not support viewerless -w.".to_owned(),
                    ));
                }
                return crate::review_worker_process::launch_native_capture(
                    working_dir,
                    &captured.records,
                )
                .map_err(ReviewVdiffError::Invalid);
            }
            #[cfg(not(windows))]
            {
                // Decode first so malformed input retains its truthful error.
                // Never silently route an accepted native capture to a browser.
                let _ = captured;
                return Err(ReviewVdiffError::Invalid(native_requires_windows(
                    "captured",
                )));
            }
        }
        #[cfg(windows)]
        if !no_window {
            return crate::review_worker_process::launch_native_live(working_dir, &live_args)
                .map_err(ReviewVdiffError::Invalid);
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
}
