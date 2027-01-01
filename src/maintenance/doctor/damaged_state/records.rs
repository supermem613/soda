//! The files in `.sd`: layout, configs, identity, undo history, and the records of each worktree.

use super::*;
use crate::undo::UndoHistory;

pub(super) fn inspect_layout(area: &Area) -> Vec<Damage> {
    let paths = &area.paths;
    let mut folders = vec![
        paths.root().to_path_buf(),
        paths.worktrees_root(),
        paths.journal_dir(),
        paths.journal_undo_dir(),
        paths.journal_undo_snapshots_root(),
        paths.shelves_root(),
        paths.locks_dir(),
        paths.ref_locks_dir(),
        paths.damaged_state_root(),
        paths.aborted_conflicts_root(),
    ];
    folders.extend(
        area.worktrees()
            .iter()
            .map(|(name, _)| paths.worktree_dir(name)),
    );
    let files = [
        paths.config_path(),
        paths.meta_path(),
        paths.repo_id_path(),
        paths.counter_path(),
        paths.streams_path(),
        paths.shelf_manifest_path(),
        paths.journal_undo_history_path(),
        paths.resolution_cache_path(),
        paths.git_interlock_meta_path(),
    ];
    let wrong = |path: &PathBuf, folder: bool| {
        fs::symlink_metadata(path).is_ok_and(|kind| {
            if folder {
                kind.is_file()
            } else {
                kind.is_dir()
            }
        })
    };
    let damage = |path: PathBuf, folder: bool| {
        let target = path.clone();
        let (found, expected) = if folder {
            ("file", "folder")
        } else {
            ("folder", "file")
        };
        Damage::new(
            "layout",
            &path,
            format!("a {found} is in the place of a {expected}"),
            move |area| {
                // The backup folder can be below the damaged path, so move the item out first.
                let parked = area
                    .common
                    .join(format!("sd-parked-{}", uuid::Uuid::new_v4()));
                fs::rename(&target, &parked).map_err(|error| describe(&target, &error))?;
                if folder {
                    fs::create_dir_all(&target).map_err(|error| describe(&target, &error))?;
                }
                let name = target.file_name().unwrap_or_default();
                let backup = area.backup_folder()?.join("layout").join(name);
                copy_tree(&parked, &backup)?;
                let removed = if folder {
                    fs::remove_file(&parked)
                } else {
                    fs::remove_dir_all(&parked)
                };
                removed.map_err(|error| describe(&parked, &error))?;
                Ok(format!("Moved the {found} to the backup"))
            },
        )
    };
    folders
        .into_iter()
        .filter(|path| wrong(path, true))
        .map(|path| damage(path, true))
        .chain(
            files
                .into_iter()
                .filter(|path| wrong(path, false))
                .map(|path| damage(path, false)),
        )
        .collect()
}

pub(super) fn inspect_configs(area: &Area) -> Vec<Damage> {
    let mut found = Vec::new();
    // The workspace config names the profile folder, so its repair comes first.
    let workspace = area.paths.config_path();
    let profile = area
        .profile()
        .or_else(|_| {
            crate::config::platform_home_dir()
                .map(|home| crate::sidequest_registry::profile_dir(&home))
                .map_err(|error| error.to_string())
        })
        .map(|folder| folder.join("config.json"));
    for (path, payload) in [
        (Some(workspace), Some("workspace/config.json")),
        (profile.ok(), None),
    ] {
        let Some(path) = path else { continue };
        let Err(error) = crate::config::inspect_config_file(&path) else {
            continue;
        };
        let target = path.clone();
        found.push(Damage::new("config", &path, error.to_string(), move |area| {
            let damaged = fs::read(&target).unwrap_or_default();
            let saved = payload.and_then(|payload| {
                area.saved(payload, |bytes| {
                    serde_json::from_slice::<Value>(bytes).ok().filter(Value::is_object)
                })
            });
            area.set_aside(&target)?;
            let result = crate::config::recover_config_file(&target, &damaged, saved)
                .map_err(|error| error.to_string())?;
            Ok(match result {
                Some(dropped) if dropped.is_empty() => "Kept all settings".to_owned(),
                Some(dropped) => format!(
                    "Kept the valid settings. These were not valid and have their default value: {}",
                    dropped.join(", ")
                ),
                None => "No setting could be read, so all have their default value".to_owned(),
            })
        }));
    }
    found
}

fn valid_identity(text: &str) -> bool {
    uuid::Uuid::parse_str(text.trim()).is_ok()
}

