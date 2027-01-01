//! Git files that Soda does not write itself: the local config, `packed-refs`, and the objects of
//! the current commit.

use super::*;

/// Reads config text the way Git does. A file is necessary, because Git has no parser for text.
fn parses(area: &Area, text: &str) -> bool {
    let trial = area
        .common
        .join(format!("sd-config-{}", uuid::Uuid::new_v4()));
    let valid = fs::write(&trial, text).is_ok()
        && git2::Config::open(&trial)
            .and_then(|config| {
                let mut entries = config.entries(None)?;
                while let Some(entry) = entries.next() {
                    entry?;
                }
                Ok(())
            })
            .is_ok();
    let _ = fs::remove_file(&trial);
    valid
}

pub(super) fn inspect_config(area: &Area) -> Vec<Damage> {
    let path = area.common.join("config");
    let problem = match fs::read(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "the Git config is missing",
        Err(_) => "the Git config cannot be read",
        Ok(bytes) if bytes.is_empty() => "the Git config is empty",
        Ok(bytes) => match std::str::from_utf8(&bytes) {
            Ok(text) if !text.contains('\0') && parses(area, text) => return Vec::new(),
            _ => "the Git config is damaged",
        },
    };
    let target = path.clone();
    vec![Damage::new("git-config", &path, problem, move |area| {
        repair_config(area, &target)
    })]
}

fn repair_config(area: &Area, path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).unwrap_or_default();
    let mut kept = String::new();
    let mut dropped = 0;
    for line in String::from_utf8_lossy(&bytes).replace('\0', "").lines() {
        let trial = format!("{kept}{line}\n");
        // A setting before the first section belongs to nothing.
        let placed = !kept.is_empty() || line.trim_start().starts_with(['[', '#', ';']);
        if placed && parses(area, &trial) {
            kept = trial;
        } else if !line.trim().is_empty() {
            dropped += 1;
        }
    }
    area.set_aside(path)?;
    fs::write(path, kept).map_err(|error| describe(path, &error))?;
    let failed = |error: git2::Error| error.message().to_owned();
    let mut config = git2::Config::open(path).map_err(failed)?;
    let mut added = Vec::new();
    if config.get_string("core.repositoryformatversion").is_err() {
        config
            .set_i32("core.repositoryformatversion", 0)
            .and_then(|()| config.set_bool("core.bare", false))
            .and_then(|()| config.set_bool("core.ignorecase", cfg!(windows)))
            .map_err(failed)?;
        added.push("the basic settings");
    }
    let meta = fs::read(area.paths.meta_path()).unwrap_or_default();
    let meta = serde_json::from_slice::<Value>(&meta).unwrap_or_default();
    if let Some(url) = meta["originUrl"].as_str() {
        if config.get_string("remote.origin.url").is_err() {
            config
                .set_str("remote.origin.url", url)
                .and_then(|()| {
                    config.set_str("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*")
                })
                .map_err(failed)?;
            added.push("the remote origin");
        }
    }
    let mut result = format!("Kept each readable line and dropped {dropped}");
    if !added.is_empty() {
        result.push_str(&format!(". Added {}", added.join(" and ")));
    }
    Ok(result)
}

fn valid_packed_line(line: &str) -> bool {
    if line.is_empty() || line.starts_with('#') {
        return true;
    }
    if let Some(peeled) = line.strip_prefix('^') {
        return peeled.len() >= 40 && Oid::from_str(peeled).is_ok();
    }
    line.split_once(' ').is_some_and(|(oid, name)| {
        oid.len() >= 40 && Oid::from_str(oid).is_ok() && git2::Reference::is_valid_name(name)
    })
}

