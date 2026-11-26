use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::sidequest_registry::{
    mutate_global_sidequests, read_global_sidequests, SidequestStoreError,
};

#[derive(Debug)]
pub enum SidequestLifecycleError {
    Disabled,
    InvalidInput(String),
    Missing(String),
    CheckFailed(Box<crate::sidequest_process::CheckFailed>),
    Store(SidequestStoreError),
    Git(GitRepositoryError),
    Io { path: PathBuf, detail: String },
}

impl fmt::Display for SidequestLifecycleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => formatter.write_str(crate::config::SIDEQUEST_DISABLED_MESSAGE),
            Self::InvalidInput(message) | Self::Missing(message) => formatter.write_str(message),
            Self::CheckFailed(error) => formatter.write_str(&error.message()),
            Self::Store(error) => error.fmt(formatter),
            Self::Git(error) => error.fmt(formatter),
            Self::Io { path, detail } => write!(formatter, "{detail}: {}", path.display()),
        }
    }
}

impl std::error::Error for SidequestLifecycleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::Git(error) => Some(error),
            Self::Disabled
            | Self::InvalidInput(_)
            | Self::Missing(_)
            | Self::CheckFailed(_)
            | Self::Io { .. } => None,
        }
    }
}

impl From<SidequestStoreError> for SidequestLifecycleError {
    fn from(error: SidequestStoreError) -> Self {
        Self::Store(error)
    }
}

impl From<GitRepositoryError> for SidequestLifecycleError {
    fn from(error: GitRepositoryError) -> Self {
        Self::Git(error)
    }
}

