//! `streams.json`: the streams, the current stream of each worktree, and their remote branches.

use super::*;
use crate::stream::{named_ref, StreamsState, DEFAULT_STREAM, STREAMS_SCHEMA_VERSION};

const PAYLOAD: &str = "workspace/streams.json";

/// The best record of the streams, or an empty object. It can be out of date. A command that finds
/// no list writes a new one, so the saved copy adds the streams that the list does not have.
pub(super) fn recorded(area: &Area) -> Value {
    let object = |bytes: &[u8]| {
        serde_json::from_slice::<Value>(bytes)
            .ok()
            .filter(|value| value["streams"].is_object())
    };
    let current = fs::read(area.paths.streams_path())
        .ok()
        .and_then(|bytes| object(&bytes));
    let complete = current.as_ref().is_some_and(|list| {
        stream_references(area)
            .iter()
            .all(|(name, _)| list["streams"].get(name).is_some())
    });
    if complete {
        return current.unwrap_or_default();
    }
    let has_streams = |bytes: &[u8]| {
        object(bytes).filter(|value| {
            value["streams"]
                .as_object()
                .is_some_and(|streams| streams.keys().any(|name| name != DEFAULT_STREAM))
        })
    };
    match (current, area.saved(PAYLOAD, has_streams)) {
        (Some(mut current), Some(mut saved)) => {
            if let Some(streams) = current["streams"].as_object_mut() {
                for (name, entry) in std::mem::take(streams) {
                    saved["streams"][name] = entry;
                }
            }
            if saved["defaultBranch"].is_null() {
                saved["defaultBranch"] = current["defaultBranch"].take();
            }
            saved
        }
        (Some(only), None) | (None, Some(only)) => only,
        (None, None) => Value::Object(Map::new()),
    }
}

fn read(area: &Area) -> Result<Option<StreamsState>, String> {
    let state = crate::stream::read_streams_state_file(&area.paths.streams_path())?;
    match state {
        Some(state) if state.schema_version != STREAMS_SCHEMA_VERSION => Err(format!(
            "the stream list has version {}, and this sd uses version {STREAMS_SCHEMA_VERSION}",
            state.schema_version
        )),
        state => Ok(state),
    }
}

fn stream_references(area: &Area) -> Vec<(String, Oid)> {
    let Ok(repository) = area.repository() else {
        return Vec::new();
    };
    let Ok(references) = repository.references_glob("refs/sd/streams/*") else {
        return Vec::new();
    };
    references
        .flatten()
        .filter_map(|reference| {
            let name = reference.name().ok()?.strip_prefix("refs/sd/streams/")?;
            Some((name.to_owned(), reference.target()?))
        })
        .collect()
}

pub(super) fn inspect(area: &Area) -> Vec<Damage> {
    let path = area.paths.streams_path();
    let problem = match read(area) {
        Err(error) => error,
        Ok(None) => {
            // Soda creates the list with the first stream command.
            let detached = area
                .worktrees()
                .iter()
                .any(|(_, folder)| git::head_text(folder).is_some_and(|head| !head.contains(':')));
            if !detached && stream_references(area).is_empty() {
                return Vec::new();
            }
            "the stream list is missing, but the repository has streams".to_owned()
        }
        Ok(Some(state)) => {
            let unlisted = stream_references(area)
                .into_iter()
                .map(|(name, _)| name)
                .filter(|name| !state.streams.contains_key(name))
                .collect::<Vec<_>>();
            if unlisted.is_empty() {
                return lost_references(area, &state);
            }
            format!("the stream list misses: {}", unlisted.join(", "))
        }
    };
    vec![Damage::new("streams", &path, problem, rebuild)]
}

/// A stream with a recorded tip must have its Git ref.
fn lost_references(area: &Area, state: &StreamsState) -> Vec<Damage> {
    let present = stream_references(area)
        .into_iter()
        .map(|(name, _)| name)
        .collect::<BTreeSet<_>>();
    state
        .streams
        .iter()
        .filter(|(name, entry)| {
            *name != DEFAULT_STREAM && entry.tip.is_some() && !present.contains(*name)
        })
        .map(|(name, _)| {
            let name = name.clone();
            let reference = named_ref(&name);
            Damage::new(
                "git-reference",
                &area.common.join(&reference),
                format!("stream {name} has no Git reference"),
                move |area| {
                    if let Some(tip) = git::last_known_tip(area, &reference) {
                        area.repository()?
                            .reference(&reference, tip, true, "sd doctor fix")
                            .map_err(|error| error.message().to_owned())?;
                        return Ok(format!("{name} names its last known commit {tip} again"));
                    }
                    rebuild(area)
                },
            )
        })
        .collect()
}

