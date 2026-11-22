use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use git2::{Repository, Status, StatusOptions};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;

use crate::git_engine::GitRepository;
use crate::interlock;
use crate::interlock_meta::read_interlock_provenance;
use crate::locks::{LockGuard, LockOptions};
use crate::sidecar::PendingState;
use crate::workspace_paths::WorkspacePaths;

#[derive(Clone, Debug, Serialize)]
pub struct AffectedWorktree {
    #[serde(rename = "repoRoot")]
    pub repo_root: PathBuf,
    pub worktree: String,
}

#[derive(Clone, Debug)]
pub struct Diagnosis {
    pub worktrees: Vec<AffectedWorktree>,
    pub issue: Option<String>,
}

#[derive(Debug)]
pub struct RecoveryReceipt {
    pub baseline: PathBuf,
    pub backup: PathBuf,
    pub worktrees: Vec<AffectedWorktree>,
}

#[derive(Debug)]
pub struct RecoveryError {
    pub detail: String,
    pub backup: Option<PathBuf>,
    pub worktrees: Vec<AffectedWorktree>,
}

impl std::fmt::Display for RecoveryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.detail)?;
        if let Some(backup) = &self.backup {
            let backup = backup.display().to_string();
            if !self.detail.contains(&backup) {
                write!(formatter, "; backup path: {backup}")?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for RecoveryError {}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Root {
    repo_root: PathBuf,
    worktree: String,
    git_dir: PathBuf,
    common_git_dir: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Payload {
    path: String,
    source: PathBuf,
    sha256: String,
    permissions: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct RootState {
    root: Root,
    head: Option<String>,
    reference: Option<String>,
    refs: Vec<Value>,
    named_changelists: Vec<String>,
    deleted: Vec<String>,
    config: Vec<(String, Option<String>)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CapturedState {
    roots: Vec<RootState>,
    payloads: Vec<Payload>,
}

#[derive(Serialize)]
struct Manifest<'a> {
    version: u8,
    baseline: String,
    worktrees: Vec<ManifestWorktree<'a>>,
    payloads: Vec<ManifestPayload>,
}

#[derive(Serialize)]
struct ManifestWorktree<'a> {
    #[serde(rename = "repoRoot")]
    repo_root: String,
    worktree: &'a str,
    head: &'a Option<String>,
    #[serde(rename = "headRef")]
    head_ref: &'a Option<String>,
    refs: &'a [Value],
    #[serde(rename = "namedChangelists")]
    named_changelists: &'a [String],
    deleted: &'a [String],
}

#[derive(Serialize)]
struct ManifestPayload {
    path: String,
    entry: String,
    sha256: String,
    permissions: u32,
}

pub fn diagnose(repo_root: &Path) -> Result<Diagnosis, String> {
    let roots = match roots_for(repo_root) {
        Ok(roots) => roots,
        Err(_error) if GitRepository::discover(repo_root).is_err() => {
            return Ok(Diagnosis {
                worktrees: Vec::new(),
                issue: None,
            })
        }
        Err(error) => return Err(error),
    };
    let mut adopted = Vec::new();
    let mut validated_legacy_roots = BTreeSet::new();
    let mut explicitly_disabled_roots = BTreeSet::new();
    let mut issue = None;
    for root in &roots {
        let workspace = WorkspacePaths::from_repo_root(&root.repo_root);
        let hooks_dir = workspace.git_interlock_hooks_dir();
        let metadata_path = workspace.git_interlock_meta_path();
        let mut metadata_missing = false;
        let metadata_exists = match fs::symlink_metadata(&metadata_path) {
            Ok(metadata) if metadata.file_type().is_file() => true,
            Ok(_) => {
                issue.get_or_insert_with(|| {
                    format!(
                        "invalid Git interlock provenance: metadata is not a regular file at {}",
                        metadata_path.display()
                    )
                });
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                metadata_missing = true;
                false
            }
            Err(error) => {
                issue.get_or_insert_with(|| {
                    format!(
                        "could not inspect Git interlock provenance {}: {error}",
                        metadata_path.display()
                    )
                });
                false
            }
        };
        let validated_legacy = if metadata_missing {
            match interlock::legacy_hooks_dir(&root.repo_root) {
                Ok(Some(_)) => {
                    validated_legacy_roots.insert(root.repo_root.clone());
                    true
                }
                Ok(None) => false,
                Err(error) => {
                    issue.get_or_insert_with(|| error.to_string());
                    false
                }
            }
        } else {
            false
        };
        let hooks_exist = match fs::symlink_metadata(&hooks_dir) {
            Ok(metadata) if metadata.file_type().is_dir() => true,
            Ok(_) => {
                issue.get_or_insert_with(|| {
                    format!("unsafe managed-hook directory at {}", hooks_dir.display())
                });
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => {
                issue.get_or_insert_with(|| {
                    format!(
                        "could not inspect managed-hook directory {}: {error}",
                        hooks_dir.display()
                    )
                });
                false
            }
        };
        let repository =
            GitRepository::discover(&root.repo_root).map_err(|error| error.to_string())?;
        let configured = repository
            .local_config_value("core.hooksPath")
            .map_err(|error| error.to_string())?;
        let configured_here = configured.as_deref().is_some_and(|value| {
            paths_equal(&absolute_config_path(&root.repo_root, value), &hooks_dir)
        });
        let explicitly_disabled_managed = if metadata_missing {
            match interlock::inspect_git_interlock(&root.repo_root) {
                Ok(inspection) => {
                    let disabled = inspection.is_managed && inspection.developer_disabled;
                    if disabled {
                        explicitly_disabled_roots.insert(root.repo_root.clone());
                    }
                    disabled
                }
                Err(error) => {
                    issue.get_or_insert_with(|| error.to_string());
                    false
                }
            }
        } else {
            false
        };
        let has_dispatcher = hooks_exist
            && ["pre-commit", "reference-transaction", "pre-push"]
                .iter()
                .any(|name| hooks_dir.join(name).exists())
            || hooks_exist && hooks_dir.join("prior.path").exists();
        let inherited_managed = configured
            .as_deref()
            .is_some_and(|value| managed_path_for(Path::new(value)).is_some());
        if metadata_exists || has_dispatcher || configured_here || inherited_managed {
            adopted.push(AffectedWorktree {
                repo_root: root.repo_root.clone(),
                worktree: root.worktree.clone(),
            });
            if !metadata_exists
                && !validated_legacy
                && !explicitly_disabled_managed
                && (has_dispatcher || configured_here || inherited_managed)
            {
                issue.get_or_insert_with(|| {
                    format!(
                        "missing Git interlock provenance at {}; restore the original provenance, or run `sd doctor fix -p <baseline> -o <external-backup>` to capture an explicit new baseline",
                        metadata_path.display()
                    )
                });
            }
        }
    }
    adopted.sort_by(|left, right| left.repo_root.cmp(&right.repo_root));
    if issue.is_none() {
        for root in &roots {
            if adopted
                .iter()
                .any(|worktree| worktree.repo_root == root.repo_root)
                && !validated_legacy_roots.contains(&root.repo_root)
                && !explicitly_disabled_roots.contains(&root.repo_root)
            {
                if let Err(error) = validate_prior_graph(root) {
                    issue = Some(error);
                    break;
                }
            }
        }
    }
    Ok(Diagnosis {
        worktrees: adopted,
        issue,
    })
}

pub fn recover(
    repo_root: &Path,
    baseline: &Path,
    backup: &Path,
) -> Result<RecoveryReceipt, RecoveryError> {
    let roots = roots_for(repo_root).map_err(|error| failure(error, None, Vec::new()))?;
    let affected = affected_worktrees(&roots);
    let baseline = validate_baseline(baseline, &roots)
        .map_err(|error| failure(error, None, affected.clone()))?;
    let backup = validate_backup(backup, &baseline, &roots)
        .map_err(|error| failure(error, None, affected.clone()))?;
    let diagnosis = diagnose(repo_root).map_err(|error| failure(error, None, affected.clone()))?;
    let mut affected = diagnosis.worktrees;
    if affected.is_empty() {
        affected = affected_worktrees(&roots);
    }
    let current_root =
        absolute_path(repo_root).map_err(|error| failure(error, None, affected.clone()))?;
    validate_worktree_hook_configuration(&roots)
        .map_err(|error| failure(error, None, affected.clone()))?;
    let lock_paths = recovery_lock_paths(&roots, &affected)?;
    let created = missing_lock_artifacts(&lock_paths)
        .map_err(|error| failure(error, None, affected.clone()))?;
    let mut guards = Vec::new();
    for path in lock_paths {
        match LockGuard::acquire_with_options(&path, LockOptions::default().with_max_retries(0)) {
            Ok(guard) => guards.push(guard),
            Err(error) => {
                let sentinel = cleanup_owned_lock_sentinels(&created, &guards).err();
                let release = release_guards(&mut guards);
                let cleanup = cleanup_lock_artifacts(&created, &[]);
                let errors = [sentinel, release, cleanup.err()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                let detail = append_release(
                    format!(
                        "hook recovery lease busy or unavailable at {}: {error}",
                        path.display()
                    ),
                    (!errors.is_empty()).then(|| errors.join("; ")),
                );
                return Err(failure(detail, None, affected));
            }
        }
    }
    let result = recover_under_leases(
        &roots,
        &affected,
        &baseline,
        &backup,
        &current_root,
        &mut guards,
    );
    let sentinel = cleanup_owned_lock_sentinels(&created, &guards).err();
    let release = release_guards(&mut guards);
    let retained_directories = if result.is_ok() {
        affected
            .iter()
            .map(|worktree| {
                WorkspacePaths::from_repo_root(&worktree.repo_root).git_interlock_hooks_dir()
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let cleanup = cleanup_lock_artifacts(&created, &retained_directories);
    let errors = [sentinel, release, cleanup.err()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let release = (!errors.is_empty()).then(|| errors.join("; "));
    let result = match (result, release) {
        (Ok(receipt), None) => Ok(receipt),
        (Ok(receipt), Some(release)) => Err(failure(
            format!(
                "hooks were repaired with verified backup {}; lease release failed: {release}; inspect the listed roots before retrying",
                receipt.backup.display()
            ),
            Some(receipt.backup),
            receipt.worktrees,
        )),
        (Err(mut error), Some(release)) => {
            error.detail = format!("{}; lease release failed: {release}", error.detail);
            Err(error)
        }
        (Err(error), None) => Err(error),
    };
    result.map_err(|mut error| {
        error.worktrees = affected_worktrees(&roots);
        error
    })
}

fn validate_worktree_hook_configuration(roots: &[Root]) -> Result<(), String> {
    for root in roots {
        let config = git2::Config::open(&root.common_git_dir.join("config"))
            .map_err(|error| error.to_string())?;
        let enabled = match config.get_bool("extensions.worktreeConfig") {
            Ok(enabled) => enabled,
            Err(error) if error.code() == git2::ErrorCode::NotFound => false,
            Err(error) => return Err(error.to_string()),
        };
        if !enabled {
            continue;
        }
        let path = root.git_dir.join("config.worktree");
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_file() => {}
            Ok(_) => return Err(format!("unsafe worktree configuration: {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
        }
        let config = git2::Config::open(&path).map_err(|error| error.to_string())?;
        let mut entries = config.entries(None).map_err(|error| error.to_string())?;
        while let Some(entry) = entries.next() {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry
                .name()
                .map_err(|error| error.to_string())?
                .to_ascii_lowercase();
            if name == "include.path" || name.starts_with("includeif.") {
                return Err(format!(
                    "worktree-specific core.hooksPath can be supplied indirectly by {}; preserve this configuration and reconcile its includes before shared hook recovery",
                    path.display()
                ));
            }
        }
        match config.get_string("core.hooksPath") {
            Ok(_) => return Err(format!(
                "worktree-specific core.hooksPath at {} prevents shared hook recovery; preserve this policy and reconcile the worktree configuration before retrying",
                path.display()
            )),
            Err(error) if error.code() == git2::ErrorCode::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn missing_lock_artifacts(paths: &[PathBuf]) -> Result<Vec<(PathBuf, bool)>, String> {
    let mut missing = BTreeMap::new();
    for path in paths {
        for directory in path.ancestors() {
            match fs::symlink_metadata(directory) {
                Ok(metadata) if metadata.file_type().is_dir() => {}
                Ok(_) => return Err(format!("unsafe lease directory: {}", directory.display())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    missing.insert(directory.to_path_buf(), true);
                }
                Err(error) => {
                    return Err(format!("cannot inspect {}: {error}", directory.display()))
                }
            }
        }
        let sentinel = path.join(".lock");
        match fs::symlink_metadata(&sentinel) {
            Ok(metadata) if metadata.file_type().is_file() => {}
            Ok(_) => return Err(format!("unsafe lease sentinel: {}", sentinel.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.insert(sentinel, false);
            }
            Err(error) => return Err(format!("cannot inspect {}: {error}", sentinel.display())),
        }
    }
    let mut missing = missing.into_iter().collect::<Vec<_>>();
    missing.sort_by(|left, right| {
        left.1.cmp(&right.1).then_with(|| {
            right
                .0
                .components()
                .count()
                .cmp(&left.0.components().count())
        })
    });
    Ok(missing)
}

fn cleanup_owned_lock_sentinels(
    created: &[(PathBuf, bool)],
    guards: &[LockGuard],
) -> Result<(), String> {
    let mut errors = Vec::new();
    for (path, _) in created.iter().filter(|(_, directory)| !directory) {
        let Some(owner) = guards
            .iter()
            .find(|guard| Some(guard.lock_dir()) == path.parent())
        else {
            match fs::symlink_metadata(path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                _ => errors.push(format!(
                    "new lease sentinel has no owned lease at {}; retained it",
                    path.display()
                )),
            }
            continue;
        };
        if let Err(error) = owner.refresh() {
            errors.push(format!(
                "lease ownership changed at {}; retained sentinel: {error}",
                path.display()
            ));
            continue;
        }
        let result = match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_file() && metadata.len() == 0 => {
                fs::remove_file(path)
            }
            Ok(_) => {
                errors.push(format!(
                    "new lease sentinel changed at {}; retained it",
                    path.display()
                ));
                continue;
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => errors.push(format!(
                "cannot remove new lease sentinel {}: {error}",
                path.display()
            )),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn cleanup_lock_artifacts(created: &[(PathBuf, bool)], retained: &[PathBuf]) -> Result<(), String> {
    let mut errors = Vec::new();
    for (path, _) in created.iter().filter(|(_, directory)| *directory) {
        match fs::remove_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::DirectoryNotEmpty
                    && retained.iter().any(|retained| retained.starts_with(path)) => {}
            Err(error) => errors.push(format!(
                "cannot remove new lease artifact {}: {error}",
                path.display()
            )),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn recover_under_leases(
    roots: &[Root],
    affected: &[AffectedWorktree],
    baseline: &Path,
    backup: &Path,
    current_root: &Path,
    guards: &mut [LockGuard],
) -> Result<RecoveryReceipt, RecoveryError> {
    validate_worktree_hook_configuration(roots)
        .map_err(|error| failure(error, None, affected.to_vec()))?;
    for worktree in affected {
        let inspection = interlock::inspect_developer_git_interlock(&worktree.repo_root)
            .map_err(|error| failure(error.to_string(), None, affected.to_vec()))?;
        if inspection.disabled {
            return Err(failure(
                format!("developer-disabled hooks at {}; use `sd dev git-interlock enable` there before recovery", worktree.repo_root.display()),
                None,
                affected.to_vec(),
            ));
        }
    }
    let state = capture_state(roots, affected, baseline)
        .map_err(|error| failure(error, None, affected.to_vec()))?;
    check_leases(guards).map_err(|error| failure(error, None, affected.to_vec()))?;
    write_backup(backup, baseline, &state).map_err(|error| {
        let exists = fs::symlink_metadata(backup).is_ok();
        failure(
            error,
            exists.then(|| backup.to_path_buf()),
            affected.to_vec(),
        )
    })?;
    verify_backup(backup, baseline, &state)
        .map_err(|error| failure(error, Some(backup.to_path_buf()), affected.to_vec()))?;
    let stable = capture_state(roots, affected, baseline).map_err(|error| {
        failure(
            format!("{error}; verified backup retained at {}", backup.display()),
            Some(backup.to_path_buf()),
            affected.to_vec(),
        )
    })?;
    if stable != state {
        return Err(failure(
            format!(
                "hook recovery source/configuration drift detected after backup; no hooks were changed; verified backup retained at {}",
                backup.display()
            ),
            Some(backup.to_path_buf()),
            affected.to_vec(),
        ));
    }
    if roots_for(current_root)
        .map_err(|error| failure(error, Some(backup.to_path_buf()), affected.to_vec()))?
        != roots
    {
        return Err(failure(
            "affected worktree inventory changed after backup; no hooks were changed",
            Some(backup.to_path_buf()),
            affected.to_vec(),
        ));
    }
    check_leases(guards).map_err(|error| {
        failure(
            format!("{error}; verified backup retained at {}", backup.display()),
            Some(backup.to_path_buf()),
            affected.to_vec(),
        )
    })?;

    check_git_writer_locks(roots)
        .map_err(|error| failure(error, Some(backup.to_path_buf()), affected.to_vec()))?;
    validate_worktree_hook_configuration(roots)
        .map_err(|error| failure(error, Some(backup.to_path_buf()), affected.to_vec()))?;
    let mut ordered = roots.to_vec();
    ordered.sort_by(|left, right| {
        (left.repo_root == current_root).cmp(&(right.repo_root == current_root))
    });
    let mut changed = Vec::new();
    for root in &ordered {
        if !affected
            .iter()
            .any(|worktree| worktree.repo_root == root.repo_root)
        {
            continue;
        }
        if let Err(error) = interlock::install_fresh_baseline(&root.repo_root, baseline) {
            return Err(failure(
                format!(
                    "verified backup retained at {}; repair partially applied to {:?}; {error}; remaining native recovery steps: inspect those roots, then rerun `sd doctor fix -p \"{}\" -o \"<new-external-backup>\"` with a different output file",
                    backup.display(),
                    changed,
                    baseline.display()
                ),
                Some(backup.to_path_buf()),
                affected.to_vec(),
            ));
        }
        changed.push(root.repo_root.clone());
    }
    check_leases(guards).map_err(|error| {
        failure(
            format!(
                "verified backup retained at {}; leases failed after updates to {:?}: {error}",
                backup.display(),
                changed
            ),
            Some(backup.to_path_buf()),
            affected.to_vec(),
        )
    })?;
    verify_repaired(roots, affected, baseline, current_root).map_err(|error| {
        failure(
            format!(
                "verified backup retained at {}; repaired paths {:?}; verification failed: {error}; remaining native recovery steps: inspect those roots, then rerun `sd doctor fix -p \"{}\" -o \"<new-external-backup>\"` with a different output file",
                backup.display(),
                changed,
                baseline.display()
            ),
            Some(backup.to_path_buf()),
            affected.to_vec(),
        )
    })?;
    let after = capture_state(roots, affected, baseline).map_err(|error| {
        failure(
            format!(
                "verified backup retained at {}; final preservation check failed: {error}",
                backup.display()
            ),
            Some(backup.to_path_buf()),
            affected.to_vec(),
        )
    })?;
    verify_preserved(&state, &after).map_err(|error| {
        failure(
            format!(
                "verified backup retained at {}; preservation verification failed: {error}",
                backup.display()
            ),
            Some(backup.to_path_buf()),
            affected.to_vec(),
        )
    })?;
    Ok(RecoveryReceipt {
        baseline: baseline.to_path_buf(),
        backup: backup.to_path_buf(),
        worktrees: affected_worktrees(roots),
    })
}

fn roots_for(repo_root: &Path) -> Result<Vec<Root>, String> {
    let current = GitRepository::discover(repo_root).map_err(|error| error.to_string())?;
    let mut roots = BTreeMap::new();
    for worktree in current
        .list_worktrees()
        .map_err(|error| error.to_string())?
    {
        let repository =
            GitRepository::discover(&worktree.path).map_err(|error| error.to_string())?;
        let name =
            crate::workspace_init::worktree_name(&repository).map_err(|error| error.to_string())?;
        add_root(&mut roots, &worktree.path, &name)?;
    }
    Ok(roots.into_values().collect())
}

fn add_root(roots: &mut BTreeMap<PathBuf, Root>, path: &Path, name: &str) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        format!(
            "affected worktree {} is inaccessible: {error}",
            path.display()
        )
    })?;
    if !metadata.file_type().is_dir() {
        return Err(format!(
            "affected worktree {} is not a regular directory",
            path.display()
        ));
    }
    let repo_root = canonical_path(path).map_err(|error| {
        format!(
            "cannot canonicalize affected worktree {}: {error}",
            path.display()
        )
    })?;
    let repository = Repository::open(&repo_root).map_err(|error| {
        format!(
            "cannot open affected worktree {}: {error}",
            repo_root.display()
        )
    })?;
    let git_dir = canonical_path(repository.path()).map_err(|error| {
        format!(
            "cannot canonicalize Git directory {}: {error}",
            repository.path().display()
        )
    })?;
    let common_git_dir = canonical_path(repository.commondir()).map_err(|error| {
        format!(
            "cannot canonicalize common Git directory {}: {error}",
            repository.commondir().display()
        )
    })?;
    roots.insert(
        repo_root.clone(),
        Root {
            repo_root,
            worktree: name.to_owned(),
            git_dir,
            common_git_dir,
        },
    );
    Ok(())
}

fn affected_worktrees(roots: &[Root]) -> Vec<AffectedWorktree> {
    roots
        .iter()
        .filter(|root| {
            WorkspacePaths::from_repo_root(&root.repo_root)
                .root()
                .is_dir()
        })
        .map(|root| AffectedWorktree {
            repo_root: root.repo_root.clone(),
            worktree: root.worktree.clone(),
        })
        .collect()
}

fn validate_prior_graph(root: &Root) -> Result<(), String> {
    let managed = WorkspacePaths::from_repo_root(&root.repo_root).git_interlock_hooks_dir();
    interlock::resolve_adopted_prior_hooks_path(&root.repo_root, &slash(&managed))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn validate_baseline(baseline: &Path, roots: &[Root]) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(baseline).map_err(|error| {
        format!(
            "baseline directory is inaccessible {}: {error}",
            baseline.display()
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(format!(
            "baseline must be a non-symlink user-hook directory: {}",
            baseline.display()
        ));
    }
    let baseline = canonical_path(baseline).map_err(|error| {
        format!(
            "cannot canonicalize baseline {}: {error}",
            baseline.display()
        )
    })?;
    if managed_path_for(&baseline).is_some() {
        return Err(format!(
            "managed baseline is not allowed: {}",
            baseline.display()
        ));
    }
    for (name, verb, guidance) in [
        ("pre-commit", "commit", "sd submit"),
        ("reference-transaction", "commit", "sd submit"),
        ("pre-push", "push", "sd push"),
    ] {
        let path = baseline.join(name);
        match fs::read(&path) {
            Ok(bytes) if bytes == interlock::hook_body(verb, guidance).as_bytes() => {
                return Err(format!(
                    "managed guard is not a user-hook baseline: {}",
                    path.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "cannot inspect baseline hook {}: {error}",
                    path.display()
                ))
            }
        }
    }
    for root in roots {
        let workspace = WorkspacePaths::from_repo_root(&root.repo_root);
        for managed in [
            workspace.git_interlock_hooks_dir(),
            workspace.root().to_path_buf(),
        ] {
            if is_within(&baseline, &absolute_path(&managed)?) {
                return Err(format!(
                    "managed baseline is not allowed: {}",
                    baseline.display()
                ));
            }
        }
    }
    Ok(baseline)
}

fn validate_backup(backup: &Path, baseline: &Path, roots: &[Root]) -> Result<PathBuf, String> {
    let parent = backup
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| {
            "external backup must name a file in an existing parent directory".to_owned()
        })?;
    let parent_metadata = fs::symlink_metadata(parent)
        .map_err(|error| format!("external backup parent must already exist: {error}"))?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.file_type().is_dir() {
        return Err(
            "external backup parent must be an accessible non-symlink directory".to_owned(),
        );
    }
    let parent = canonical_path(parent)
        .map_err(|error| format!("cannot canonicalize external backup parent: {error}"))?;
    let name = backup
        .file_name()
        .ok_or_else(|| "external backup must name a file".to_owned())?;
    let backup = parent.join(name);
    match fs::symlink_metadata(&backup) {
        Ok(_) => {
            return Err(format!(
                "backup already exists and will not be overwritten: {}",
                backup.display()
            ))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "cannot inspect backup path {}: {error}",
                backup.display()
            ))
        }
    }
    let mut forbidden = vec![baseline.to_path_buf()];
    for root in roots {
        forbidden.extend([
            root.repo_root.clone(),
            root.git_dir.clone(),
            root.common_git_dir.clone(),
            WorkspacePaths::from_repo_root(&root.repo_root)
                .root()
                .to_path_buf(),
        ]);
    }
    if forbidden.iter().any(|path| is_within(&backup, path)) {
        return Err(format!("backup must be an external backup outside every repository, Git metadata, and user-hook directory: {}", backup.display()));
    }
    Ok(backup)
}

fn shared_workspace(root: &Root) -> Result<WorkspacePaths, String> {
    WorkspacePaths::from_common_git_dir(&root.common_git_dir)
        .ok_or_else(|| "common Git directory has no workspace parent".to_owned())
}

fn recovery_lock_paths(
    roots: &[Root],
    affected: &[AffectedWorktree],
) -> Result<Vec<PathBuf>, RecoveryError> {
    let mut paths = Vec::new();
    for root in roots {
        let shared =
            shared_workspace(root).map_err(|error| failure(error, None, affected.to_vec()))?;
        paths.push(shared.worktree_dir(&root.worktree));
        paths.extend(
            interlock::hook_lease_paths(&root.repo_root)
                .map_err(|error| failure(error.to_string(), None, affected.to_vec()))?,
        );
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn capture_state(
    roots: &[Root],
    affected: &[AffectedWorktree],
    baseline: &Path,
) -> Result<CapturedState, String> {
    check_git_writer_locks(roots)?;
    let mut state_roots = Vec::new();
    let mut payloads = BTreeMap::new();
    let lock_paths = recovery_lock_paths(roots, affected).map_err(|error| error.to_string())?;
    let shared = shared_workspace(roots.first().ok_or("no affected worktrees")?)?;
    walk_payload_tree(shared.root(), "shared/", &mut payloads, &lock_paths)?;
    walk_payload_tree(baseline, "baseline/", &mut payloads, &[])?;
    for root in roots {
        let workspace = WorkspacePaths::from_repo_root(&root.repo_root);
        if workspace.root() != shared.root() {
            match fs::symlink_metadata(workspace.root()) {
                Ok(_) => walk_payload_tree(
                    workspace.root(),
                    &format!("workspace/{}/", root.worktree),
                    &mut payloads,
                    &lock_paths,
                )?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!(
                        "cannot inspect {}: {error}",
                        workspace.root().display()
                    ))
                }
            }
        }
        let pending_path = shared.pending_path(&root.worktree);
        let (pending, _) = crate::sidecar::read_pending(
            &pending_path,
            PendingState {
                version: crate::sidecar::PENDING_VERSION,
                changelists: Default::default(),
                chunk_ownership: None,
                ownership: None,
                transition: None,
            },
        )
        .map_err(|error| error.to_string())?;
        let repository = Repository::open(&root.repo_root).map_err(|error| error.to_string())?;
        let (head, reference) = match repository.head() {
            Ok(head) => (
                head.target().map(|oid| oid.to_string()),
                Some(head.name().map_err(|error| error.to_string())?.to_owned()),
            ),
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => (None, None),
            Err(error) => return Err(format!("cannot inspect HEAD: {error}")),
        };
        let refs = read_refs(&repository)?;
        for changelist in pending.changelists.values() {
            for file in &changelist.files {
                let declared = Path::new(&file.workspace_path);
                let source = if declared.is_absolute() {
                    declared.to_path_buf()
                } else {
                    root.repo_root
                        .join(safe_relative_path(&file.workspace_path)?)
                };
                if !is_within(&source, &root.repo_root) {
                    return Err(format!(
                        "declared pending payload is outside its worktree: {}",
                        source.display()
                    ));
                }
                if file.action != "delete" {
                    let metadata = fs::symlink_metadata(&source).map_err(|error| {
                        format!(
                            "declared pending payload {} is missing or inaccessible: {error}",
                            source.display()
                        )
                    })?;
                    if !metadata.file_type().is_file() {
                        return Err(format!(
                            "declared pending payload is not a regular file: {}",
                            source.display()
                        ));
                    }
                }
            }
        }
        for entry in crate::snapshot::collect_pending_worktree_entries(&root.repo_root, &pending)
            .map_err(|error| error.to_string())?
        {
            add_file_payload(
                &mut payloads,
                format!("pending/{}/{}", root.worktree, entry.name),
                &entry.source_path,
            )?;
        }
        let mut deleted = Vec::new();
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .exclude_submodules(true);
        let statuses = repository
            .statuses(Some(&mut options))
            .map_err(|error| error.to_string())?;
        for entry in statuses.iter() {
            let status = entry.status();
            let path = entry.path().map_err(|error| error.to_string())?;
            let relative = safe_relative_path(path)?;
            let source = root.repo_root.join(&relative);
            match fs::symlink_metadata(&source) {
                Ok(metadata) if metadata.file_type().is_file() => {
                    add_file_payload(
                        &mut payloads,
                        format!("worktree/{}/source/{}", root.worktree, slash(&relative)),
                        &source,
                    )?;
                }
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(format!(
                        "unsafe symlink in source worktree: {}",
                        source.display()
                    ))
                }
                Ok(_) => return Err(format!("non-regular source payload: {}", source.display())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if status.intersects(Status::WT_DELETED | Status::INDEX_DELETED) {
                        deleted.push(slash(&relative));
                    } else {
                        return Err(format!(
                            "declared Git source payload is missing: {}",
                            source.display()
                        ));
                    }
                }
                Err(error) => {
                    return Err(format!(
                        "could not inspect source {}: {error}",
                        source.display()
                    ))
                }
            }
        }
        deleted.sort();
        let common_config = root.common_git_dir.join("config");
        add_file_payload(
            &mut payloads,
            format!("git/{}/common-config", root.worktree),
            &common_config,
        )?;
        let head_path = root.git_dir.join("HEAD");
        add_file_payload(
            &mut payloads,
            format!("git/{}/HEAD", root.worktree),
            &head_path,
        )?;
        for name in ["index", "config.worktree"] {
            let path = root.git_dir.join(name);
            match fs::symlink_metadata(&path) {
                Ok(_) => add_file_payload(
                    &mut payloads,
                    format!("git/{}/{name}", root.worktree),
                    &path,
                )?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!(
                        "cannot inspect Git payload {}: {error}",
                        path.display()
                    ))
                }
            }
        }
        state_roots.push(RootState {
            root: root.clone(),
            head,
            reference,
            refs,
            named_changelists: pending.changelists.keys().cloned().collect(),
            deleted,
            config: config_without_hooks_path(&root.common_git_dir.join("config"))?,
        });
    }
    let payloads = payloads.into_values().collect();
    Ok(CapturedState {
        roots: state_roots,
        payloads,
    })
}

fn check_git_writer_locks(roots: &[Root]) -> Result<(), String> {
    for root in roots {
        for path in [
            root.git_dir.join("index.lock"),
            root.git_dir.join("HEAD.lock"),
            root.common_git_dir.join("config.lock"),
            root.common_git_dir.join("packed-refs.lock"),
        ] {
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    return Err(format!(
                        "Git writer lock is busy at {}; stop the writer before hook recovery",
                        path.display()
                    ))
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!(
                        "cannot inspect Git writer lock {}: {error}",
                        path.display()
                    ))
                }
            }
        }
    }
    Ok(())
}

fn config_without_hooks_path(path: &Path) -> Result<Vec<(String, Option<String>)>, String> {
    let config = git2::Config::open(path).map_err(|error| error.to_string())?;
    let mut entries = config.entries(None).map_err(|error| error.to_string())?;
    let mut result = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.name().map_err(|error| error.to_string())?.to_owned();
        if !name.eq_ignore_ascii_case("core.hookspath") {
            result.push((
                name,
                if entry.has_value() {
                    Some(entry.value().map_err(|error| error.to_string())?.to_owned())
                } else {
                    None
                },
            ));
        }
    }
    result.sort();
    Ok(result)
}

fn walk_payload_tree(
    directory: &Path,
    prefix: &str,
    payloads: &mut BTreeMap<String, Payload>,
    lock_paths: &[PathBuf],
) -> Result<(), String> {
    let metadata = fs::symlink_metadata(directory).map_err(|error| {
        format!(
            "could not inspect workspace {}: {error}",
            directory.display()
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(format!(
            "unsafe workspace directory: {}",
            directory.display()
        ));
    }
    for entry in fs::read_dir(directory)
        .map_err(|error| format!("could not read workspace {}: {error}", directory.display()))?
    {
        let entry = entry.map_err(|error| {
            format!(
                "could not read workspace entry in {}: {error}",
                directory.display()
            )
        })?;
        let path = entry.path();
        if is_lock_artifact(&path, lock_paths) {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| format!("workspace path is not UTF-8: {}", path.display()))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("could not inspect {}: {error}", path.display()))?;
        if file_type.is_symlink() {
            return Err(format!(
                "unsafe symlink in affected workspace: {}",
                path.display()
            ));
        }
        if file_type.is_dir() {
            walk_payload_tree(&path, &format!("{prefix}{name}/"), payloads, lock_paths)?;
        } else if file_type.is_file() {
            add_file_payload(payloads, format!("{prefix}{name}"), &path)?;
        } else {
            return Err(format!("non-regular workspace payload: {}", path.display()));
        }
    }
    Ok(())
}

fn is_lock_artifact(path: &Path, lock_paths: &[PathBuf]) -> bool {
    let volatile = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name,
                "worktrees"
                    | "journal"
                    | "perf"
                    | "vdiff"
                    | "review"
                    | "cl-counter"
                    | "streams.json"
            )
        });
    volatile
        || lock_paths
            .iter()
            .any(|lock| path == lock.join(".lock") || path.starts_with(lock.join(".lock.lock")))
}

fn add_file_payload(
    payloads: &mut BTreeMap<String, Payload>,
    name: String,
    path: &Path,
) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("could not inspect Git state {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(format!("unsafe Git state payload: {}", path.display()));
    }
    let file = File::open(path)
        .map_err(|error| format!("could not read payload {}: {error}", path.display()))?;
    #[cfg(unix)]
    let permissions = {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode()
    };
    #[cfg(not(unix))]
    let permissions = u32::from(metadata.permissions().readonly());
    let payload = Payload {
        path: name.clone(),
        source: path.to_path_buf(),
        sha256: reader_digest(file)?,
        permissions,
    };
    if let Some(previous) = payloads.insert(name.clone(), payload.clone()) {
        if previous != payload {
            return Err(format!("conflicting recovery payload path: {name}"));
        }
    }
    Ok(())
}

fn read_refs(repository: &Repository) -> Result<Vec<Value>, String> {
    let mut refs = Vec::new();
    let references = repository.references().map_err(|error| error.to_string())?;
    for reference in references {
        let reference = reference.map_err(|error| error.to_string())?;
        let name = reference.name().map_err(|error| error.to_string())?;
        refs.push(json!({
            "name": name,
            "target": reference.target().map(|oid| oid.to_string()),
            "symbolicTarget": reference.symbolic_target().map_err(|error| error.to_string())?,
        }));
    }
    refs.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));
    Ok(refs)
}

fn manifest_bytes(baseline: &Path, state: &CapturedState) -> Result<Vec<u8>, String> {
    let manifest_payloads = state
        .payloads
        .iter()
        .enumerate()
        .map(|(index, payload)| ManifestPayload {
            path: payload.path.clone(),
            entry: format!("payloads/{index:08}"),
            sha256: payload.sha256.clone(),
            permissions: payload.permissions,
        })
        .collect::<Vec<_>>();
    let worktrees = state
        .roots
        .iter()
        .map(|root| ManifestWorktree {
            repo_root: root.root.repo_root.to_string_lossy().into_owned(),
            worktree: &root.root.worktree,
            head: &root.head,
            head_ref: &root.reference,
            refs: &root.refs,
            named_changelists: &root.named_changelists,
            deleted: &root.deleted,
        })
        .collect();
    let manifest = Manifest {
        version: 1,
        baseline: baseline.to_string_lossy().into_owned(),
        worktrees,
        payloads: manifest_payloads,
    };
    serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())
}

fn write_backup(path: &Path, baseline: &Path, state: &CapturedState) -> Result<(), String> {
    let file = OpenOptions::new().write(true).create_new(true).open(path).map_err(|error| {
        format!("could not create new external backup {} (existing files are never overwritten): {error}", path.display())
    })?;
    let mut archive = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    archive
        .start_file("manifest.json", options)
        .map_err(|error| error.to_string())?;
    archive
        .write_all(&manifest_bytes(baseline, state)?)
        .map_err(|error| error.to_string())?;
    for (index, payload) in state.payloads.iter().enumerate() {
        #[cfg(unix)]
        let options = options.unix_permissions(payload.permissions);
        archive
            .start_file(format!("payloads/{index:08}"), options)
            .map_err(|error| error.to_string())?;
        let mut source = File::open(&payload.source).map_err(|error| {
            format!(
                "cannot read backup source {}: {error}",
                payload.source.display()
            )
        })?;
        std::io::copy(&mut source, &mut archive)
            .map_err(|error| format!("cannot write backup payload {}: {error}", payload.path))?;
    }
    let file = archive.finish().map_err(|error| error.to_string())?;
    file.sync_all()
        .map_err(|error| format!("could not flush backup {}: {error}", path.display()))?;
    #[cfg(unix)]
    File::open(path.parent().ok_or("backup has no parent directory")?)
        .and_then(|parent| parent.sync_all())
        .map_err(|error| format!("could not flush backup parent directory: {error}"))?;
    Ok(())
}

fn verify_backup(path: &Path, baseline: &Path, state: &CapturedState) -> Result<(), String> {
    let file = File::open(path)
        .map_err(|error| format!("could not reopen backup {}: {error}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| format!("could not read backup ZIP {}: {error}", path.display()))?;
    if archive.len() != state.payloads.len() + 1 {
        return Err("backup entry inventory mismatch".to_owned());
    }
    let mut manifest = Vec::new();
    archive
        .by_name("manifest.json")
        .map_err(|error| format!("backup manifest is missing: {error}"))?
        .read_to_end(&mut manifest)
        .map_err(|error| error.to_string())?;
    if manifest != manifest_bytes(baseline, state)? {
        return Err("backup manifest does not match the captured state".to_owned());
    }
    for (index, payload) in state.payloads.iter().enumerate() {
        let entry_name = format!("payloads/{index:08}");
        let entry = archive
            .by_name(&entry_name)
            .map_err(|error| format!("backup payload {entry_name} is missing: {error}"))?;
        if reader_digest(entry)? != payload.sha256 {
            return Err(format!("backup payload hash mismatch for {}", payload.path));
        }
    }
    Ok(())
}

fn verify_repaired(
    roots: &[Root],
    affected: &[AffectedWorktree],
    baseline: &Path,
    current_root: &Path,
) -> Result<(), String> {
    let selected = Repository::open(current_root)
        .and_then(|repository| repository.config())
        .and_then(|config| config.get_string("core.hooksPath"))
        .map_err(|error| format!("cannot verify selected managed hooks: {error}"))?;
    let selected = absolute_config_path(current_root, &selected);
    if !affected.iter().any(|worktree| {
        paths_equal(
            &selected,
            &WorkspacePaths::from_repo_root(&worktree.repo_root).git_interlock_hooks_dir(),
        )
    }) {
        return Err("selected hooks do not name a repaired managed dispatcher".to_owned());
    }
    for root in roots {
        let configured = Repository::open(&root.repo_root)
            .and_then(|repository| repository.config())
            .and_then(|config| config.get_string("core.hooksPath"))
            .map_err(|error| {
                format!(
                    "cannot verify effective hooks at {}: {error}",
                    root.repo_root.display()
                )
            })?;
        if !paths_equal(
            &absolute_config_path(&root.repo_root, &configured),
            &selected,
        ) {
            return Err(format!(
                "effective core.hooksPath is not protected at {}",
                root.repo_root.display()
            ));
        }
    }
    for worktree in affected {
        let root = roots
            .iter()
            .find(|root| root.repo_root == worktree.repo_root)
            .ok_or_else(|| {
                format!(
                    "affected root disappeared: {}",
                    worktree.repo_root.display()
                )
            })?;
        let workspace = WorkspacePaths::from_repo_root(&root.repo_root);
        let managed = absolute_path(&workspace.git_interlock_hooks_dir())?;
        let metadata = read_interlock_provenance(&workspace.git_interlock_meta_path())
            .map_err(|error| error.to_string())?;
        if !interlock::valid_provenance(&metadata, &root.repo_root, &managed)
            || metadata.prior_hooks_path() != slash(baseline)
        {
            return Err(format!(
                "repaired provenance did not verify at {}",
                root.repo_root.display()
            ));
        }
        for name in ["pre-commit", "reference-transaction", "pre-push"] {
            let path = workspace.git_interlock_hooks_dir().join(name);
            let body = fs::read_to_string(&path)
                .map_err(|error| format!("managed guard missing at {}: {error}", path.display()))?;
            let expected = match name {
                "pre-commit" => interlock::hook_body("commit", "sd submit"),
                "reference-transaction" => interlock::hook_body("commit", "sd submit"),
                _ => interlock::hook_body("push", "sd push"),
            };
            if body != expected {
                return Err(format!(
                    "managed guard verification failed at {}",
                    path.display()
                ));
            }
        }
        let pointer = workspace.git_interlock_hooks_dir().join("prior.path");
        let pointer_value = fs::read_to_string(&pointer).map_err(|error| {
            format!(
                "managed prior pointer missing at {}: {error}",
                pointer.display()
            )
        })?;
        if !paths_equal(prior_pointer_path(&pointer_value), baseline) {
            return Err(format!(
                "managed prior pointer mismatch at {}",
                pointer.display()
            ));
        }
        let inspection =
            interlock::inspect_git_interlock(&root.repo_root).map_err(|error| error.to_string())?;
        if inspection.developer_disabled || !inspection.healthy {
            return Err(format!(
                "managed protection is not enabled at {}",
                root.repo_root.display()
            ));
        }
        let resolved = crate::hook_protocol::lifecycle_hook_path(&root.repo_root, "pre-commit")?;
        if let Some(resolved) = resolved {
            if !paths_equal(&resolved, &baseline.join("pre-commit")) {
                return Err(format!(
                    "repaired user-hook resolution mismatch: {}",
                    root.repo_root.display()
                ));
            }
        }
    }
    Ok(())
}

fn verify_preserved(before: &CapturedState, after: &CapturedState) -> Result<(), String> {
    for original in &before.roots {
        let current = after
            .roots
            .iter()
            .find(|current| current.root.repo_root == original.root.repo_root)
            .ok_or_else(|| {
                format!(
                    "worktree disappeared: {}",
                    original.root.repo_root.display()
                )
            })?;
        if original.head != current.head
            || original.reference != current.reference
            || original.refs != current.refs
        {
            return Err(format!(
                "HEAD or Git references changed in {}",
                original.root.repo_root.display()
            ));
        }
        if original.named_changelists != current.named_changelists
            || original.deleted != current.deleted
            || original.config != current.config
        {
            return Err(format!(
                "pending changelists or deleted source state changed in {}",
                original.root.repo_root.display()
            ));
        }
    }
    let protected = |payload: &&Payload| {
        let parts = payload.path.split('/').collect::<Vec<_>>();
        let workspace_relative = match parts.as_slice() {
            ["shared", rest @ ..] => Some(rest.join("/")),
            ["workspace", _, rest @ ..] => Some(rest.join("/")),
            _ => None,
        };
        let allowed_hook = workspace_relative.is_some_and(|path| {
            matches!(
                path.as_str(),
                "git-hooks-meta.json"
                    | "git-hooks/pre-commit"
                    | "git-hooks/reference-transaction"
                    | "git-hooks/pre-push"
                    | "git-hooks/prior.path"
            )
        });
        !allowed_hook && !payload.path.ends_with("/common-config")
    };
    let before = before.payloads.iter().filter(protected).collect::<Vec<_>>();
    let after = after.payloads.iter().filter(protected).collect::<Vec<_>>();
    if before != after {
        return Err(
            "protected workspace, index, source, or selected user-hook inventory changed"
                .to_owned(),
        );
    }
    Ok(())
}

fn check_leases(guards: &[LockGuard]) -> Result<(), String> {
    for guard in guards {
        guard
            .refresh()
            .map_err(|error| format!("hook recovery lease refresh failed: {error}"))?;
        if guard.is_compromised() {
            return Err(format!(
                "hook recovery lease compromised at {}",
                guard.lock_dir().display()
            ));
        }
    }
    Ok(())
}

fn release_guards(guards: &mut Vec<LockGuard>) -> Option<String> {
    let mut errors = Vec::new();
    for guard in guards {
        if let Err(error) = guard.release() {
            errors.push(format!("{}: {error}", guard.lock_dir().display()));
        }
    }
    (!errors.is_empty()).then(|| errors.join("; "))
}

fn append_release(detail: String, release: Option<String>) -> String {
    release.map_or(detail.clone(), |error| {
        format!("{detail}; lease release failed: {error}")
    })
}

fn failure(
    detail: impl Into<String>,
    backup: Option<PathBuf>,
    worktrees: Vec<AffectedWorktree>,
) -> RecoveryError {
    RecoveryError {
        detail: detail.into(),
        backup,
        worktrees,
    }
}

fn safe_relative_path(path: &str) -> Result<PathBuf, String> {
    let path = Path::new(path);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(format!(
            "unsafe source path in Git status: {}",
            path.display()
        ));
    }
    Ok(path.to_path_buf())
}

fn managed_path_for(path: &Path) -> Option<PathBuf> {
    (path.file_name().is_some_and(|name| name == "git-hooks")
        && path
            .parent()
            .is_some_and(|parent| parent.file_name().is_some_and(|name| name == ".sd")))
    .then(|| path.to_path_buf())
}

fn absolute_config_path(root: &Path, value: &str) -> PathBuf {
    let path = Path::new(value);
    normalize_path(&if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    })
}

fn absolute_path(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        Ok(normalize_path(path))
    } else {
        std::env::current_dir()
            .map(|current| normalize_path(&current.join(path)))
            .map_err(|error| error.to_string())
    }
}

fn canonical_or_original(path: &Path) -> PathBuf {
    canonical_path(path).unwrap_or_else(|_| normalize_path(path))
}

fn canonical_path(path: &Path) -> std::io::Result<PathBuf> {
    let path = fs::canonicalize(path)?;
    #[cfg(windows)]
    {
        let text = path.to_str().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "path is not UTF-8")
        })?;
        Ok(PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)))
    }
    #[cfg(not(windows))]
    Ok(path)
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                result.pop();
            }
            other => result.push(other.as_os_str()),
        }
    }
    result
}