pub fn run(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestLifecycleError> {
    let verb = args.first().ok_or_else(|| {
        SidequestLifecycleError::InvalidInput("sidequest verb is required".to_owned())
    })?;

    match verb.as_str() {
        "abandon" => abandon(args, repo_root, home_dir),
        "reclaim" => reclaim(home_dir),
        "recover" => recover(args, repo_root, home_dir),
        "close" => close(args, home_dir),
        "refresh" | "finish" => fold(args, repo_root, home_dir),
        other => Err(SidequestLifecycleError::InvalidInput(format!(
            "unknown sidequest lifecycle verb: {other}"
        ))),
    }
}

fn abandon(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestLifecycleError> {
    let options = parse_abandon_args(args)?;
    if options.name.is_none() {
        let Some(owner) = options.owner else {
            return Err(no_such_sidequest(""));
        };
        return abandon_owner(&owner, repo_root, home_dir);
    }
    let name = options.name.ok_or_else(|| no_such_sidequest(""))?;
    let registry = read_global_sidequests(home_dir)?;
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;
    if let Some(owner) = &options.owner {
        if entry.owner.as_deref() != Some(owner.as_str()) {
            return Err(SidequestLifecycleError::InvalidInput(format!(
                "sidequest {name} owner does not match {owner}"
            )));
        }
    }

    if path_exists(Path::new(&entry.path))? {
        let repository = GitRepository::discover(&entry.repo_root)?;
        repository.worktree_remove_force(&entry.path)?;
    }

    mutate_global_sidequests(home_dir, |registry| {
        registry.sidequests.remove(&name);
    })?;
    Ok(json!({ "name": name, "status": "abandoned" }))
}

fn reclaim(home_dir: &Path) -> Result<Value, SidequestLifecycleError> {
    let registry = read_global_sidequests(home_dir)?;
    let mut candidates = Vec::new();
    for entry in registry.sidequests.values() {
        if entry.state == "orphaned" && !path_exists(Path::new(&entry.path))? {
            candidates.push(entry.name.clone());
        }
    }

    let mut removed = Vec::new();
    mutate_global_sidequests(home_dir, |registry| {
        for name in &candidates {
            if registry
                .sidequests
                .get(name)
                .is_some_and(|entry| entry.state == "orphaned")
            {
                registry.sidequests.remove(name);
                removed.push(name.clone());
            }
        }
    })?;
    Ok(json!(removed))
}

fn require_sidequests_enabled(
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<(), SidequestLifecycleError> {
    let enabled = crate::config::sidequests_enabled_for_repo(repo_root, home_dir)
        .map_err(|error| SidequestLifecycleError::InvalidInput(error.to_string()))?;
    if !enabled {
        return Err(SidequestLifecycleError::Disabled);
    }
    Ok(())
}

fn recover(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestLifecycleError> {
    if repo_root.is_some() {
        require_sidequests_enabled(repo_root, home_dir)?;
    }
    let name = required_name(args, "recover")?;
    let target = recovery_target(args)?;
    let registry = read_global_sidequests(home_dir)?;
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;
    require_sidequests_enabled(Some(Path::new(&entry.repo_root)), home_dir)?;
    let repository = GitRepository::discover(&entry.repo_root)?;
    let resolved = repository
        .resolve_commitish(&target)
        .map_err(|error| {
            SidequestLifecycleError::InvalidInput(format!(
                "recovery tip {target} is not a commit in the origin repo: {error}"
            ))
        })?
        .to_string();

    mutate_global_sidequests(home_dir, |registry| {
        if let Some(entry) = registry.sidequests.get_mut(&name) {
            entry.base_sha = resolved.clone();
        }
    })?;
    Ok(json!({
        "baseSha": resolved,
        "name": name,
        "status": "recovered",
    }))
}

fn close(args: &[String], home_dir: &Path) -> Result<Value, SidequestLifecycleError> {
    let name = required_name(args, "close")?;
    let registry = read_global_sidequests(home_dir)?;
    if !registry.sidequests.contains_key(&name) {
        return Err(no_such_sidequest(&name));
    }
    mutate_global_sidequests(home_dir, |registry| {
        if let Some(entry) = registry.sidequests.get_mut(&name) {
            entry.state = "orphaned".to_owned();
        }
    })?;
    Ok(json!({ "name": name, "status": "orphaned" }))
}

fn fold(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestLifecycleError> {
    crate::sidequest_fold::run(args, repo_root, home_dir).map_err(|error| match error {
        crate::sidequest_fold::SidequestFoldError::Disabled => SidequestLifecycleError::Disabled,
        crate::sidequest_fold::SidequestFoldError::InvalidInput(message) => {
            SidequestLifecycleError::InvalidInput(message)
        }
        crate::sidequest_fold::SidequestFoldError::Missing(message) => {
            SidequestLifecycleError::Missing(message)
        }
        crate::sidequest_fold::SidequestFoldError::CheckFailed(error) => {
            SidequestLifecycleError::CheckFailed(error)
        }
        crate::sidequest_fold::SidequestFoldError::Store(error) => {
            SidequestLifecycleError::Store(error)
        }
        crate::sidequest_fold::SidequestFoldError::Git(error) => {
            SidequestLifecycleError::Git(error)
        }
        crate::sidequest_fold::SidequestFoldError::Io { path, detail } => {
            SidequestLifecycleError::Io { path, detail }
        }
        crate::sidequest_fold::SidequestFoldError::Clock(message) => {
            SidequestLifecycleError::InvalidInput(message)
        }
    })
}

struct AbandonOptions {
    name: Option<String>,
    owner: Option<String>,
}

fn parse_abandon_args(args: &[String]) -> Result<AbandonOptions, SidequestLifecycleError> {
    let mut name = None;
    let mut owner = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "-f" => index += 1,
            "-o" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    SidequestLifecycleError::InvalidInput("abandon -o needs an owner".to_owned())
                })?;
                if value.is_empty() || owner.replace(value.clone()).is_some() {
                    return Err(SidequestLifecycleError::InvalidInput(
                        "abandon -o needs one owner".to_owned(),
                    ));
                }
                index += 1;
            }
            other if other.starts_with('-') => {
                return Err(SidequestLifecycleError::InvalidInput(format!(
                    "unknown abandon option {other}"
                )));
            }
            other => {
                if name.replace(other.to_owned()).is_some() {
                    return Err(SidequestLifecycleError::InvalidInput(
                        "sidequest abandon accepts one name".to_owned(),
                    ));
                }
                index += 1;
            }
        }
    }
    Ok(AbandonOptions {
        name: name.filter(|value| !value.trim().is_empty()),
        owner,
    })
}

