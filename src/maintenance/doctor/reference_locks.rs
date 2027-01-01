use super::*;
use crate::config::ConfigSource;
use crate::git::reference_locks::reference_lock_anchor;

// Git holds its locks for milliseconds, and longer for a large index. When
// doctor.indexLockStaleHours is unconfigured (ConfigSource::Default), a lock without a recorded
// owner is stale after 5 minutes, but only where an exclusive open proves that no process has it.
const DEFAULT_UNOWNED_LOCK_STALE_AGE: Duration = Duration::from_secs(5 * 60);
// Without that proof the age is the only evidence, so it is the documented default of 24 hours.
const DEFAULT_UNPROVEN_LOCK_STALE_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Returns the age after which a lock without a live owner is stale, and whether it is the default.
/// A config that cannot be read must not stop the repair of a lock, so it counts as unconfigured.
pub(super) fn unowned_lock_stale_age(repo_root: &Path) -> (Duration, bool) {
    let configured = ConfigResolver::from_platform(Some(repo_root.to_path_buf()), BTreeMap::new())
        .and_then(|resolver| resolver.resolve(ConfigKey::DoctorIndexLockStaleHours))
        .ok()
        .flatten()
        .filter(|resolved| resolved.source != ConfigSource::Default)
        .and_then(|resolved| parse_index_lock_stale_age(&resolved.value).ok());
    match configured {
        Some(age) => (age, false),
        None if cfg!(windows) => (DEFAULT_UNOWNED_LOCK_STALE_AGE, true),
        None => (DEFAULT_UNPROVEN_LOCK_STALE_AGE, true),
    }
}

/// A lock file that Git creates beside the file that it protects.
struct GitLock<'a> {
    label: String,
    anchor_dir: &'a Path,
    relative: PathBuf,
    path: PathBuf,
    /// A recent lock on something that this worktree does not use is normal.
    only_stale: bool,
}

pub(super) fn git_reference_locks_check(repo_root: &Path, fix: bool) -> Vec<Check> {
    let _sample = crate::perf::sample("doctor:git-reference-locks");
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Vec::new(),
    };
    let mut references = vec!["HEAD".to_owned()];
    let mut problems = Vec::new();
    if let Some(reference) = &context.repository.info().head_name {
        references.push(reference.clone());
    } else {
        match current_stream_reference(&context) {
            Ok(reference) => references.extend(reference),
            Err(error) => problems.push(error_check("git-reference-lock", error)),
        }
    }
    let mut checks = references
        .iter()
        .filter_map(|reference| git_reference_lock_check(repo_root, &context, reference, fix))
        .collect::<Vec<_>>();
    checks.append(&mut problems);

    let common = &context.repository.info().common_git_dir;
    for name in ["config.lock", "packed-refs.lock"] {
        checks.extend(git_lock_check(
            repo_root,
            &GitLock {
                label: format!("Git file {}", name.trim_end_matches(".lock")),
                anchor_dir: common,
                relative: PathBuf::from(name),
                path: common.join(name),
                only_stale: false,
            },
            fix,
        ));
    }
    for relative in other_reference_locks(common, &references) {
        checks.extend(git_lock_check(
            repo_root,
            &GitLock {
                label: format!(
                    "Git reference {}",
                    relative.with_extension("").to_string_lossy()
                ),
                anchor_dir: common,
                path: common.join(&relative),
                relative,
                only_stale: true,
            },
            fix,
        ));
    }
    checks
}

fn current_stream_reference(context: &RepoContext) -> Result<Option<String>, String> {
    let diagnostic = crate::workspace_init::resolve_diagnostic_repository_context_with_repository(
        &context.repository,
    )
    .map_err(|error| error.to_string())?;
    let state = read_json(&diagnostic.paths.streams_path()).map_err(|error| error.to_string())?;
    Ok(state.and_then(|state| {
        state["current"][&diagnostic.worktree]
            .as_str()
            .filter(|name| *name != "default")
            .map(crate::stream::named_ref)
    }))
}

/// Lists the lock files below `refs` that belong to no reference in `known`. It follows no links.
fn other_reference_locks(common: &Path, known: &[String]) -> Vec<PathBuf> {
    let mut pending = vec![PathBuf::from("refs")];
    let mut locks = Vec::new();
    while let Some(directory) = pending.pop() {
        let Ok(entries) = fs::read_dir(common.join(&directory)) else {
            continue;
        };
        for entry in entries.flatten() {
            let relative = directory.join(entry.file_name());
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => pending.push(relative),
                Ok(kind)
                    if kind.is_file()
                        && relative
                            .extension()
                            .is_some_and(|extension| extension == "lock")
                        && !known
                            .iter()
                            .any(|name| relative == Path::new(&format!("{name}.lock"))) =>
                {
                    locks.push(relative)
                }
                _ => {}
            }
        }
    }
    locks.sort();
    locks
}

fn git_reference_lock_check(
    repo_root: &Path,
    context: &RepoContext,
    reference: &str,
    fix: bool,
) -> Option<Check> {
    let _sample = crate::perf::sample("doctor:git-reference-lock");
    if !git2::Reference::is_valid_name(reference) {
        return Some(error_check(
            "git-reference-lock",
            format!("cannot inspect an invalid Git reference: {reference}"),
        ));
    }
    let info = context.repository.info();
    let (anchor_dir, relative_lock) =
        reference_lock_anchor(&info.git_dir, &info.common_git_dir, reference);
    let directory = if reference == "HEAD" {
        &info.git_dir
    } else {
        &info.common_git_dir
    };
    git_lock_check(
        repo_root,
        &GitLock {
            label: format!("Git reference {reference}"),
            anchor_dir,
            relative: relative_lock,
            path: directory.join(format!("{reference}.lock")),
            only_stale: false,
        },
        fix,
    )
}

