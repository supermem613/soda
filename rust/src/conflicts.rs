use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use git2::Oid;
use serde_json::{json, Value};

use crate::git_engine::GitRepository;

#[derive(Debug)]
pub enum ConflictsError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for ConflictsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for ConflictsError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, ConflictsError> {
    if !args.is_empty() {
        return Err(ConflictsError::Invalid("usage: conflicts".to_owned()));
    }

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| ConflictsError::Failed(error.to_string()))?;
    let mut entries: BTreeMap<String, [Option<Oid>; 3]> = BTreeMap::new();
    for entry in repository
        .list_index_entries()
        .map_err(|error| ConflictsError::Failed(error.to_string()))?
    {
        let side = match entry.stage {
            1..=3 => (entry.stage - 1) as usize,
            _ => continue,
        };
        entries.entry(entry.path).or_default()[side] = Some(entry.oid);
    }

    entries
        .into_iter()
        .map(|(path, sides)| {
            Ok(json!({
                "path": path,
                "cls": [],
                "currentRef": null,
                "otherRef": null,
                "base": read_side(&repository, sides[0])?,
                "ours": read_side(&repository, sides[1])?,
                "theirs": read_side(&repository, sides[2])?,
            }))
        })
        .collect::<Result<Vec<_>, ConflictsError>>()
        .map(Value::Array)
}

fn read_side(
    repository: &GitRepository,
    oid: Option<Oid>,
) -> Result<Option<String>, ConflictsError> {
    oid.map(|oid| {
        repository
            .read_blob(oid)
            .map(|bytes| encode_base64(&bytes))
            .map_err(|error| ConflictsError::Failed(error.to_string()))
    })
    .transpose()
}

fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);

    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = u32::from(*chunk.get(1).unwrap_or(&0));
        let third = u32::from(*chunk.get(2).unwrap_or(&0));
        let value = (first << 16) | (second << 8) | third;

        encoded.push(ALPHABET[((value >> 18) & 0x3f) as usize] as char);
        encoded.push(ALPHABET[((value >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            encoded.push(ALPHABET[((value >> 6) & 0x3f) as usize] as char);
        } else {
            encoded.push('=');
        }
        if chunk.len() > 2 {
            encoded.push(ALPHABET[(value & 0x3f) as usize] as char);
        } else {
            encoded.push('=');
        }
    }

    encoded
}