fn paths_equal(left: &Path, right: &Path) -> bool {
    if cfg!(windows) {
        left.to_string_lossy()
            .replace('\\', "/")
            .eq_ignore_ascii_case(&right.to_string_lossy().replace('\\', "/"))
    } else {
        left == right
    }
}

fn is_within(path: &Path, root: &Path) -> bool {
    let path = path_key(&canonical_or_original(path));
    let root = path_key(&canonical_or_original(root));
    path == root || path.starts_with(&format!("{}/", root.trim_end_matches('/')))
}

fn path_key(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        value.to_ascii_lowercase()
    } else {
        value
    }
}

fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn prior_pointer_path(value: &str) -> &Path {
    Path::new(
        value
            .strip_suffix("\r\n")
            .or_else(|| value.strip_suffix('\n'))
            .unwrap_or(value),
    )
}

fn reader_digest(reader: impl Read) -> Result<String, String> {
    let mut reader = BufReader::new(reader);
    let mut digest = Sha256::new();
    loop {
        let bytes = reader.fill_buf().map_err(|error| error.to_string())?;
        let count = bytes.len();
        if count == 0 {
            break;
        }
        digest.update(bytes);
        reader.consume(count);
    }
    let hash = digest.finalize();
    Ok(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_error_displays_backup_path_without_duplicating_it() {
        let backup = PathBuf::from("backup.zip");
        let error = failure("recovery failed", Some(backup.clone()), Vec::new());
        assert_eq!(
            error.to_string(),
            "recovery failed; backup path: backup.zip"
        );

        let detail = "verified backup retained at backup.zip";
        let error = failure(detail, Some(backup), Vec::new());
        assert_eq!(error.to_string(), detail);
    }

    #[test]
    fn volatile_workspace_entries_do_not_change_recovery_state() {
        assert!(is_lock_artifact(
            &std::env::temp_dir().join("workspace").join("journal"),
            &[],
        ));
        assert!(is_lock_artifact(
            &std::env::temp_dir().join("workspace").join("worktrees"),
            &[],
        ));
        assert!(is_lock_artifact(
            &std::env::temp_dir().join("workspace").join("vdiff"),
            &[],
        ));
        assert!(is_lock_artifact(
            &std::env::temp_dir().join("workspace").join("cl-counter"),
            &[],
        ));
        assert!(is_lock_artifact(
            &std::env::temp_dir().join("workspace").join("streams.json"),
            &[],
        ));
        assert!(!is_lock_artifact(
            &std::env::temp_dir().join("workspace").join("config.json"),
            &[],
        ));
    }

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> std::io::Result<Self> {
            let path =
                std::env::temp_dir().join(format!("soda-doctor-backup-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                panic!(
                    "could not remove doctor backup fixture {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    #[test]
    fn prior_pointer_framing_preserves_policy_whitespace() {
        assert_eq!(
            prior_pointer_path("user hooks \n"),
            Path::new("user hooks ")
        );
        assert_eq!(
            prior_pointer_path("user hooks \r\n"),
            Path::new("user hooks ")
        );
        assert_eq!(
            prior_pointer_path("user hooks \n\n"),
            Path::new("user hooks \n")
        );
    }

    fn inventory(directory: &Path) -> std::io::Result<BTreeMap<PathBuf, Option<Vec<u8>>>> {
        let mut result = BTreeMap::new();
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path.is_dir() {
                result.insert(path.clone(), None);
                result.extend(inventory(&path)?);
            } else {
                result.insert(path.clone(), Some(fs::read(&path)?));
            }
        }
        Ok(result)
    }

    #[test]
    fn pre_backup_failure_preserves_missing_lock_directories(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = fixture.0.join("repo");
        let repository = Repository::init(&root)?;
        crate::lifecycle::init(&root, &[])?;
        let workspace = WorkspacePaths::from_repo_root(&root);
        fs::remove_dir_all(workspace.git_interlock_hooks_dir())?;
        let pending_dir = workspace.worktree_dir("main");
        if pending_dir.exists() {
            fs::remove_dir_all(pending_dir)?;
        }
        fs::write(repository.path().join("index"), b"invalid index")?;
        let baseline = fixture.0.join("user-hooks");
        fs::create_dir(&baseline)?;
        let before = inventory(&root)?;
        let error = recover(&root, &baseline, &fixture.0.join("backup.zip"))
            .expect_err("invalid index must refuse backup");
        assert!(error.detail.contains("index"), "{error}");
        assert_eq!(inventory(&root)?, before);
        Ok(())
    }

    #[test]
    fn recovery_preserves_every_discovered_root() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let baseline = fixture.0.join("user-hooks");
        fs::create_dir(&baseline)?;
        let origin = fixture.0.join("adopted");
        let repository = Repository::init(&origin)?;
        let tree_id = repository.index()?.write_tree()?;
        let tree = repository.find_tree(tree_id)?;
        let signature = git2::Signature::now("Soda Recovery", "recovery@example.invalid")?;
        repository.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])?;
        crate::lifecycle::init(&origin, &[])?;
        let linked = fixture.0.join("unadopted");
        repository.worktree("unadopted", &linked, None)?;
        fs::write(origin.join("pending-source.txt"), "origin")?;
        fs::write(linked.join("pending-source.txt"), "linked")?;
        let roots = roots_for(&origin)?;
        let affected = vec![AffectedWorktree {
            repo_root: canonical_path(&origin)?,
            worktree: "main".to_owned(),
        }];
        let captured = capture_state(&roots, &affected, &baseline)?;
        assert_eq!(captured.roots.len(), roots.len());
        for root in &roots {
            assert!(captured
                .payloads
                .iter()
                .any(|payload| { payload.source == root.repo_root.join("pending-source.txt") }));
        }
        Ok(())
    }

    #[test]
    fn worktree_hook_override_is_rejected_before_recovery() -> Result<(), Box<dyn std::error::Error>>
    {
        let fixture = Fixture::new()?;
        let root = fixture.0.join("repo");
        let repository = Repository::init(&root)?;
        crate::lifecycle::init(&root, &[])?;
        repository
            .config()?
            .set_bool("extensions.worktreeConfig", true)?;
        let override_path = repository.path().join("config.worktree");
        let baseline = fixture.0.join("user-hooks");
        fs::create_dir(&baseline)?;
        fs::write(
            &override_path,
            format!("[core]\n\thooksPath = {}\n", slash(&baseline)),
        )?;
        let workspace = WorkspacePaths::from_repo_root(&root);
        let before = fs::read(workspace.git_interlock_meta_path())?;
        let error = recover(&root, &baseline, &fixture.0.join("backup.zip")).expect_err(
            "worktree-specific policy must not be reported protected through shared config",
        );
        assert!(
            error.detail.contains("worktree-specific core.hooksPath"),
            "{error}"
        );
        assert_eq!(fs::read(workspace.git_interlock_meta_path())?, before);
        assert_eq!(
            fs::read_to_string(&override_path)?,
            format!("[core]\n\thooksPath = {}\n", slash(&baseline))
        );
        Ok(())
    }

    #[test]
    fn backup_payloads_and_manifest_verify_against_the_captured_inventory(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let baseline = fixture.0.join("user hooks");
        fs::create_dir(&baseline)?;
        let hook = baseline.join("pre-commit");
        fs::write(&hook, b"#!/bin/sh\nexit 0\n")?;
        let mut payloads = BTreeMap::new();
        walk_payload_tree(&baseline, "baseline/", &mut payloads, &[])?;
        let before = CapturedState {
            roots: Vec::new(),
            payloads: payloads.into_values().collect(),
        };
        let backup = fixture.0.join("backup.zip");
        write_backup(&backup, &baseline, &before)?;
        verify_backup(&backup, &baseline, &before)?;
        let mut archive = zip::ZipArchive::new(File::open(&backup)?)?;
        let mut bytes = Vec::new();
        archive
            .by_name("payloads/00000000")?
            .read_to_end(&mut bytes)?;
        assert_eq!(bytes, fs::read(&hook)?);
        let mut changed = before.clone();
        changed.payloads[0].sha256 = reader_digest(&b"changed user hook"[..])?;
        assert!(verify_backup(&backup, &baseline, &changed).is_err());
        assert!(verify_preserved(&before, &changed).is_err());
        assert_eq!(fs::read(&hook)?, bytes);
        Ok(())
    }

    #[test]
    fn copied_managed_guards_require_a_real_user_hook_baseline(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let baseline = fixture.0.join("renamed hooks");
        fs::create_dir(&baseline)?;
        let hook = baseline.join("pre-commit");
        fs::write(&hook, interlock::hook_body("commit", "sd submit"))?;
        let error = validate_baseline(&baseline, &[])
            .expect_err("managed guards cannot become user policy");
        assert!(error.contains("managed guard"));
        fs::write(&hook, b"#!/bin/sh\nexit 0\n")?;
        assert_eq!(
            validate_baseline(&baseline, &[])?,
            canonical_path(&baseline)?
        );
        Ok(())
    }

    #[test]
    fn managed_prior_policy_requires_the_same_git_workspace(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new()?;
        let root = fixture.0.join("repo");
        Repository::init(&root)?;
        let other = fixture.0.join("other");
        let hooks = other.join(".sd").join("git-hooks");
        fs::create_dir_all(&hooks)?;
        let evidence = other.join(".sd").join("git-hooks-meta.json");
        fs::write(&evidence, b"external policy sentinel")?;
        let error = interlock::resolve_adopted_prior_hooks_path(&root, &slash(&hooks))
            .expect_err("cross-workspace dispatchers cannot be adopted as user hooks");
        assert!(
            error.to_string().contains("another Git workspace"),
            "{error}"
        );
        assert_eq!(fs::read(&evidence)?, b"external policy sentinel");
        Ok(())
    }
}
