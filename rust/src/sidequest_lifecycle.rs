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
    InvalidInput(String),
    Missing(String),
    Store(SidequestStoreError),
    Git(GitRepositoryError),
    Io { path: PathBuf, detail: String },
}

impl fmt::Display for SidequestLifecycleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(message) | Self::Missing(message) => formatter.write_str(message),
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
            Self::InvalidInput(_) | Self::Missing(_) | Self::Io { .. } => None,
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
        "abandon" => abandon(args, home_dir),
        "reclaim" => reclaim(home_dir),
        "recover" => recover(args, home_dir),
        "close" => close(args, home_dir),
        "refresh" | "finish" => fold(args, repo_root, home_dir),
        other => Err(SidequestLifecycleError::InvalidInput(format!(
            "unknown sidequest lifecycle verb: {other}"
        ))),
    }
}

fn abandon(args: &[String], home_dir: &Path) -> Result<Value, SidequestLifecycleError> {
    let name = required_name(args, "abandon")?;
    let registry = read_global_sidequests(home_dir)?;
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;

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

fn recover(args: &[String], home_dir: &Path) -> Result<Value, SidequestLifecycleError> {
    let name = required_name(args, "recover")?;
    let target = recovery_target(args)?;
    let registry = read_global_sidequests(home_dir)?;
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;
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
        crate::sidequest_fold::SidequestFoldError::InvalidInput(message) => {
            SidequestLifecycleError::InvalidInput(message)
        }
        crate::sidequest_fold::SidequestFoldError::Missing(message) => {
            SidequestLifecycleError::Missing(message)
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

    fn temp_home(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_millis();
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("soda-sq-lifecycle-{label}-{stamp}-{id}"));
        fs::create_dir_all(&path).expect("temp home");
        path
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
            metadata: Some(BTreeMap::new()),
        }
    }

    fn seed(home: &Path, entries: Vec<SidequestEntry>) {
        mutate_global_sidequests(home, |registry| {
            for entry in entries {
                registry.sidequests.insert(entry.name.clone(), entry);
            }
        })
        .expect("seed registry");
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn abandon_removes_entry_when_worktree_is_missing() {
        let home = temp_home("abandon");
        let missing_path = home.join("missing-worktree");
        seed(&home, vec![entry("alpha", &missing_path, "active")]);

        let result = run(&args(&["abandon", "alpha"]), None, &home).expect("abandon");

        assert_eq!(result["status"], "abandoned");
        assert!(read_global_sidequests(&home)
            .expect("registry")
            .sidequests
            .is_empty());
    }

    #[test]
    fn reclaim_removes_missing_orphans_but_keeps_active_entries() {
        let home = temp_home("reclaim");
        seed(
            &home,
            vec![
                entry("orphan", &home.join("missing-orphan"), "orphaned"),
                entry("active", &home.join("missing-active"), "active"),
            ],
        );

        let result = run(&args(&["reclaim"]), None, &home).expect("reclaim");

        assert_eq!(result, json!(["orphan"]));
        let registry = read_global_sidequests(&home).expect("registry");
        assert!(registry.sidequests.contains_key("active"));
        assert!(!registry.sidequests.contains_key("orphan"));
    }

    #[test]
    fn close_marks_entry_orphaned_without_deleting_worktree() {
        let home = temp_home("close");
        let worktree = home.join("worktree");
        fs::create_dir_all(&worktree).expect("worktree");
        seed(&home, vec![entry("alpha", &worktree, "active")]);

        let result = run(&args(&["close", "alpha"]), None, &home).expect("close");

        assert_eq!(result["status"], "orphaned");
        assert!(worktree.exists());
        assert_eq!(
            read_global_sidequests(&home).expect("registry").sidequests["alpha"].state,
            "orphaned"
        );
    }

    #[test]
    fn finish_reports_a_missing_sidequest() {
        let home = temp_home("finish");

        let error = run(&args(&["finish", "alpha"]), None, &home).expect_err("finish error");

        assert!(error.to_string().contains("no such sidequest"));
    }
}