/// Keeps what the old list or a saved copy says about each stream, and takes from Git which
/// streams exist and where each worktree is.
fn rebuild(area: &Area) -> Result<String, String> {
    let old = recorded(area);
    let references = stream_references(area);
    let now = timestamp();
    let mut streams = Map::new();
    let known = |name: &str| {
        old["streams"]
            .get(name)
            .filter(|entry| entry.is_object())
            .cloned()
    };
    let entry = |name: &str| {
        let mut entry = known(name).unwrap_or_else(|| Value::Object(Map::new()));
        entry["name"] = Value::String(name.to_owned());
        if !entry["createdAt"].is_string() {
            entry["createdAt"] = Value::String(now.clone());
        }
        entry
    };
    streams.insert(DEFAULT_STREAM.to_owned(), entry(DEFAULT_STREAM));
    let mut lost = Vec::new();
    for (name, tip) in &references {
        if known(name).is_none() {
            lost.push(name.clone());
        }
        let mut stream = entry(name);
        stream["tip"] = Value::String(tip.to_string());
        streams.insert(name.clone(), stream);
    }
    let mut current = Map::new();
    let worktrees = area.worktrees();
    for (worktree, folder) in &worktrees {
        let recorded = old["current"][worktree].as_str();
        let head = git::head_text(folder).and_then(|head| Oid::from_str(&head).ok());
        let at_head = |name: &str| {
            references
                .iter()
                .any(|(other, tip)| other == name && Some(*tip) == head)
        };
        let name = recorded
            .filter(|name| at_head(name))
            .or_else(|| Some(worktree.as_str()).filter(|name| at_head(name)))
            .or_else(|| {
                references
                    .iter()
                    .filter(|(name, _)| !worktrees.iter().any(|(other, _)| other == name))
                    .find(|(_, tip)| Some(*tip) == head)
                    .map(|(name, _)| name.as_str())
            })
            .unwrap_or(DEFAULT_STREAM)
            .to_owned();
        current.insert(worktree.clone(), Value::String(name));
    }
    let mut state = Map::new();
    state.insert(
        "schemaVersion".to_owned(),
        Value::from(STREAMS_SCHEMA_VERSION),
    );
    state.insert("streams".to_owned(), Value::Object(streams));
    state.insert("current".to_owned(), Value::Object(current));
    let branch = old["defaultBranch"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| default_branch(area));
    if let Some(branch) = branch {
        state.insert("defaultBranch".to_owned(), Value::String(branch));
    }
    let state = serde_json::from_value::<StreamsState>(Value::Object(state))
        .map_err(|error| error.to_string())?;
    let path = area.paths.streams_path();
    area.set_aside(&path)?;
    crate::stream::write_streams_state_file(&path, &state)?;
    Ok(if lost.is_empty() {
        "Rebuilt the stream list from Git and the last saved copy".to_owned()
    } else {
        format!(
            "Rebuilt the stream list from Git. The remote branch of {} is not known, so bind it again with `sd stream bind`",
            lost.join(", ")
        )
    })
}

fn default_branch(area: &Area) -> Option<String> {
    let head = git::head_text(&area.common)?;
    if let Some(branch) = head.strip_prefix("ref: refs/heads/") {
        return Some(branch.to_owned());
    }
    let repository = area.repository().ok()?;
    let remote = repository
        .find_reference("refs/remotes/origin/HEAD")
        .ok()
        .and_then(|reference| {
            let target = reference.symbolic_target().ok()??.to_owned();
            target
                .strip_prefix("refs/remotes/origin/")
                .map(str::to_owned)
        });
    remote
        .into_iter()
        .chain(["main".to_owned(), "master".to_owned()])
        .find(|name| {
            repository
                .find_branch(name, git2::BranchType::Local)
                .is_ok()
        })
}