pub(super) fn identity(area: &Area) -> Option<String> {
    fs::read_to_string(area.paths.repo_id_path())
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

pub(super) fn inspect_identity(area: &Area) -> Vec<Damage> {
    let mut found = Vec::new();
    let path = area.paths.repo_id_path();
    let readable = fs::read_to_string(&path).is_ok_and(|text| valid_identity(&text));
    if !readable {
        let target = path.clone();
        found.push(Damage::new(
            "repo-id",
            &path,
            "the identity of this repository is missing or damaged",
            move |area| {
                let known = registered_identity(area);
                let value = known
                    .clone()
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                area.set_aside(&target)?;
                sidecar::write_bytes_atomic(&target, format!("{value}\n").as_bytes())
                    .map_err(|error| error.to_string())?;
                Ok(if known.is_some() {
                    "Restored it from the sidequest list".to_owned()
                } else {
                    "Wrote a new identity, because no sidequest uses the old one".to_owned()
                })
            },
        ));
    }
    let meta = area.paths.meta_path();
    let problem = match fs::read(&meta) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => Some(describe(&meta, &error)),
        Ok(bytes) => match serde_json::from_slice::<workspace_init::RepoMeta>(&bytes) {
            Err(error) => Some(error.to_string()),
            Ok(value) if value.version > workspace_init::META_VERSION => Some(format!(
                "a newer sd wrote this repository data (version {}, and this sd uses version {})",
                value.version,
                workspace_init::META_VERSION
            )),
            // The undo upgrade converts an older version.
            Ok(_) => None,
        },
    };
    if let Some(problem) = problem {
        let target = meta.clone();
        found.push(Damage::new("repo-meta", &meta, problem, move |area| {
            area.set_aside(&target)?;
            Ok("Moved it to the backup and wrote new data".to_owned())
        }));
    }
    found
}

/// Other sidequests of this repository know its identity.
fn registered_identity(area: &Area) -> Option<String> {
    let profile = area.profile().ok()?;
    let registry = crate::sidequest_registry::read_profile_sidequests(&profile).ok()?;
    let root = interlock::normalize_path(&area.root);
    registry
        .sidequests
        .values()
        .filter(|entry| {
            interlock::paths_equal(
                &interlock::normalize_path(Path::new(&entry.repo_root)),
                &root,
            )
        })
        .filter_map(|entry| entry.repo_identity.clone())
        .find(|text| valid_identity(text))
}

pub(super) fn inspect_undo_history(area: &Area) -> Vec<Damage> {
    let mut found = Vec::new();
    let history = area.paths.journal_undo_history_path();
    if let Err(error) = undo::read_history(&history) {
        let target = history.clone();
        found.push(Damage::new(
            "undo-history",
            &history,
            error.to_string(),
            move |area| {
                let damaged = fs::read(&target).unwrap_or_default();
                area.set_aside(&target)?;
                let (kept, lost) = readable_operations(&target, &damaged);
                undo::write_history(&target, &kept).map_err(|error| error.to_string())?;
                Ok(match (kept.undo.len() + kept.redo.len(), lost) {
                    (0, _) => "No saved operation could be read, so undo starts empty".to_owned(),
                    (kept, 0) => format!("Kept all {kept} saved operation(s)"),
                    (kept, lost) => format!("Kept {kept} saved operation(s) and dropped {lost}"),
                })
            },
        ));
    }
    if workspace_init::format_mismatch(&area.root).is_some() {
        // The undo upgrade reads the older form of the next file.
        return found;
    }
    let record = undo::restore_record_path(&history);
    if let Err(error) = undo::read_restore_record(&history) {
        let target = record.clone();
        found.push(Damage::new(
            "undo-restore",
            &record,
            error.to_string(),
            move |area| {
                area.set_aside(&target)?;
                Ok(
                    "Cleared the record of an interrupted undo. The files stay as they are"
                        .to_owned(),
                )
            },
        ));
    }
    found
}

/// An operation can be undone only after every newer one, so the entries below a damaged one go
/// too. The newest entry is the last one.
fn readable_operations(path: &Path, damaged: &[u8]) -> (UndoHistory, usize) {
    let value = serde_json::from_slice::<Value>(damaged).unwrap_or_default();
    let mut kept = UndoHistory::default();
    let mut lost = 0;
    let stacks = [("undo", &mut kept.undo), ("redo", &mut kept.redo)];
    for (name, stack) in stacks {
        let entries = value[name].as_array().map_or(&[][..], Vec::as_slice);
        for entry in entries.iter().rev() {
            let Some(operation) = undo::readable_operation(path, entry) else {
                break;
            };
            stack.push(operation);
        }
        stack.reverse();
        lost += entries.len() - stack.len();
    }
    (kept, lost)
}