pub(super) fn inspect_packed_references(area: &Area) -> Vec<Damage> {
    let path = area.common.join("packed-refs");
    let Ok(bytes) = fs::read(&path) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if text.lines().all(valid_packed_line) {
        return Vec::new();
    }
    let target = path.clone();
    let problem = "the packed Git references are damaged";
    vec![Damage::new(
        "git-packed-refs",
        &path,
        problem,
        move |area| {
            area.set_aside(&target)?;
            let mut kept = text
                .lines()
                .filter(|line| valid_packed_line(line))
                .collect::<Vec<_>>()
                .join("\n");
            kept.push('\n');
            fs::write(&target, kept).map_err(|error| describe(&target, &error))?;
            Ok("Kept each readable reference".to_owned())
        },
    )]
}

/// The objects of `tree` that Git does not have, with the file that each one belongs to.
fn missing_objects(repository: &git2::Repository, tree: Oid) -> Vec<(String, Oid)> {
    let Ok(store) = repository.odb() else {
        return Vec::new();
    };
    let mut missing = Vec::new();
    let mut pending = vec![(String::new(), tree)];
    while let Some((folder, id)) = pending.pop() {
        let Ok(tree) = repository.find_tree(id) else {
            missing.push((folder, id));
            continue;
        };
        for entry in &tree {
            let name = format!("{folder}{}", String::from_utf8_lossy(entry.name_bytes()));
            match entry.kind() {
                Some(git2::ObjectType::Tree) => pending.push((format!("{name}/"), entry.id())),
                Some(git2::ObjectType::Blob) if !store.exists(entry.id()) => {
                    missing.push((name, entry.id()));
                }
                _ => {}
            }
        }
    }
    missing
}

/// The tree of a commit, also if Git does not have the tree itself.
fn tree_of(repository: &git2::Repository, commit: Oid) -> Option<Oid> {
    repository
        .find_commit(commit)
        .ok()
        .map(|commit| commit.tree_id())
}

pub(super) fn inspect_objects(area: &Area) -> Vec<Damage> {
    let Ok(repository) = area.repository() else {
        return Vec::new();
    };
    // A partial clone gets its objects from the server when a command needs them.
    let partial = repository
        .config()
        .is_ok_and(|config| config.get_string("extensions.partialclone").is_ok());
    if partial {
        return Vec::new();
    }
    let head = repository.head().ok().and_then(|head| head.target());
    let Some(tree) = head.and_then(|head| tree_of(&repository, head)) else {
        return Vec::new();
    };
    let missing = missing_objects(&repository, tree);
    if missing.is_empty() {
        return Vec::new();
    }
    let names = missing
        .iter()
        .take(10)
        .map(|(name, id)| match name.as_str() {
            "" => format!("the file list ({id})"),
            name => format!("{name} ({id})"),
        })
        .collect::<Vec<_>>();
    let problem = format!(
        "Git lost {} object(s) of the current commit: {}",
        missing.len(),
        names.join(", ")
    );
    vec![Damage::new(
        "git-objects",
        &area.common.join("objects"),
        problem,
        move |area| {
            let repository = area.repository()?;
            recreate(&repository, &area.root)?;
            let left = missing_objects(&repository, tree);
            if left.is_empty() {
                return Ok("Made them again from the files in the worktree".to_owned());
            }
            let left = left.into_iter().map(|(name, _)| name).collect::<Vec<_>>();
            Err(format!(
                "no file here has the content of: {}. Copy the folder .git/objects of another clone into this one, or clone the repository again",
                left.join(", ")
            ))
        },
    )]
}

/// Git names an object by its content, so an object from the worktree is the lost one or a new
/// one, and never a wrong one.
fn recreate(repository: &git2::Repository, root: &Path) -> Result<(), String> {
    let failed = |error: git2::Error| error.message().to_owned();
    let store = repository.odb().map_err(failed)?;
    let mut index = repository.index().map_err(failed)?;
    for entry in index.iter() {
        if entry.mode == 0o160_000 || store.exists(entry.id) {
            continue;
        }
        let name = String::from_utf8_lossy(&entry.path).into_owned();
        if root.join(&name).is_file() {
            // This applies the line-ending rules of the file, as a submit does.
            repository.blob_path(&root.join(&name)).map_err(failed)?;
        }
    }
    // The index names each file of the last commit, and staged changes only add other trees.
    let _ = index.write_tree();
    Ok(())
}
