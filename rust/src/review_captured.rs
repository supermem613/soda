use std::fmt;
use std::path::Path;

use serde_json::Value;

use crate::dpk_diff::{self, DpkDiffError};
use crate::path_policy::resolve_filesystem_artifact_path;
use crate::review_captured_input::{
    read_review_diff_file, read_review_diff_json, ReviewCapturedInputError,
};
use crate::review_source::{
    assert_review_source_selector, ResolvedReviewSource, ReviewSourceError, ReviewSourceKind,
    ReviewSourceOptions,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapturedReviewSource {
    pub records: Vec<Value>,
    pub source: Option<ResolvedReviewSource>,
}

#[derive(Debug)]
pub enum ReviewCapturedError {
    Selector(ReviewSourceError),
    Input(ReviewCapturedInputError),
    Dpk(DpkDiffError),
    MissingStdin,
    Failed(String),
}

impl fmt::Display for ReviewCapturedError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Selector(error) => formatter.write_str(&error.message),
            Self::Input(error) => match error {
                ReviewCapturedInputError::Read(message)
                | ReviewCapturedInputError::Parse(message) => formatter.write_str(message),
                ReviewCapturedInputError::InvalidEnvelope { message, .. } => {
                    formatter.write_str(message)
                }
            },
            Self::Dpk(error) => error.fmt(formatter),
            Self::MissingStdin => {
                formatter.write_str("soda: stdin source selected without supplied input.")
            }
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ReviewCapturedError {}

pub fn resolve_offline_review_source(
    command_name: &str,
    target: Option<&str>,
    options: &ReviewSourceOptions,
    stdin_text: Option<&str>,
    working_dir: &Path,
) -> Result<Option<CapturedReviewSource>, ReviewCapturedError> {
    assert_review_source_selector(command_name, target, options)
        .map_err(ReviewCapturedError::Selector)?;

    if options.stdin {
        let text = stdin_text.ok_or(ReviewCapturedError::MissingStdin)?;
        let records = read_review_diff_json(text, "stdin").map_err(ReviewCapturedError::Input)?;
        return Ok(Some(CapturedReviewSource {
            records,
            source: None,
        }));
    }

    if let Some(path) = options.from_diff.as_deref().filter(|path| !path.is_empty()) {
        let path = resolve_filesystem_artifact_path(working_dir, Path::new(path));
        let records = read_review_diff_file(&path).map_err(ReviewCapturedError::Input)?;
        return Ok(Some(CapturedReviewSource {
            records,
            source: None,
        }));
    }

    let Some(target) = target else {
        return Ok(None);
    };
    if !target.to_ascii_lowercase().ends_with(".dpk") {
        return Ok(None);
    }

    let dpk_path = resolve_filesystem_artifact_path(working_dir, Path::new(target));
    let rendered = if cfg!(windows) && command_name == "vdiff" {
        dpk_diff::render_with_full_text(&dpk_path, working_dir)
    } else {
        dpk_diff::render(&dpk_path, working_dir)
    }
    .map_err(ReviewCapturedError::Dpk)?;
    let mut records = match rendered {
        Value::Array(records) => records,
        _ => {
            return Err(ReviewCapturedError::Failed(
                "soda: DPK renderer returned no metadata record.".to_owned(),
            ))
        }
    };
    let metadata = records
        .first_mut()
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            ReviewCapturedError::Failed(
                "soda: DPK renderer returned no metadata record.".to_owned(),
            )
        })?;
    metadata.insert("sourceKind".to_owned(), Value::String("dpk".to_owned()));
    metadata.insert("sourceId".to_owned(), Value::String(target.to_owned()));

    Ok(Some(CapturedReviewSource {
        records,
        source: Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Dpk,
            id: target.to_owned(),
            stream: None,
            c: None,
            dpk_path: Some(dpk_path.display().to_string()),
        }),
    }))
}
