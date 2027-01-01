//! The sidequest list in the profile folder, and the Git data of each sidequest worktree.
//!
//! INVARIANT: All repositories share the list. A repair keeps each readable entry of the others.

use super::*;
use crate::sidequest_registry::{self as store, SidequestEntry, SidequestRegistry};

fn is_open(entry: &SidequestEntry) -> bool {
    matches!(entry.state.as_str(), "active" | "finishing")
}

pub(super) fn inspect(area: &Area) -> Vec<Damage> {
    let Ok(profile) = area.profile() else {
        return Vec::new();
    };
    let path = profile.join("sidequests.json");
    let registry = match store::read_profile_sidequests(&profile) {
        Ok(registry) => registry,
        Err(error) => {
            return vec![Damage::new(
                "sidequest-list",
                &path,
                error.to_string(),
                rebuild,
            )]
        }
    };
    let missing = unlisted(area, &registry);
    if !missing.is_empty() {
        let problem = format!("the sidequest list misses: {}", missing.join(", "));
        return vec![Damage::new("sidequest-list", &path, problem, rebuild)];
    }
    let identity = records::identity(area);
    registry
        .sidequests
        .into_values()
        .filter(|entry| {
            is_open(entry) && sidequest_belongs_to_repo(entry, &area.root, identity.as_deref())
        })
        .filter(|entry| !is_connected(area, entry))
        // A folder on a drive that is not connected now is not damaged.
        .filter(|entry| {
            Path::new(&entry.path)
                .ancestors()
                .last()
                .is_some_and(Path::exists)
        })
        .map(|entry| {
            let folder = PathBuf::from(&entry.path);
            Damage::new(
                "sidequest-worktree",
                &folder,
                format!("sidequest {} has no working Git worktree", entry.name),
                move |area| reconnect(area, &entry),
            )
        })
        .collect()
}

fn is_connected(area: &Area, entry: &SidequestEntry) -> bool {
    crate::git_engine::open_native_repository(Path::new(&entry.path)).is_ok_and(|repository| {
        repository.is_worktree() && interlock::paths_equal(repository.commondir(), &area.common)
    })
}

/// A sidequest has a worktree and a stream with the same name.
fn unlisted(area: &Area, registry: &SidequestRegistry) -> Vec<String> {
    let Ok(repository) = area.repository() else {
        return Vec::new();
    };
    area.worktrees()
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| {
            name != "main"
                && !registry.sidequests.contains_key(name)
                && area
                    .worktree_folder(name)
                    .is_some_and(|folder| folder.join(".git").is_file())
                && repository
                    .find_reference(&crate::stream::named_ref(name))
                    .is_ok()
        })
        .collect()
}

fn rebuild(area: &Area) -> Result<String, String> {
    let profile = area.profile()?;
    let path = profile.join("sidequests.json");
    let entries = |bytes: &[u8]| {
        let value = serde_json::from_slice::<Value>(bytes).ok()?;
        let entries = value["sidequests"].as_object()?.clone();
        Some(
            entries
                .into_iter()
                .filter_map(|(name, entry)| {
                    let entry = serde_json::from_value::<SidequestEntry>(entry).ok()?;
                    (entry.name == name).then_some((name, entry))
                })
                .collect::<BTreeMap<_, _>>(),
        )
    };
    let current = entries(&fs::read(&path).unwrap_or_default());
    let readable = current.is_some();
    let mut known = current.unwrap_or_default();
    let identity = records::identity(area);
    // A saved copy can be old, so only the sidequests that Git still has come from it.
    let present = area
        .worktrees()
        .into_iter()
        .map(|(name, _)| name)
        .collect::<BTreeSet<_>>();
    for (name, entry) in area.saved("sidequests.json", entries).unwrap_or_default() {
        let own = sidequest_belongs_to_repo(&entry, &area.root, identity.as_deref());
        if own && present.contains(&name) && is_open(&entry) {
            known.entry(name).or_insert(entry);
        }
    }
    area.set_aside(&path)?;
    let mut derived = Vec::new();
    store::mutate_profile_sidequests(&profile, |registry| {
        registry.sidequests.append(&mut known);
        for name in unlisted(area, registry) {
            if let Some(entry) = derive_entry(area, &name, identity.clone()) {
                registry.sidequests.insert(name.clone(), entry);
                derived.push(name);
            }
        }
        Ok(())
    })
    .map_err(|error| error.to_string())?;
    let mut result = "Rebuilt the sidequest list".to_owned();
    if !derived.is_empty() {
        result.push_str(&format!(" from Git for: {}", derived.join(", ")));
    }
    if !readable {
        result.push_str(
            ". Run `sd doctor fix` in each other repository that has sidequests, to add them again",
        );
    }
    Ok(result)
}

