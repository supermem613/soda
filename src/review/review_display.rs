use std::fmt;

use serde_json::Value;
use soda_ui_contract::{
    DisplayRow, FileStatus, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset,
};

use crate::review_records::{diff_operations, DiffOp};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DisplayError {
    InvalidFile,
    MissingPath,
    MissingText { path: String, side: &'static str },
}

impl fmt::Display for DisplayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFile => formatter.write_str("native display requires a file record"),
            Self::MissingPath => formatter.write_str("native display file has no path"),
            Self::MissingText { path, side } => {
                write!(
                    formatter,
                    "native display: {side} full text unavailable for {path}"
                )
            }
        }
    }
}

impl std::error::Error for DisplayError {}

pub fn project_text_file(record: &Value) -> Result<TextFile, DisplayError> {
    if record.get("kind").and_then(Value::as_str) != Some("file") {
        return Err(DisplayError::InvalidFile);
    }
    let path = record
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or(DisplayError::MissingPath)?
        .to_owned();
    let old = source_side(record, "oldContent", "orig", "add").ok_or_else(|| {
        DisplayError::MissingText {
            path: path.clone(),
            side: "old",
        }
    })?;
    let new = source_side(record, "newContent", "changed", "delete").ok_or_else(|| {
        DisplayError::MissingText {
            path: path.clone(),
            side: "new",
        }
    })?;
    let rows = project_rows(old, new);
    Ok(TextFile {
        path,
        status: file_status_from_record(record),
        notice: None,
        old: TextSnapshot::new(old.to_owned()),
        new: TextSnapshot::new(new.to_owned()),
        rows,
    })
}

/// Preserve the strict full-text projector while admitting captured records
/// whose text is unavailable. One such file must not strand the other files.
pub fn project_captured_file(record: &Value) -> Result<TextFile, DisplayError> {
    if record.get("kind").and_then(Value::as_str) == Some("merge") {
        let path = captured_path(record)?;
        return Ok(notice_file(
            path.clone(),
            file_status_from_record(record).or(Some(FileStatus::Modified)),
            format!(
                "Merge preview — {path}\nCaptured input is read-only. Merge resolution is unavailable in this viewer."
            ),
        ));
    }
    match project_text_file(record) {
        Ok(file) => Ok(file),
        Err(DisplayError::MissingText { path, side }) => {
            let binary = record.get("binary").and_then(Value::as_bool) == Some(true)
                || ["orig", "changed"].iter().any(|name| {
                    record
                        .get(name)
                        .and_then(|value| value.get("encoding"))
                        .and_then(Value::as_str)
                        == Some("base64")
                });
            let text = if binary {
                format!(
                    "Binary content — {path}\nCaptured input is read-only. Source text is unavailable."
                )
            } else if record
                .get("diff")
                .and_then(Value::as_str)
                .filter(|p| !p.is_empty())
                .is_some()
            {
                format!(
                    "Captured patch only — {path}\nFull source text is unavailable. No source reconstruction or mutation."
                )
            } else {
                format!(
                    "Source unavailable — {path}\nCaptured input is read-only. {side} full text is unavailable."
                )
            };
            Ok(notice_file(path, file_status_from_record(record), text))
        }
        Err(error) => Err(error),
    }
}

fn captured_path(record: &Value) -> Result<String, DisplayError> {
    record
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .ok_or(DisplayError::MissingPath)
}

fn file_status_from_record(record: &Value) -> Option<FileStatus> {
    match record.get("action").and_then(Value::as_str) {
        Some("add") => Some(FileStatus::Added),
        Some("delete") => Some(FileStatus::Deleted),
        Some("edit" | "rename" | "merge" | "integrate") => Some(FileStatus::Modified),
        _ => None,
    }
}

fn notice_file(path: String, status: Option<FileStatus>, notice: String) -> TextFile {
    TextFile {
        path,
        status,
        notice: Some(notice),
        old: TextSnapshot::new(String::new()),
        new: TextSnapshot::new(String::new()),
        rows: Vec::new(),
    }
}

fn source_lines(text: &str) -> (Vec<String>, Vec<SourceLine>) {
    let mut offset = 0;
    let mut spans = Vec::new();
    let mut lines = Vec::new();
    for (index, line) in text.split_inclusive('\n').enumerate() {
        spans.push(SourceLine {
            number: index + 1,
            start: Utf8Offset(offset),
            end: Utf8Offset(offset + line.len()),
        });
        offset += line.len();
        // Compare line bodies consistently with Git's working-tree EOL handling.
        // Spans still refer to each side's original bytes, including terminators.
        lines.push(
            line.strip_suffix("\r\n")
                .map_or_else(|| line.to_owned(), |body| format!("{body}\n")),
        );
    }
    (lines, spans)
}

fn project_rows(old: &str, new: &str) -> Vec<DisplayRow> {
    let (old_lines, old_spans) = source_lines(old);
    let (new_lines, new_spans) = source_lines(new);
    let mut old_index = 0;
    let mut new_index = 0;
    diff_operations(&old_lines, &new_lines)
        .into_iter()
        .map(|operation| match operation {
            DiffOp::Common => {
                let row = DisplayRow {
                    kind: RowKind::Context,
                    old: Some(old_spans[old_index]),
                    new: Some(new_spans[new_index]),
                };
                old_index += 1;
                new_index += 1;
                row
            }
            DiffOp::Delete => {
                let row = DisplayRow {
                    kind: RowKind::Delete,
                    old: Some(old_spans[old_index]),
                    new: None,
                };
                old_index += 1;
                row
            }
            DiffOp::Insert => {
                let row = DisplayRow {
                    kind: RowKind::Insert,
                    old: None,
                    new: Some(new_spans[new_index]),
                };
                new_index += 1;
                row
            }
        })
        .collect()
}

fn source_side<'a>(
    record: &'a Value,
    direct: &str,
    inline: &str,
    absent_action: &str,
) -> Option<&'a str> {
    text_content(record, direct, inline).or_else(|| {
        (record.get("action").and_then(Value::as_str) == Some(absent_action)
            && record.get("type").and_then(Value::as_str) == Some("text")
            && record.get("binary").and_then(Value::as_bool) != Some(true)
            && record.get(direct).is_none_or(Value::is_null)
            && record.get(inline).is_none_or(Value::is_null))
        .then_some("")
    })
}

fn text_content<'a>(record: &'a Value, direct: &str, inline: &str) -> Option<&'a str> {
    if let Some(text) = record.get(direct).and_then(Value::as_str) {
        return Some(text);
    }
    let reference = record.get(inline)?;
    if reference.get("kind").and_then(Value::as_str) == Some("inline")
        && reference.get("encoding").and_then(Value::as_str) == Some("utf8")
    {
        reference.get("content").and_then(Value::as_str)
    } else {
        None
    }
}

pub fn project_captured_files(records: &[Value]) -> Vec<TextFile> {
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
