//! Git data that Soda needs before it can open the repository: `HEAD` and the refs of branches and
//! streams.

use super::*;

const NAMESPACES: [&str; 2] = ["refs/heads", "refs/sd/streams"];

fn valid_head(text: &str) -> bool {
    match text.trim().strip_prefix("ref:") {
        Some(name) => git2::Reference::is_valid_name(name.trim()),
        None => text.trim().len() >= 40 && Oid::from_str(text.trim()).is_ok(),
    }
}

/// `HEAD` of a worktree without Git, because Git cannot open a repository with a damaged one.
pub(super) fn head_text(folder: &Path) -> Option<String> {
    fs::read_to_string(folder.join("HEAD"))
        .ok()
        .filter(|text| valid_head(text))
        .map(|text| text.trim().to_owned())
}

pub(super) fn inspect_heads(area: &Area) -> Vec<Damage> {
    area.worktrees()
        .into_iter()
        .filter(|(_, folder)| head_text(folder).is_none())
        .map(|(name, folder)| {
            let path = folder.join("HEAD");
            let target = path.clone();
            Damage::new(
                "git-head",
                &path,
                format!("Git HEAD of worktree {name} is missing or damaged"),
                move |area| {
                    let head = expected_head(area, &name)?;
                    area.set_aside(&target)?;
                    sidecar::write_bytes_atomic(&target, format!("{head}\n").as_bytes())
                        .map_err(|error| error.to_string())?;
                    Ok(format!(
                        "HEAD points to {} again",
                        head.trim_start_matches("ref: ")
                    ))
                },
            )
        })
        .collect()
}

/// A named stream has a detached `HEAD` at its tip, and the default stream is on its branch.
fn expected_head(area: &Area, worktree: &str) -> Result<String, String> {
    let streams = streams::recorded(area);
    let current = streams["current"][worktree].as_str().map(str::to_owned);
    let stream = match current {
        Some(name) => Some(name).filter(|name| name != crate::stream::DEFAULT_STREAM),
        None => Some(worktree.to_owned()).filter(|name| name != "main"),
    };
    if let Some(name) = stream {
        let reference = crate::stream::named_ref(&name);
        if let Some(tip) = loose_or_packed(area, &reference) {
            return Ok(tip.to_string());
        }
        if let Some(tip) = reflog(area, &area.common.join("logs/HEAD")).first() {
            return Ok(tip.to_string());
        }
    }
    let recorded = streams["defaultBranch"].as_str().map(str::to_owned);
    let branch = recorded
        .into_iter()
        .chain(["main".to_owned(), "master".to_owned()])
        .find(|name| loose_or_packed(area, &format!("refs/heads/{name}")).is_some())
        .or_else(|| only_branch(area))
        .unwrap_or_else(|| "main".to_owned());
    Ok(format!("ref: refs/heads/{branch}"))
}

fn only_branch(area: &Area) -> Option<String> {
    let folder = area.common.join("refs/heads");
    let first = loose_files(&folder).into_iter().next()?;
    let name = first.strip_prefix(&folder).ok()?;
    Some(name.to_string_lossy().replace('\\', "/"))
}

fn loose_or_packed(area: &Area, reference: &str) -> Option<Oid> {
    if let Ok(text) = fs::read_to_string(area.common.join(reference)) {
        if let Some(oid) = full_oid(&text) {
            return Some(oid);
        }
    }
    fs::read_to_string(area.common.join("packed-refs"))
        .ok()?
        .lines()
        .find_map(|line| {
            let (oid, name) = line.split_once(' ')?;
            (name == reference).then(|| full_oid(oid)).flatten()
        })
}

fn full_oid(text: &str) -> Option<Oid> {
    let text = text.trim();
    (text.len() >= 40).then(|| Oid::from_str(text).ok())?
}

/// The commits of a reflog, newest first.
fn reflog(area: &Area, path: &Path) -> Vec<Oid> {
    let Ok(repository) = area.repository() else {
        return Vec::new();
    };
    let text = fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .rev()
        .filter_map(|line| full_oid(line.split(' ').nth(1)?))
        .filter(|oid| repository.find_commit(*oid).is_ok())
        .collect()
}