fn derive_entry(area: &Area, name: &str, identity: Option<String>) -> Option<SidequestEntry> {
    let repository = area.repository().ok()?;
    let tip = repository
        .find_reference(&crate::stream::named_ref(name))
        .ok()?
        .target()?;
    let streams = streams::recorded(area);
    let branch = streams["defaultBranch"]
        .as_str()
        .unwrap_or("main")
        .to_owned();
    let origin_ref = format!("refs/heads/{branch}");
    let base = repository
        .find_reference(&origin_ref)
        .ok()
        .and_then(|reference| reference.target())
        .and_then(|target| repository.merge_base(tip, target).ok())
        .unwrap_or(tip);
    let created = streams["streams"][name]["createdAt"].as_str();
    Some(SidequestEntry {
        entry_id: Some(uuid::Uuid::new_v4().to_string()),
        integration_mode: None,
        finish_mode: None,
        landing: None,
        name: name.to_owned(),
        path: area.worktree_folder(name)?.to_string_lossy().into_owned(),
        wt_name: name.to_owned(),
        origin_wt_name: "main".to_owned(),
        repo_root: area.root.to_string_lossy().into_owned(),
        repo_identity: identity,
        stream: name.to_owned(),
        origin_stream: crate::stream::DEFAULT_STREAM.to_owned(),
        origin_ref,
        base_sha: base.to_string(),
        owner: None,
        state: "active".to_owned(),
        created_at: created.map_or_else(timestamp, str::to_owned),
        merged_commit: None,
        setup: None,
        cow: None,
        metadata: None,
    })
}

/// Writes the two links between the repository and the folder again. A folder without files has
/// nothing to connect, so its entry goes. The stream keeps the submitted work.
fn reconnect(area: &Area, entry: &SidequestEntry) -> Result<String, String> {
    let folder = PathBuf::from(&entry.path);
    let admin = area.common.join("worktrees").join(&entry.wt_name);
    // The list is plain text, so its values must not lead outside the folders of this sidequest.
    let trusted = crate::workspace::validate_changelist_name(&entry.wt_name).is_ok()
        && entry.wt_name != "main"
        && folder.is_absolute()
        && !folder
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        && !belongs_to_other(&folder, &admin);
    if !trusted {
        remove_entry(area, entry)?;
        return Ok("The folder does not belong to this repository, so the sidequest was removed from the list. No file changed".to_owned());
    }
    let has_files = fs::read_dir(&folder)
        .is_ok_and(|entries| entries.flatten().any(|item| item.file_name() != ".git"));
    let reference = crate::stream::named_ref(&entry.stream);
    let tip = git::last_known_tip(area, &reference);
    if let (true, Some(tip)) = (has_files, tip) {
        area.back_up(&admin)?;
        area.set_aside(&folder.join(".git"))?;
        fs::create_dir_all(&admin).map_err(|error| describe(&admin, &error))?;
        if git::head_text(&admin).is_none() {
            write(&admin.join("HEAD"), &tip.to_string())?;
        }
        write(&admin.join("commondir"), "../..")?;
        write(&admin.join("gitdir"), &slashes(&folder.join(".git")))?;
        write(
            &folder.join(".git"),
            &format!("gitdir: {}", slashes(&admin)),
        )?;
        if !admin.join("index").exists() {
            let repository =
                git2::Repository::open(&folder).map_err(|error| error.message().to_owned())?;
            let head = repository.head().and_then(|head| head.peel_to_tree());
            let head = head.map_err(|error| error.message().to_owned())?;
            let mut index = repository
                .index()
                .map_err(|error| error.message().to_owned())?;
            index
                .read_tree(&head)
                .and_then(|()| index.write())
                .map_err(|error| error.message().to_owned())?;
        }
        if is_connected(area, entry) {
            return Ok(format!(
                "Connected {} to the repository again. No file changed",
                entry.name
            ));
        }
        return Err("Git does not accept the restored worktree data".to_owned());
    }
    area.set_aside(&admin)?;
    // A folder that the user chose stays, also when it is empty.
    let managed = area.profile()?.join("sidequests").join(&entry.name);
    if !has_files
        && folder.is_dir()
        && interlock::slash_path(&folder) == interlock::slash_path(&managed)
    {
        area.set_aside(&folder)?;
    }
    remove_entry(area, entry)?;
    Ok(match tip {
        Some(tip) => format!(
            "The folder has no files, so the sidequest was removed from the list. Stream {} keeps its submitted work at {tip}",
            entry.stream
        ),
        None => "The folder is not connected to a commit of this repository, so the sidequest was removed from the list. Its files stay".to_owned(),
    })
}

fn remove_entry(area: &Area, entry: &SidequestEntry) -> Result<(), String> {
    store::mutate_profile_sidequests(&area.profile()?, |registry| {
        if registry.sidequests.get(&entry.name) == Some(entry) {
            registry.sidequests.remove(&entry.name);
        }
        Ok(())
    })
    .map(drop)
    .map_err(|error| error.to_string())
}

/// A folder with its own repository, or with a link to another one, must not be connected here.
fn belongs_to_other(folder: &Path, admin: &Path) -> bool {
    let marker = folder.join(".git");
    if marker.is_dir() {
        return true;
    }
    let text = fs::read_to_string(&marker).unwrap_or_default();
    let Some(target) = text.trim().strip_prefix("gitdir:") else {
        return false;
    };
    let target = folder.join(target.trim());
    target.is_dir() && !interlock::paths_equal(&target, admin)
}

fn slashes(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    text.strip_prefix("//?/")
        .map_or(text.clone(), str::to_owned)
}

fn write(path: &Path, line: &str) -> Result<(), String> {
    fs::write(path, format!("{line}\n")).map_err(|error| describe(path, &error))
}