fn git_lock_check(repo_root: &Path, lock: &GitLock<'_>, fix: bool) -> Option<Check> {
    let GitLock {
        label,
        anchor_dir,
        relative: relative_lock,
        path: lock_path,
        only_stale,
    } = lock;
    match fs::symlink_metadata(lock_path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => return Some(error_check("git-reference-lock", error)),
    };
    let issue = |detail: &str, action: &str| {
        Some(Check::issue(
            "git-reference-lock",
            format!("{label} is locked"),
            action,
            CheckRecord::new(
                "issue",
                "git-reference-lock",
                false,
                Some("reference-lock"),
                detail,
                action,
                Some(lock_path),
            ),
        ))
    };
    let snapshot =
        match crate::git::reference_locks::reference_lock_snapshot(anchor_dir, relative_lock) {
            Ok(snapshot) => snapshot,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                return issue(
                    &format!("could not safely inspect reference lock: {error}"),
                    "inspect `sd journal -t error`; leave the unverified reference lock intact",
                )
            }
        };
    let metadata = snapshot.metadata;
    let file_id = snapshot.file_id;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        // Git writes only regular lock files, so no Git process owns this entry.
        if fix && damaged_state::set_aside(repo_root, lock_path).is_ok() {
            return Some(Check {
                name: "git-reference-lock",
                ok: true,
                detail: format!("moved an unsupported lock entry of {label} to the backup"),
                hint: None,
                records: vec![fixed_record(
                    "git-reference-lock",
                    Some("reference-lock"),
                    "moved an unsupported lock entry to .sd/damaged-state",
                    "removed",
                    Some(lock_path),
                    "removed",
                )],
            });
        }
        return issue(
            "reference lock is not a non-redirected regular file",
            "run `sd doctor fix`",
        );
    }
    match snapshot.ownership {
        crate::locks::GitLockOwnership::SodaLive(owner) => {
            return issue(
                &format!(
                    "reference lock belongs to a live Soda owner ({})",
                    owner.format_summary(crate::locks::current_unix_millis())
                ),
                "inspect `sd journal -t error`; wait for or stop the live owner; do not remove its lock",
            );
        }
        crate::locks::GitLockOwnership::SodaDead(owner) => {
            let summary = owner.format_summary(crate::locks::current_unix_millis());
            if !fix {
                return issue(
                    &format!("{label} lock belongs to a dead Soda process ({summary})"),
                    "run `sd doctor fix` to reclaim the dead Soda reference lock",
                );
            }
            return match crate::git::reference_locks::reclaim_dead_soda_reference_lock(
                anchor_dir,
                relative_lock,
                &file_id,
            ) {
                Ok(Some(_)) => Some(Check {
                    name: "git-reference-lock",
                    ok: true,
                    detail: format!("removed dead Soda reference lock for {label} ({summary})"),
                    hint: None,
                    records: vec![fixed_record(
                        "git-reference-lock",
                        Some("reference-lock"),
                        &format!("removed dead Soda reference lock for {label} ({summary})"),
                        "removed",
                        Some(lock_path),
                        "removed",
                    )],
                }),
                Ok(None) if !lock_path.exists() => Some(Check::ok(
                    "git-reference-lock",
                    format!(
                        "dead Soda reference lock for {label} disappeared during repair; preserved replacement state"
                    ),
                )),
                Ok(None) => issue(
                    "dead Soda reference lock has an open owner or changed during inspection; preserved",
                    "inspect `sd journal -t error`; leave the replacement lock intact and rerun `sd doctor`",
                ),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => Some(error_check("git-reference-lock", error)),
            };
        }
        // Another computer cannot be asked about its process, so the lock file itself is the evidence.
        crate::locks::GitLockOwnership::HostMismatch(_)
        | crate::locks::GitLockOwnership::Foreign => {}
    }
    let (stale_after, using_default_window) = unowned_lock_stale_age(repo_root);
    let modified = match metadata.modified() {
        Ok(modified) => modified,
        Err(error) => return Some(error_check("git-reference-lock", error)),
    };
    let stale = SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age >= stale_after);
    if !stale {
        if *only_stale {
            return None;
        }
        return issue(
            &format!("{label} is blocked by a recent lock"),
            "inspect `sd journal -t error`; wait for or stop the other Git writer; do not remove an unknown-owner reference lock",
        );
    }
    if !fix {
        let detail = if using_default_window {
            "the lock has no live owner and is older than the default stale age"
        } else {
            "the lock has no live owner and is older than doctor.indexLockStaleHours"
        };
        return issue(
            detail,
            "run `sd doctor fix` to verify that no live owner holds this stale reference lock and recover it safely",
        );
    }
    match crate::git::reference_locks::reclaim_stale_reference_lock(
        anchor_dir,
        relative_lock,
        &file_id,
        modified,
        stale_after,
    ) {
        Ok(true) => Some(Check {
            name: "git-reference-lock",
            ok: true,
            detail: format!(
                "removed stale reference lock for {label}"
            ),
            hint: None,
            records: vec![fixed_record(
                "git-reference-lock",
                Some("reference-lock"),
                "removed a stale lock that has no live owner",
                "removed",
                Some(lock_path),
                "removed",
            )],
        }),
        Ok(false) => issue(
            "stale reference lock has an open owner or changed during inspection; preserved",
            "inspect `sd journal -t error`; wait for or stop the writer, then rerun `sd doctor fix`",
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => Some(error_check("git-reference-lock", error)),
    }
}