pub(super) fn inspect_worktrees(area: &Area) -> Vec<Damage> {
    let names = fs::read_dir(area.paths.worktrees_root())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        // The folder itself can be missing, and only Git knows its name then.
        .chain(area.worktrees().into_iter().map(|(name, _)| name))
        .collect::<BTreeSet<_>>();
    names
        .iter()
        .flat_map(|name| inspect_worktree(area, name))
        .collect()
}

fn inspect_worktree(area: &Area, name: &str) -> Vec<Damage> {
    let paths = &area.paths;
    let mut found = Vec::new();
    let pending = paths.pending_path(name);
    let older = matches!(
        sidecar::inspect_legacy_pending_version(&pending),
        Ok(Some(_))
    );
    if !older {
        let empty = crate::workspace::default_pending_state(String::new());
        let problem = match sidecar::read_pending(&pending, empty) {
            Err(error) => Some(error.to_string()),
            Ok((state, true)) => state
                .changelists
                .values()
                .flat_map(|changelist| &changelist.files)
                .find(|file| !is_inside(&file.depot_path) || !is_inside(&file.workspace_path))
                .map(|file| format!("{} is not a path in this repository", file.depot_path)),
            Ok((_, false)) => saved_pending(area, name, &pending)
                .filter(|state| state.changelists.len() > 1)
                .map(|_| "the list of changelists is missing".to_owned()),
        };
        if let Some(problem) = problem {
            let (target, name) = (pending.clone(), name.to_owned());
            found.push(Damage::new("pending", &pending, problem, move |area| {
                recover_pending(area, &name, &target)
            }));
        }
    }
    let state = paths.state_path(name);
    let empty = sidecar::WorkspaceState {
        version: sidecar::STATE_VERSION,
        last_known_head: None,
        last_reconcile_at: None,
        stale_checkout: None,
    };
    if let Err(error) = sidecar::read_state_strict(&state, empty) {
        found.push(clear(
            "workspace-state",
            &state,
            error.to_string(),
            "The next command writes it again from Git",
        ));
    }
    let carry = paths.carry_journal_path(name);
    if fs::symlink_metadata(&carry).is_ok() {
        // Only the first sd versions wrote this file, and none of the current commands can end it.
        found.push(clear(
            "carry-journal",
            &carry,
            "a record of an interrupted command of an old sd version blocks this worktree"
                .to_owned(),
            "Cleared it. The files stay as they are",
        ));
    }
    let unsubmit = paths.unsubmit_transaction_path(name);
    if let Err(error) = crate::transaction_markers::inspect_unsubmit_transaction(&unsubmit) {
        found.push(clear(
            "unsubmit",
            &unsubmit,
            error,
            "Cleared the record of an interrupted unsubmit. Git HEAD and the files stay as they are",
        ));
    }
    found.extend(inspect_merge(area, name));
    found
}

fn clear(kind: &'static str, path: &Path, problem: String, result: &'static str) -> Damage {
    let target = path.to_path_buf();
    Damage::new(kind, path, problem, move |area| {
        area.set_aside(&target)?;
        Ok(result.to_owned())
    })
}

