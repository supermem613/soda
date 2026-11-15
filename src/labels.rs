use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::git_engine::{GitRepository, TagSignature};

#[derive(Debug)]
pub enum LabelsError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for LabelsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for LabelsError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, LabelsError> {
    let pattern = match args {
        [] => None,
        [pattern] => Some(pattern.as_str()),
        _ => return Err(LabelsError::Invalid("usage: labels [pattern]".to_owned())),
    };

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| LabelsError::Failed(error.to_string()))?;
    let records = repository
        .list_tags(pattern)
        .map_err(|error| LabelsError::Failed(error.to_string()))?
        .into_iter()
        .map(|name| json!({ "label": name }))
        .collect();

    Ok(Value::Array(records))
}

pub fn run_label(args: &[String], requested_root: &Path) -> Result<Value, LabelsError> {
    let action = parse_label_args(args)?;
    let repository = GitRepository::discover(requested_root)
        .map_err(|error| LabelsError::Failed(error.to_string()))?;

    match action {
        LabelAction::Delete { name } => {
            repository.delete_tag(name).map_err(|error| {
                LabelsError::Failed(format!("could not delete label {name}: {error}"))
            })?;
            Ok(json!([{ "label": name, "action": "deleted" }]))
        }
        LabelAction::Create { name, message } => {
            let action = if let Some(message) = message {
                let signature = annotated_signature(&repository)?;
                repository
                    .create_annotated_tag(name, None, &signature, message)
                    .map_err(|error| {
                        LabelsError::Failed(format!("could not create label {name}: {error}"))
                    })?;
                "created-annotated"
            } else {
                repository
                    .create_lightweight_tag(name, None)
                    .map_err(|error| {
                        LabelsError::Failed(format!("could not create label {name}: {error}"))
                    })?;
                "created"
            };
            Ok(json!([{ "label": name, "action": action }]))
        }
    }
}

enum LabelAction<'a> {
    Create {
        name: &'a str,
        message: Option<&'a str>,
    },
    Delete {
        name: &'a str,
    },
}

fn parse_label_args(args: &[String]) -> Result<LabelAction<'_>, LabelsError> {
    if args.first().is_some_and(|argument| argument == "delete") {
        return match args {
            [_, name] => Ok(LabelAction::Delete { name }),
            _ => Err(LabelsError::Invalid(
                "usage: label delete <name>".to_owned(),
            )),
        };
    }

    let mut name = None;
    let mut message = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-d" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(LabelsError::Invalid(
                        "usage: label [-d <annotated-msg>] <name>".to_owned(),
                    ));
                };
                if message.replace(value.as_str()).is_some() {
                    return Err(LabelsError::Invalid(
                        "usage: label [-d <annotated-msg>] <name>".to_owned(),
                    ));
                }
            }
            argument if argument.starts_with('-') => {
                return Err(LabelsError::Invalid(
                    "usage: label [-d <annotated-msg>] <name>".to_owned(),
                ));
            }
            argument => {
                if name.replace(argument).is_some() {
                    return Err(LabelsError::Invalid(
                        "usage: label [-d <annotated-msg>] <name>".to_owned(),
                    ));
                }
            }
        }
        index += 1;
    }

    name.map(|name| LabelAction::Create { name, message })
        .ok_or_else(|| LabelsError::Invalid("usage: label [-d <annotated-msg>] <name>".to_owned()))
}

fn annotated_signature(repository: &GitRepository) -> Result<TagSignature, LabelsError> {
    let name = repository
        .local_config_value("user.name")
        .map_err(|error| LabelsError::Failed(error.to_string()))?
        .ok_or_else(|| LabelsError::Failed("repository user.name is not configured".to_owned()))?;
    let email = repository
        .local_config_value("user.email")
        .map_err(|error| LabelsError::Failed(error.to_string()))?
        .ok_or_else(|| LabelsError::Failed("repository user.email is not configured".to_owned()))?;
    let timestamp_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| LabelsError::Failed("system clock is before Unix epoch".to_owned()))?
        .as_secs() as i64;

    Ok(TagSignature {
        name,
        email,
        timestamp_seconds,
        offset_minutes: 0,
    })
}