fn loose_files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => pending.push(entry.path()),
                Ok(kind) if kind.is_file() => found.push(entry.path()),
                _ => {}
            }
        }
    }
    found.retain(|path| {
        path.extension()
            .is_none_or(|extension| extension != "lock" && extension != "soda-owner")
    });
    found.sort();
    found
}

pub(super) fn inspect_references(area: &Area) -> Vec<Damage> {
    let Ok(repository) = area.repository() else {
        return Vec::new();
    };
    let mut damaged = Vec::new();
    for namespace in NAMESPACES {
        let folder = area.common.join(namespace);
        for path in loose_files(&folder) {
            let Ok(relative) = path.strip_prefix(&area.common) else {
                continue;
            };
            let name = relative.to_string_lossy().replace('\\', "/");
            let text = fs::read(&path).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            let good = text.starts_with("ref: ")
                || full_oid(&text).is_some_and(|oid| repository.find_commit(oid).is_ok());
            if !good && git2::Reference::is_valid_name(&name) {
                damaged.push(name);
            }
        }
    }
    // A branch that HEAD or the default stream names can be absent only while it has no commit.
    let head = head_text(&area.common)
        .as_deref()
        .and_then(|head| head.strip_prefix("ref:"))
        .map(|name| name.trim().to_owned());
    let default = streams::recorded(area)["defaultBranch"]
        .as_str()
        .map(|name| format!("refs/heads/{name}"));
    for name in head.into_iter().chain(default) {
        let had_commits = area.common.join("logs").join(&name).is_file();
        if had_commits && !damaged.contains(&name) && loose_or_packed(area, &name).is_none() {
            damaged.push(name);
        }
    }
    damaged
        .into_iter()
        .map(|name| {
            let path = area.common.join(&name);
            Damage::new(
                "git-reference",
                &path,
                format!("Git reference {name} is missing or names no commit"),
                move |area| restore_reference(area, &name),
            )
        })
        .collect()
}

fn restore_reference(area: &Area, name: &str) -> Result<String, String> {
    let path = area.common.join(name);
    area.set_aside(&path)?;
    let Some(tip) = last_known_tip(area, name) else {
        return Ok(format!(
            "No record of its last commit exists, so {name} was removed. `git fsck --lost-found` lists commits without a name"
        ));
    };
    area.repository()?
        .reference(name, tip, true, "sd doctor fix")
        .map_err(|error| error.message().to_owned())?;
    Ok(format!("{name} names its last known commit {tip} again"))
}

/// The last commit of a branch or stream, from the source that is closest to the lost value.
pub(super) fn last_known_tip(area: &Area, reference: &str) -> Option<Oid> {
    let repository = area.repository().ok()?;
    let mut candidates = Vec::new();
    let streams = streams::recorded(area);
    let stream = reference.strip_prefix("refs/sd/streams/");
    if let Some(name) = stream {
        // A worktree on a named stream has its HEAD at the tip.
        for (worktree, folder) in area.worktrees() {
            if streams["current"][&worktree] == name {
                candidates.extend(head_text(&folder).and_then(|head| full_oid(&head)));
            }
        }
        for key in ["tip", "lastPushedTip"] {
            candidates.extend(streams["streams"][name][key].as_str().and_then(full_oid));
        }
    }
    candidates.extend(loose_or_packed(area, reference));
    candidates.extend(reflog(area, &area.common.join("logs").join(reference)));
    if let Some(branch) = reference.strip_prefix("refs/heads/") {
        let state = fs::read(area.paths.state_path("main")).unwrap_or_default();
        let state = serde_json::from_slice::<Value>(&state).unwrap_or_default();
        candidates.extend(state["lastKnownHEAD"].as_str().and_then(full_oid));
        candidates.extend(loose_or_packed(
            area,
            &format!("refs/remotes/origin/{branch}"),
        ));
    }
    candidates
        .into_iter()
        .find(|oid| repository.find_commit(*oid).is_ok())
}