fn abandon_owner(
    owner: &str,
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestLifecycleError> {
    let identity = match repo_root {
        Some(root) => match crate::workspace_init::try_repo_identity(root) {
            Ok(Some(identity)) => Some(identity.into_inner()),
            Ok(None) => {
                return Err(SidequestLifecycleError::InvalidInput(format!(
                    "no sidequests found for owner {owner}"
                )))
            }
            Err(error) => {
                return Err(SidequestLifecycleError::InvalidInput(format!(
                    "no sidequests found for owner {owner}: {error}"
                )))
            }
        },
        None => None,
    };
    let registry = read_global_sidequests(home_dir)?;
    let mut names = registry
        .sidequests
        .values()
        .filter(|entry| entry.owner.as_deref() == Some(owner))
        .filter(|entry| {
            identity.as_deref().is_none_or(|identity| {
                entry
                    .repo_identity
                    .as_deref()
                    .is_some_and(|entry_identity| {
                        crate::workspace_init::same_repo_identity(entry_identity, identity)
                    })
            })
        })
        .map(|entry| entry.name.clone())
        .collect::<Vec<_>>();
    names.sort();
    if names.is_empty() {
        return Err(SidequestLifecycleError::InvalidInput(format!(
            "no sidequests found for owner {owner}"
        )));
    }
    let mut records = Vec::new();
    for name in names {
        records.push(abandon(
            &[String::from("abandon"), name],
            repo_root,
            home_dir,
        )?);
    }
    Ok(Value::Array(records))
}

fn required_name(args: &[String], verb: &str) -> Result<String, SidequestLifecycleError> {
    match args.get(1).filter(|name| !name.trim().is_empty()) {
        Some(name) => Ok(name.clone()),
        None if verb == "abandon" => Err(no_such_sidequest("")),
        None => Err(SidequestLifecycleError::InvalidInput(format!(
            "sidequest {verb} requires a name"
        ))),
    }
}

fn recovery_target(args: &[String]) -> Result<String, SidequestLifecycleError> {
    let mut index = 2;
    while index < args.len() {
        if args[index] == "-t" {
            let target = args
                .get(index + 1)
                .filter(|target| !target.trim().is_empty());
            return target.cloned().ok_or_else(|| {
                SidequestLifecycleError::InvalidInput(
                    "sidequest recover requires -t <sha>".to_owned(),
                )
            });
        }
        index += 1;
    }
    Err(SidequestLifecycleError::InvalidInput(
        "sidequest recover requires -t <sha>".to_owned(),
    ))
}

fn no_such_sidequest(name: &str) -> SidequestLifecycleError {
    SidequestLifecycleError::Missing(format!("no such sidequest {name}"))
}

fn path_exists(path: &Path) -> Result<bool, SidequestLifecycleError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(SidequestLifecycleError::Io {
            path: path.to_path_buf(),
            detail: error.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidequest_registry::{
        mutate_global_sidequests, read_global_sidequests, SidequestEntry,
    };
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_home(label: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("soda-sq-lifecycle-{label}-{stamp}-{id}"));
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    fn entry(name: &str, path: &Path, state: &str) -> SidequestEntry {
        SidequestEntry {
            name: name.to_owned(),
            path: path.to_string_lossy().into_owned(),
            wt_name: name.to_owned(),
            origin_wt_name: "origin".to_owned(),
            repo_root: path.to_string_lossy().into_owned(),
            repo_identity: None,
            stream: name.to_owned(),
            origin_stream: "main".to_owned(),
            origin_ref: "refs/heads/main".to_owned(),
            base_sha: "base".to_owned(),
            owner: None,
            state: state.to_owned(),
            created_at: "2026-09-27T00:00:00Z".to_owned(),
            merged_commit: None,
            setup: None,
            cow: None,
            metadata: Some(BTreeMap::new()),
        }
    }

    fn seed(home: &Path, entries: Vec<SidequestEntry>) -> Result<(), SidequestStoreError> {
        mutate_global_sidequests(home, |registry| {
            for entry in entries {
                registry.sidequests.insert(entry.name.clone(), entry);
            }
        })
        .map(|_| ())
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn abandon_removes_entry_when_worktree_is_missing() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("abandon")?;
        let missing_path = home.join("missing-worktree");
        seed(&home, vec![entry("alpha", &missing_path, "active")])?;

        let result = run(&args(&["abandon", "alpha"]), None, &home)?;

        assert_eq!(result["status"], "abandoned");
        assert!(read_global_sidequests(&home)?.sidequests.is_empty());
        Ok(())
    }

    #[test]
    fn reclaim_removes_missing_orphans_but_keeps_active_entries(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("reclaim")?;
        seed(
            &home,
            vec![
                entry("orphan", &home.join("missing-orphan"), "orphaned"),
                entry("active", &home.join("missing-active"), "active"),
            ],
        )?;

        let result = run(&args(&["reclaim"]), None, &home)?;

        assert_eq!(result, json!(["orphan"]));
        let registry = read_global_sidequests(&home)?;
        assert!(registry.sidequests.contains_key("active"));
        assert!(!registry.sidequests.contains_key("orphan"));
        Ok(())
    }

    #[test]
    fn close_marks_entry_orphaned_without_deleting_worktree(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("close")?;
        let worktree = home.join("worktree");
        fs::create_dir_all(&worktree)?;
        seed(&home, vec![entry("alpha", &worktree, "active")])?;

        let result = run(&args(&["close", "alpha"]), None, &home)?;

        assert_eq!(result["status"], "orphaned");
        assert!(worktree.exists());
        assert_eq!(
            read_global_sidequests(&home)?.sidequests["alpha"].state,
            "orphaned"
        );
        Ok(())
    }

    #[test]
    fn named_abandon_refuses_an_owner_mismatch() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("owner-mismatch")?;
        let mut owned = entry("alpha", &home.join("missing"), "active");
        owned.owner = Some("alice".to_owned());
        seed(&home, vec![owned])?;

        let error = match run(&args(&["abandon", "alpha", "-o", "bob"]), None, &home) {
            Ok(_) => {
                return Err(std::io::Error::other("owner mismatch unexpectedly succeeded").into())
            }
            Err(error) => error,
        };

        assert!(error.to_string().contains("owner does not match"));
        assert!(read_global_sidequests(&home)?
            .sidequests
            .contains_key("alpha"));
        Ok(())
    }

    #[test]
    fn abandon_owner_removes_only_matching_entries() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("owner-batch")?;
        let mut alice = entry("alpha", &home.join("missing-alpha"), "active");
        alice.owner = Some("alice".to_owned());
        let mut bob = entry("beta", &home.join("missing-beta"), "active");
        bob.owner = Some("bob".to_owned());
        seed(&home, vec![alice, bob])?;

        let result = run(&args(&["abandon", "-o", "alice"]), None, &home)?;

        let records = result
            .as_array()
            .ok_or_else(|| std::io::Error::other("batch abandon result was not an array"))?;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["name"], "alpha");
        let registry = read_global_sidequests(&home)?;
        assert!(!registry.sidequests.contains_key("alpha"));
        assert!(registry.sidequests.contains_key("beta"));
        Ok(())
    }

    #[test]
    fn finish_reports_a_missing_sidequest() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("finish")?;

        let error = match run(&args(&["finish", "alpha"]), None, &home) {
            Ok(_) => {
                return Err(std::io::Error::other(
                    "finish unexpectedly succeeded for a missing sidequest",
                )
                .into())
            }
            Err(error) => error,
        };

        assert!(error.to_string().contains("no such sidequest"));
        Ok(())
    }
}
