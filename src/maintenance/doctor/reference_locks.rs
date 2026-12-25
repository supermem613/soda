use super::*;
use crate::config::ConfigSource;
use crate::git::reference_locks::reference_lock_anchor;

// Git reference locks are held for milliseconds during ref-update commits, unlike
// index.lock which can stay open across large index writes. When
// doctor.indexLockStaleHours is unconfigured (ConfigSource::Default), treat empty
// unowned reference locks older than 5 minutes as stale so sd doctor fix can
// reclaim pre-1.17.6 or orphaned locks on Windows after exclusive-handle checks.
const DEFAULT_UNOWNED_REFERENCE_LOCK_STALE_AGE: Duration = Duration::from_secs(5 * 60);

pub(super) fn git_reference_locks_check(repo_root: &Path, fix: bool) -> Vec<Check> {
    let _sample = crate::perf::sample("doctor:git-reference-locks");
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Vec::new(),
    };
    let mut checks = git_reference_lock_check(repo_root, &context, "HEAD", fix)
        .into_iter()
        .collect::<Vec<_>>();
    if let Some(reference) = &context.repository.info().head_name {
        checks.extend(git_reference_lock_check(
            repo_root, &context, reference, fix,
        ));
    } else {
        let diagnostic =
            match crate::workspace_init::resolve_diagnostic_repository_context_with_repository(
                &context.repository,
            ) {
                Ok(diagnostic) => diagnostic,
                Err(error) => {
                    checks.push(error_check("git-reference-lock", error));
                    return checks;
                }
            };
        match read_json(&diagnostic.paths.streams_path()) {
            Ok(Some(state)) => {
                if let Some(name) = state["current"][&diagnostic.worktree]
                    .as_str()
                    .filter(|name| *name != "default")
                {
                    checks.extend(git_reference_lock_check(
                        repo_root,
                        &context,
                        &crate::stream::named_ref(name),
                        fix,
                    ));
                }
            }
            Ok(None) => {}
            Err(error) => checks.push(error_check("git-reference-lock", error)),
        }
    }
    checks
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
    let lock_path = directory.join(format!("{reference}.lock"));
    match fs::symlink_metadata(&lock_path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => return Some(error_check("git-reference-lock", error)),
    };
    let issue = |detail: &str, action: &str| {
        Some(Check::issue(
            "git-reference-lock",
            format!("Git reference {reference} is locked"),
            action,
            CheckRecord::new(
                "issue",
                "git-reference-lock",
                false,
                Some("reference-lock"),
                detail,
                action,
                Some(&lock_path),
            ),
        ))
    };
    let snapshot =
        match crate::git::reference_locks::reference_lock_snapshot(anchor_dir, &relative_lock) {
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
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() != 0 {
        return issue(
            "reference lock is not an empty, non-redirected regular file; preserved",
            "inspect `sd journal -t error` and the lock content before manual recovery",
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
        crate::locks::GitLockOwnership::HostMismatch(owner) => {
            return issue(
                &format!(
                    "reference lock belongs to another host ({})",
                    owner.format_summary(crate::locks::current_unix_millis())
                ),
                "inspect the lock on its owning host; do not remove it from this host",
            );
        }
        crate::locks::GitLockOwnership::SodaDead(owner) => {
            let summary = owner.format_summary(crate::locks::current_unix_millis());
            if !fix {
                return issue(
                    &format!(
                        "Git reference {reference} lock belongs to a dead Soda process ({summary})"
                    ),
                    "run `sd doctor fix` to reclaim the dead Soda reference lock",
                );
            }
            return match crate::git::reference_locks::reclaim_dead_soda_reference_lock(
                anchor_dir,
                &relative_lock,
                &file_id,
            ) {
                Ok(Some(_)) => Some(Check {
                    name: "git-reference-lock",
                    ok: true,
                    detail: format!("removed dead Soda reference lock for {reference} ({summary})"),
                    hint: None,
                    records: vec![fixed_record(
                        "git-reference-lock",
                        Some("reference-lock"),
                        &format!("removed dead Soda reference lock for {reference} ({summary})"),
                        "removed",
                        Some(&lock_path),
                        "removed",
                    )],
                }),
                Ok(None) if !lock_path.exists() => Some(Check::ok(
                    "git-reference-lock",
                    format!(
                        "dead Soda reference lock for {reference} disappeared during repair; preserved replacement state"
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
        crate::locks::GitLockOwnership::Foreign => {}
    }
    let (stale_after, using_default_window) =
        match ConfigResolver::from_platform(Some(repo_root.to_path_buf()), BTreeMap::new())
            .and_then(|resolver| resolver.resolve(ConfigKey::DoctorIndexLockStaleHours))
        {
            Ok(Some(resolved)) if resolved.source == ConfigSource::Default => {
                (DEFAULT_UNOWNED_REFERENCE_LOCK_STALE_AGE, true)
            }
            Ok(Some(resolved)) => match parse_index_lock_stale_age(&resolved.value) {
                Ok(age) => (age, false),
                Err(error) => return Some(error_check("git-reference-lock", error)),
            },
            Ok(None) => {
                return Some(error_check(
                    "git-reference-lock",
                    "doctor.indexLockStaleHours has no effective value",
                ))
            }
            Err(error) => return Some(error_check("git-reference-lock", error)),
        };
    let modified = match metadata.modified() {
        Ok(modified) => modified,
        Err(error) => return Some(error_check("git-reference-lock", error)),
    };
    let stale = SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age >= stale_after);
    if !stale {
        return issue(
            &format!("Git reference {reference} is blocked by a recent lock"),
            "inspect `sd journal -t error`; wait for or stop the other Git writer; do not remove an unknown-owner reference lock",
        );
    }
    if !cfg!(windows) {
        return issue(
            "reference lock is stale, but owner absence cannot be verified on this platform",
            "cannot verify the lock owner automatically; inspect `sd journal -t error` and leave the lock intact until ownership is established",
        );
    }
    if !fix {
        let detail = if using_default_window {
            "reference lock exceeds the default 5-minute stale window; owner verification is required before recovery"
        } else {
            "reference lock exceeds doctor.indexLockStaleHours; owner verification is required before recovery"
        };
        return issue(
            detail,
            "run `sd doctor fix` to verify that no live owner holds this stale reference lock and recover it safely",
        );
    }
    match crate::git::reference_locks::reclaim_stale_reference_lock(
        anchor_dir,
        &relative_lock,
        &file_id,
        modified,
        stale_after,
    ) {
        Ok(true) => Some(Check {
            name: "git-reference-lock",
            ok: true,
            detail: format!(
                "removed stale reference lock for {reference} after exclusive owner verification"
            ),
            hint: None,
            records: vec![fixed_record(
                "git-reference-lock",
                Some("reference-lock"),
                "removed stale empty reference lock after exclusive owner and file-instance verification",
                "removed",
                Some(&lock_path),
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
