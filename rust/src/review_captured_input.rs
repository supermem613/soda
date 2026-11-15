use std::io::{self, Read};
use std::path::Path;

use serde_json::Value;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReviewCapturedInputError {
    Read(String),
    Parse(String),
    InvalidEnvelope {
        message: String,
        hint: Option<String>,
    },
}

pub fn read_review_diff_file(path: &Path) -> Result<Vec<Value>, ReviewCapturedInputError> {
    let bytes = std::fs::read(path).map_err(|error| {
        ReviewCapturedInputError::Read(format!(
            "soda: cannot read sd diff JSON {}: {}",
            path.display(),
            error
        ))
    })?;
    let text = String::from_utf8_lossy(&bytes);
    read_review_diff_json(&text, &path.display().to_string())
}

pub fn read_review_diff_json(
    text: &str,
    source: &str,
) -> Result<Vec<Value>, ReviewCapturedInputError> {
    let parsed: Value = serde_json::from_str(text).map_err(|error| {
        ReviewCapturedInputError::Parse(format!(
            "soda: cannot parse sd diff JSON from {}: {}",
            source, error
        ))
    })?;

    let is_valid = parsed
        .as_object()
        .and_then(|envelope| envelope.get("ok"))
        .is_some_and(|ok| ok == &Value::Bool(true))
        && parsed
            .as_object()
            .and_then(|envelope| envelope.get("command"))
            .is_some_and(|command| command == &Value::String("diff".to_owned()))
        && parsed
            .as_object()
            .and_then(|envelope| envelope.get("data"))
            .and_then(Value::as_array)
            .is_some_and(|records| {
                records
                    .iter()
                    .all(|record| record.is_object() || record.is_array())
            });

    if !is_valid {
        return Err(ReviewCapturedInputError::InvalidEnvelope {
            message: format!("soda: {} is not sd diff JSON output.", source),
            hint: Some("Capture one with: sd diff > diff.json".to_owned()),
        });
    }

    let records = parsed
        .as_object()
        .and_then(|envelope| envelope.get("data"))
        .and_then(Value::as_array)
        .ok_or_else(|| ReviewCapturedInputError::InvalidEnvelope {
            message: format!("soda: {} is not sd diff JSON output.", source),
            hint: Some("Capture one with: sd diff > diff.json".to_owned()),
        })?;

    Ok(records.clone())
}

pub fn read_review_stdin<R: Read>(mut reader: R) -> Result<String, io::Error> {
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