fn inspect_merge(area: &Area, name: &str) -> Option<Damage> {
    let merge = area.paths.merge_transaction_path(name);
    let conflicts = area.paths.conflicts_path(name);
    let transaction = crate::transaction_markers::read_merge_transaction(&merge);
    let store = crate::conflicts::read_conflict_store(&conflicts);
    let (path, problem) = match (transaction, store) {
        (Err(error), _) => (merge.clone(), error),
        (_, Err(error)) => (conflicts.clone(), error.to_string()),
        (Ok(Some(_)), Ok((_, false))) => (
            conflicts.clone(),
            "a merge is open, but its conflict list is missing".to_owned(),
        ),
        _ => return None,
    };
    let name = name.to_owned();
    Some(Damage::new("conflict", &path, problem, move |area| {
        let folder = area.worktree_folder(&name);
        // The abort makes its own backup, together with the files that it changes.
        let aborted = folder.map(|folder| crate::merge::abort_unreadable(&folder));
        if let Some(Ok(Some(receipt))) = &aborted {
            let files = |key: &str| {
                let list = receipt[0][key].as_array().cloned().unwrap_or_default();
                list.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let backup = receipt[0]["backup"].as_str().unwrap_or_default();
            return Ok(match (files("restored"), files("check")) {
                (restored, _) if !restored.is_empty() => format!(
                    "Aborted the merge. Restored {restored} from HEAD. The merged files are in {backup}"
                ),
                (_, check) if !check.is_empty() => format!(
                    "Closed the merge and changed no file. Look for conflict markers in: {check}. The records are in {backup}"
                ),
                _ => format!("Closed the merge. The records are in {backup}"),
            });
        }
        area.set_aside(&merge)?;
        area.set_aside(&conflicts)?;
        Ok(
            "Closed the merge and changed no file. Look for conflict markers in the changed files"
                .to_owned(),
        )
    }))
}

fn is_inside(path: &str) -> bool {
    let path = path.strip_prefix("//depot/").unwrap_or(path);
    !path.is_empty() && !path.split(['/', '\\']).any(|part| part == "..")
}

fn saved_pending(area: &Area, name: &str, path: &Path) -> Option<sidecar::PendingState> {
    let payload = format!("workspace/worktrees/{name}/pending.json");
    area.saved(&payload, |bytes| sidecar::parse_pending(path, bytes).ok())
}

/// Keeps each entry that is still valid. A file that loses its entry goes to the default
/// changelist with the next command, because Soda finds changed files itself.
fn recover_pending(area: &Area, name: &str, path: &Path) -> Result<String, String> {
    let damaged = fs::read(path).unwrap_or_default();
    let salvaged = serde_json::from_slice::<Value>(&damaged)
        .ok()
        .and_then(|value| valid_entries(path, &value));
    let (state, result) = if let Some((state, lost)) = salvaged {
        let result = if lost.is_empty() {
            "Kept all changelists".to_owned()
        } else {
            format!("Kept the valid entries and dropped: {}", lost.join(", "))
        };
        (state, result)
    } else if let Some(state) = saved_pending(area, name, path) {
        (
            state,
            "Restored the changelists from the last saved copy. Files of a newer changelist are in default"
                .to_owned(),
        )
    } else {
        (
            crate::workspace::default_pending_state(timestamp()),
            "No saved copy exists, so all changed files are in the default changelist".to_owned(),
        )
    };
    area.set_aside(path)?;
    WorkspaceStore::write_pending_to_path(path, &state).map_err(|error| error.to_string())?;
    Ok(result)
}

fn valid_entries(path: &Path, value: &Value) -> Option<(sidecar::PendingState, Vec<String>)> {
    let empty = serde_json::to_value(crate::workspace::default_pending_state(timestamp())).ok()?;
    let parse = |value: &Value| {
        sidecar::parse_pending(path, &serde_json::to_vec(value).unwrap_or_default()).ok()
    };
    let mut kept = empty.clone();
    let mut lost = Vec::new();
    for (name, changelist) in value["changelists"].as_object()? {
        let mut shell = changelist.clone();
        shell["files"] = Value::Array(Vec::new());
        let mut trial = kept.clone();
        trial["changelists"][name] = shell;
        if !changelist.is_object() || parse(&trial).is_none() {
            lost.push(format!("changelist {name}"));
            continue;
        }
        kept = trial;
        for file in changelist["files"].as_array().into_iter().flatten() {
            let inside = ["depotPath", "workspacePath"]
                .iter()
                .all(|key| file[key].as_str().is_some_and(is_inside));
            let mut trial = kept.clone();
            trial["changelists"][name]["files"]
                .as_array_mut()?
                .push(file.clone());
            if inside && parse(&trial).is_some() {
                kept = trial;
            } else {
                let label = file["depotPath"]
                    .as_str()
                    .unwrap_or("a file without a path");
                lost.push(format!("{label} in {name}"));
            }
        }
    }
    for (key, extra) in value.as_object()? {
        if key == "version" || key == "changelists" {
            continue;
        }
        let mut trial = kept.clone();
        trial[key] = extra.clone();
        if parse(&trial).is_some() {
            kept = trial;
        } else {
            lost.push(key.clone());
        }
    }
    parse(&kept).map(|state| (state, lost))
}

pub(super) fn inspect_caches(area: &Area) -> Vec<Damage> {
    let mut found = Vec::new();
    let cache = area.paths.resolution_cache_path();
    if let Err(error) = crate::resolution_cache::read_resolution_cache(&cache) {
        found.push(clear(
            "resolution-cache",
            &cache,
            error.to_string(),
            "Cleared the saved conflict answers. sd asks again if a conflict returns",
        ));
    }
    let hooks = area.paths.git_interlock_meta_path();
    if hooks.exists() {
        if let Err(error) = crate::interlock_meta::read_interlock_provenance_for_doctor(&hooks) {
            found.push(clear(
                "hooks-data",
                &hooks,
                error.to_string(),
                "Cleared the hook data. The hook check installs the hooks again",
            ));
        }
    }
    found
}
