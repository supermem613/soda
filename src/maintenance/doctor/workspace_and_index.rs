use super::*;

pub(super) fn journal_structure_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("journal-structure", "not in a repo; skipped"),
        Err(_) => return Check::ok("journal-structure", "not in a repo; skipped"),
    };
    let journal_dir = context.workspace.journal_dir();
    if !journal_dir.is_dir() {
        return Check::ok(
            "journal-structure",
            "journal directory not present; skipped",
        );
    }
    let mut entries = match fs::read_dir(&journal_dir) {
        Ok(entries) => entries.filter_map(Result::ok).collect::<Vec<_>>(),
        Err(error) => return error_check("journal-structure", error),
    };
    entries.sort_by_key(|entry| entry.file_name());
    let issues = entries
        .iter()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "undo" {
                return !entry.file_type().is_ok_and(|kind| kind.is_dir());
            }
            if crate::journal::is_segment_name(&name) {
                return !entry.file_type().is_ok_and(|kind| kind.is_file());
            }
            if name == ".lock" || name.ends_with(".lock") {
                return !entry.file_type().is_ok_and(|kind| kind.is_file())
                    || match entry.metadata() {
                        Ok(metadata) => metadata.len() != 0,
                        Err(_) => true,
                    };
            }
            if name.ends_with(".lock.owner") {
                return !entry.file_type().is_ok_and(|kind| kind.is_file());
            }
            !name.contains(".tmp.")
        })
        .collect::<Vec<_>>();
    if issues.is_empty() {
        return Check::ok("journal-structure", "journal directory layout is healthy");
    }
    let mut records = Vec::new();
    let mut retained = 0usize;
    for entry in issues {
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown");
        let removal = fix.then(|| {
            if name == ".lock" || name.ends_with(".lock") || name.ends_with(".lock.owner") {
                return fs::remove_dir(&path);
            }
            entry.file_type().and_then(|kind| {
                let is_directory = kind.is_dir();
                #[cfg(windows)]
                let is_directory = {
                    use std::os::windows::fs::FileTypeExt;
                    is_directory || kind.is_symlink_dir()
                };
                if is_directory {
                    fs::remove_dir_all(&path)
                } else {
                    fs::remove_file(&path)
                }
            })
        });
        match removal {
            Some(Ok(())) => {
                records.push(fixed_record(
                    "journal-structure",
                    Some("unexpected-entry"),
                    &format!("removed unexpected journal entry {name}"),
                    "removed",
                    Some(&path),
                    "removed",
                ));
            }
            removal => {
                retained += 1;
                let detail = match removal {
                    Some(Err(error)) => {
                        format!("could not remove unexpected journal entry {name}: {error}")
                    }
                    _ => format!("unexpected entry {name} in the repo journal directory"),
                };
                records.push(record(
                    "issue",
                    "journal-structure",
                    false,
                    Some("unexpected-entry"),
                    &detail,
                    if fix {
                        "manual action required"
                    } else {
                        "run sd doctor fix"
                    },
                    Some(&path),
                ));
            }
        }
    }
    Check {
        name: "journal-structure",
        ok: retained == 0,
        detail: if fix {
            format!(
                "journal structure: removed {}, retained {retained}",
                records.len() - retained
            )
        } else {
            format!("{} unexpected journal entry(ies)", records.len())
        },
        hint: Some("resolve removal errors and rerun sd doctor fix".to_owned()),
        records,
    }
}

pub(super) fn vdiff_logs_check(repo_root: &Path, fix: bool) -> Check {
    vdiff_logs_check_with_grace(repo_root, fix, UNDO_HYGIENE_GRACE_MS)
}

pub(super) fn vdiff_logs_check_with_grace(repo_root: &Path, fix: bool, grace_ms: u128) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("vdiff-logs", "not in a repo; skipped"),
        Err(_) => return Check::ok("vdiff-logs", "not in a repo; skipped"),
    };
    let directory = context.workspace.root().join("vdiff");
    if !directory.exists() {
        return Check::ok("vdiff-logs", "no vdiff logs; skipped");
    }
    let now = now_ms();
    let mut stale = fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                return false;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !(name.starts_with("worker-") && name.ends_with(".log")) {
                return false;
            }
            let modified_ms = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis())
                .unwrap_or(0);
            now.saturating_sub(modified_ms) >= grace_ms
        })
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    stale.sort();
    if stale.is_empty() {
        return Check::ok("vdiff-logs", "no stale vdiff worker logs");
    }
    if !fix {
        let count = stale.len();
        return Check {
            name: "vdiff-logs",
            ok: false,
            detail: format!("{count} stale vdiff worker log(s) can be removed"),
            hint: Some("run `sd doctor fix` to remove stale vdiff worker logs".to_owned()),
            records: vec![record(
                "issue",
                "vdiff-logs",
                false,
                Some("vdiff-logs"),
                &format!(
                    "{count} stale vdiff worker log(s) in {}",
                    directory.display()
                ),
                "run `sd doctor fix`",
                Some(&directory),
            )],
        };
    }
    let mut records = Vec::new();
    let mut unresolved = 0usize;
    let total = stale.len();
    for path in stale {
        if fs::remove_file(&path).is_ok() {
            records.push(fixed_record(
                "vdiff-logs",
                Some("vdiff-logs"),
                &format!("removed stale vdiff log {}", path.display()),
                "removed",
                Some(&path),
                "removed",
            ));
        } else {
            unresolved += 1;
            records.push(record(
                "issue",
                "vdiff-logs",
                false,
                Some("vdiff-logs"),
                &format!("could not remove stale vdiff log {}", path.display()),
                "manual action required",
                Some(&path),
            ));
        }
    }
    Check {
        name: "vdiff-logs",
        ok: unresolved == 0,
        detail: format!("removed {} stale vdiff worker log(s)", total - unresolved),
        hint: Some("some stale vdiff worker logs could not be removed".to_owned()),
        records,
    }
}

pub(super) fn resolution_cache_retention_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("resolution-cache-retention", "not in a repo; skipped"),
        Err(_) => return Check::ok("resolution-cache-retention", "not in a repo; skipped"),
    };
    let path = context.workspace.resolution_cache_path();
    if !path.is_file() {
        return Check::ok(
            "resolution-cache-retention",
            "no resolution cache present; skipped",
        );
    }
    if !fix {
        return match crate::resolution_cache::inspect_resolution_cache_prunable(&path) {
            Ok((0, _)) => Check::ok(
                "resolution-cache-retention",
                "resolution cache is within retention limits",
            ),
            Ok((prunable, bytes_before)) => Check::issue(
                "resolution-cache-retention",
                format!(
                    "resolution cache ({bytes_before} bytes) has {prunable} entry(ies) beyond retention limits"
                ),
                "run `sd doctor fix` to prune oldest resolution cache entries",
                CheckRecord::new(
                    "issue",
                    "resolution-cache-retention",
                    false,
                    Some("resolution-cache-retention"),
                    &format!(
                        "resolution cache ({bytes_before} bytes) exceeds cap ({prunable} oldest entry(ies) prunable)"
                    ),
                    "run `sd doctor fix`",
                    Some(&path),
                ),
            ),
            Err(error) => error_check("resolution-cache-retention", error),
        };
    }
    match crate::resolution_cache::prune_workspace_resolution_cache_for_doctor(&context.workspace) {
        Ok((0, _, _)) => Check::ok(
            "resolution-cache-retention",
            "resolution cache is within retention limits",
        ),
        Ok((removed, bytes_before, bytes_after)) => {
            let reclaimed = bytes_before.saturating_sub(bytes_after);
            let detail = format!(
                "pruned {removed} oldest resolution cache entry(ies), reclaimed {reclaimed} byte(s)"
            );
            Check {
                name: "resolution-cache-retention",
                ok: true,
                detail: detail.clone(),
                hint: None,
                records: vec![fixed_record(
                    "resolution-cache-retention",
                    Some("resolution-cache-retention"),
                    &detail,
                    "pruned",
                    Some(&path),
                    "pruned",
                )],
            }
        }
        Err(error) => error_check("resolution-cache-retention", error),
    }
}

pub(super) fn perf_reports_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("perf-reports", "not in a repo; skipped"),
        Err(_) => return Check::ok("perf-reports", "not in a repo; skipped"),
    };
    let directory = context.workspace.root().join("perf");
    if !directory.exists() {
        return Check::ok("perf-reports", "no perf reports; skipped");
    }
    let mut reports = fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "json")
        })
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    reports.sort();
    if reports.len() <= PERF_REPORT_RETENTION {
        return Check::ok(
            "perf-reports",
            format!(
                "{} perf report(s) within retention of {}",
                reports.len(),
                PERF_REPORT_RETENTION
            ),
        );
    }
    let stale_count = reports.len() - PERF_REPORT_RETENTION;
    let stale = reports.drain(..stale_count).collect::<Vec<_>>();
    if !fix {
        return Check {
            name: "perf-reports",
            ok: false,
            detail: format!(
                "{} perf reports exceed retention of {}; {} prunable",
                reports.len() + stale_count,
                PERF_REPORT_RETENTION,
                stale_count
            ),
            hint: Some("run `sd doctor fix` to prune old perf reports".to_owned()),
            records: vec![record(
                "issue",
                "perf-reports",
                false,
                Some("perf-reports"),
                &format!("{stale_count} perf report(s) beyond the newest {PERF_REPORT_RETENTION}"),
                "run `sd doctor fix`",
                Some(&directory),
            )],
        };
    }
    let mut records = Vec::new();
    let mut unresolved = 0;
    for path in stale {
        if fs::remove_file(&path).is_ok() {
            records.push(fixed_record(
                "perf-reports",
                Some("perf-reports"),
                &format!("removed old perf report {}", path.display()),
                "removed",
                Some(&path),
                "removed",
            ));
        } else {
            unresolved += 1;
            records.push(record(
                "issue",
                "perf-reports",
                false,
                Some("perf-reports"),
                &format!("could not remove old perf report {}", path.display()),
                "manual action required",
                Some(&path),
            ));
        }
    }
    Check {
        name: "perf-reports",
        ok: unresolved == 0,
        detail: format!(
            "pruned {} old perf report(s), kept newest {}",
            stale_count - unresolved,
            PERF_REPORT_RETENTION
        ),
        hint: Some("some perf reports could not be removed".to_owned()),
        records,
    }
}

pub(super) fn stale_opened_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("stale-opened", "not in a repo; skipped"),
        Err(_) => return Check::ok("stale-opened", "not in a repo; skipped"),
    };
    let (store, state) = match pending_state(&context) {
        Ok(value) => value,
        Err(error) => return error_check("stale-opened", error),
    };
    let mut duplicates = Vec::new();
    let mut seen = BTreeSet::new();
    for (cl_name, changelist) in &state.changelists {
        for file in &changelist.files {
            let key = format!(
                "{cl_name}:{}",
                normalize_workspace_path(&file.workspace_path)
            );
            if !seen.insert(key) {
                duplicates.push((cl_name.clone(), file.workspace_path.clone()));
            }
        }
    }
    if duplicates.is_empty() {
        return Check::ok("stale-opened", "no safe stale opened metadata found");
    }
    if fix {
        let result = store.with_pending_lock(&timestamp(), |state| {
            for changelist in state.changelists.values_mut() {
                let mut seen = BTreeSet::new();
                changelist
                    .files
                    .retain(|file| seen.insert(normalize_workspace_path(&file.workspace_path)));
            }
            Ok(())
        });
        if let Err(error) = result {
            return error_check("stale-opened", error);
        }
        return Check {
            name: "stale-opened",
            ok: true,
            detail: format!(
                "removed {} duplicate stale opened record(s)",
                duplicates.len()
            ),
            hint: None,
            records: duplicates
                .iter()
                .map(|(_, path)| {
                    fixed_record(
                        "stale-opened",
                        Some("stale-opened"),
                        "removed duplicate stale opened metadata",
                        "removed",
                        Some(Path::new(path)),
                        "removed",
                    )
                })
                .collect(),
        };
    }
    Check {
        name: "stale-opened",
        ok: false,
        detail: format!("{} safe stale opened record(s)", duplicates.len()),
        hint: Some("run `sd doctor fix` to remove safe stale pending metadata".to_owned()),
        records: duplicates
            .iter()
            .map(|(_, path)| {
                record(
                    "issue",
                    "stale-opened",
                    false,
                    Some("stale-opened"),
                    "duplicate opened metadata is stale",
                    "run sd doctor fix",
                    Some(Path::new(path)),
                )
            })
            .collect(),
    }
}

pub(super) fn sidecar_opened_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("sidecar-opened", "not a soda workspace; skipped"),
        Err(_) => return Check::ok("sidecar-opened", "not in a repo; skipped"),
    };
    let (store, state) = match pending_state(&context) {
        Ok(value) => value,
        Err(error) => return error_check("sidecar-opened", error),
    };
    let count = state
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .filter(|file| {
            repo_rel(repo_root, &file.workspace_path)
                .is_some_and(|path| path == ".sd" || path.starts_with(".sd/"))
        })
        .count();
    if count == 0 {
        return Check::ok("sidecar-opened", "no soda-owned pending records");
    }
    if fix {
        if let Err(error) = store.with_pending_lock(&timestamp(), |state| {
            for changelist in state.changelists.values_mut() {
                changelist.files.retain(|file| {
                    !repo_rel(repo_root, &file.workspace_path)
                        .is_some_and(|path| path == ".sd" || path.starts_with(".sd/"))
                });
            }
            Ok(())
        }) {
            return error_check("sidecar-opened", error);
        }
        return Check {
            name: "sidecar-opened",
            ok: true,
            detail: format!("dropped {count} soda-owned pending record(s)"),
            hint: None,
            records: vec![fixed_record(
                "sidecar-opened",
                Some("sidecar-opened"),
                &format!("dropped {count} soda-owned pending record(s) under .sd/"),
                "removed",
                Some(context.workspace.root()),
                "removed",
            )],
        };
    }
    Check::issue(
        "sidecar-opened",
        format!("{count} soda-owned pending record(s)"),
        "run `sd doctor fix` to drop soda-owned pending records",
        CheckRecord::new(
            "issue",
            "sidecar-opened",
            false,
            Some("sidecar-opened"),
            &format!("{count} soda-owned pending record(s) under .sd/"),
            "run `sd doctor fix`",
            Some(context.workspace.root()),
        ),
    )
}

pub(super) fn missing_workspace_opened_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("missing-workspace-opened", "not a soda workspace; skipped"),
        Err(_) => return Check::ok("missing-workspace-opened", "not in a repo; skipped"),
    };
    let (store, state) = match pending_state(&context) {
        Ok(value) => value,
        Err(error) => return error_check("missing-workspace-opened", error),
    };
    let audit = match workspace_repair::audit_missing_workspace_opened(&state, &context.repository)
    {
        Ok(audit) => audit,
        Err(error) => return error_check("missing-workspace-opened", error),
    };
    if audit.records.is_empty() {
        return Check::ok(
            "missing-workspace-opened",
            "no missing workspace opened files",
        );
    }
    if fix {
        match store.repair_missing_workspace_opened(&context.repository, &timestamp()) {
            Ok(repair) => {
                let mut records = Vec::new();
                for item in repair.dropped.iter().chain(repair.restored.iter()) {
                    records.push(fixed_record(
                        "missing-workspace-opened",
                        Some("missing-workspace-opened"),
                        &format!(
                            "{} in change {} was repaired",
                            item.depot_path, item.cl_name
                        ),
                        if item.heal == workspace_repair::MissingWorkspaceHeal::RestoreHead {
                            "restored-from-head"
                        } else {
                            "removed"
                        },
                        Some(Path::new(&item.repo_rel)),
                        if item.heal == workspace_repair::MissingWorkspaceHeal::RestoreHead {
                            "restored"
                        } else {
                            "removed"
                        },
                    ));
                }
                for item in &repair.retained {
                    records.push(record(
                        "issue",
                        "missing-workspace-opened",
                        false,
                        Some("missing-workspace-opened"),
                        &format!("{} could not be repaired", item.depot_path),
                        "manual action required",
                        Some(Path::new(&item.repo_rel)),
                    ));
                }
                Check {
                    name: "missing-workspace-opened",
                    ok: repair.retained.is_empty(),
                    detail: format!(
                        "dropped {}, restored {}, retained {} missing workspace opened file(s)",
                        repair.dropped.len(),
                        repair.restored.len(),
                        repair.retained.len()
                    ),
                    hint: Some("restore or revert retained missing edits manually".to_owned()),
                    records,
                }
            }
            Err(error) => error_check("missing-workspace-opened", error),
        }
    } else {
        let records = audit
            .records
            .iter()
            .map(|item| {
                record(
                    "issue",
                    "missing-workspace-opened",
                    false,
                    Some("missing-workspace-opened"),
                    &format!(
                        "{} in change {} is opened for {} but missing from the workspace",
                        item.depot_path, item.cl_name, item.action
                    ),
                    "run sd doctor fix",
                    Some(Path::new(&item.repo_rel)),
                )
            })
            .collect::<Vec<_>>();
        Check {
            name: "missing-workspace-opened",
            ok: false,
            detail: format!(
                "{} opened file(s) missing from workspace",
                audit.records.len()
            ),
            hint: Some("run `sd doctor fix` to repair missing workspace opened files".to_owned()),
            records,
        }
    }
}

pub(super) fn index_stat_cache_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("index-stat-cache", "not in a repo; skipped"),
    };
    let paths = match context.repository.missing_index_stat_paths() {
        Ok(paths) => paths,
        Err(error) => return error_check("index-stat-cache", error),
    };
    if paths.is_empty() {
        return Check::ok("index-stat-cache", "index stat metadata is present");
    }
    let dirty = match context.repository.raw_worktree_status() {
        Ok(entries) => entries
            .into_iter()
            .filter(|entry| !entry.worktree.is_empty() || entry.conflicted)
            .map(|entry| entry.path)
            .collect::<BTreeSet<_>>(),
        Err(_) => BTreeSet::new(),
    };
    let actionable = paths
        .iter()
        .filter(|path| !dirty.contains(*path))
        .cloned()
        .collect::<Vec<_>>();
    if actionable.is_empty() {
        return Check::ok(
            "index-stat-cache",
            format!(
                "{} missing stat cache entries retained for verified dirty worktree paths",
                paths.len()
            ),
        );
    }
    if !fix {
        return Check::issue(
            "index-stat-cache",
            format!(
                "{} index entries have no stat cache; status must verify their contents",
                actionable.len()
            ),
            "run sd doctor fix",
            CheckRecord::new(
                "issue",
                "index-stat-cache",
                false,
                Some("missing-stat-cache"),
                &format!(
                    "{} index entries have no stat cache; content checks deferred until repair",
                    actionable.len()
                ),
                "run sd doctor fix",
                None,
            ),
        );
    }
    crate::progress::phase("Verifying file contents to rebuild Git index metadata");
    match context.repository.refresh_index_stat_cache() {
        Ok((refreshed, dirty)) => Check {
            name: "index-stat-cache",
            ok: true,
            detail: "verified index stat metadata".to_owned(),
            hint: None,
            records: vec![fixed_record(
                "index-stat-cache",
                Some("missing-stat-cache"),
                &format!("refreshed {refreshed} index stat entries; preserved {dirty} paths with worktree changes"),
                "refreshed",
                None,
                "refreshed",
            )],
        },
        Err(error) => error_check("index-stat-cache", error),
    }
}

pub(super) fn phantom_dirty_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("phantom-dirty", "not in a repo; skipped"),
    };
    let paths = match reconcile::phantom_dirty_paths(&context.repository) {
        Ok(paths) => paths,
        Err(error) => return error_check("phantom-dirty", error),
    };
    if paths.is_empty() {
        return Check::ok("phantom-dirty", "no phantom-dirty working-tree paths found");
    }
    if !fix {
        return Check {
            name: "phantom-dirty",
            ok: false,
            detail: format!("{} phantom-dirty working-tree path(s)", paths.len()),
            hint: Some("run `sd doctor fix` to refresh their index stat data".to_owned()),
            records: paths
                .iter()
                .map(|path| {
                    record(
                        "issue",
                        "phantom-dirty",
                        false,
                        Some("phantom-dirty"),
                        "git reports this path modified but it is byte-identical to HEAD after filters",
                        "run sd doctor fix",
                        Some(Path::new(path)),
                    )
                })
                .collect(),
        };
    }
    let Some(head) = context.repository.info().head.as_deref() else {
        return error_check("phantom-dirty", "cannot repair phantom paths without HEAD");
    };
    let Ok(head) = Oid::from_str(head) else {
        return error_check("phantom-dirty", "repository HEAD is not a valid commit id");
    };
    let mut records = Vec::new();
    let mut unresolved = 0;
    for path in paths {
        match context
            .repository
            .refresh_phantom_path(head, Path::new(&path))
        {
            Ok(()) => records.push(fixed_record(
                "phantom-dirty",
                Some("phantom-dirty"),
                "refreshed phantom index stat data and verified clean working-tree status",
                "restored",
                Some(Path::new(&path)),
                "restored",
            )),
            Err(error) => {
                unresolved += 1;
                records.push(record(
                    "issue",
                    "phantom-dirty",
                    false,
                    Some("phantom-dirty"),
                    &error.to_string(),
                    "manual action required",
                    Some(Path::new(&path)),
                ));
            }
        }
    }
    Check {
        name: "phantom-dirty",
        ok: unresolved == 0,
        detail: format!(
            "restored {} phantom-dirty path(s)",
            records.len() - unresolved
        ),
        hint: Some("manual action is required for paths that could not be restored".to_owned()),
        records,
    }
}

pub(super) fn case_collision_check(repo_root: &Path, _fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("case-collision", "not in a repo; skipped"),
    };
    let entries = match context.repository.list_index_entries() {
        Ok(entries) => entries,
        Err(_) => return Check::ok("case-collision", "no readable git index; skipped"),
    };
    let mut variants: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in entries {
        variants
            .entry(entry.path.to_lowercase())
            .or_default()
            .push(entry.path);
    }
    let collisions = variants
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .collect::<Vec<_>>();
    if collisions.is_empty() {
        return Check::ok(
            "case-collision",
            "no case-only path collisions in the index",
        );
    }
    let records = collisions
        .iter()
        .map(|(_, paths)| {
            record(
                "issue",
                "case-collision",
                false,
                Some("case-collision"),
                &format!(
                    "the index tracks case-only siblings {}",
                    paths.join(" and ")
                ),
                "resolve with `sd revert <path> -f`",
                Some(Path::new(&paths[0])),
            )
        })
        .collect::<Vec<_>>();
    Check {
        name: "case-collision",
        ok: false,
        detail: format!(
            "{} case-only path collision(s) in the index",
            collisions.len()
        ),
        hint: Some("resolve each collision with `sd revert <path> -f`".to_owned()),
        records,
    }
}

pub(super) fn git_reference_locks_check(repo_root: &Path, fix: bool) -> Vec<Check> {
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

fn reference_lock_anchor<'a>(
    git_dir: &'a Path,
    common_git_dir: &'a Path,
    reference: &str,
) -> (&'a Path, PathBuf) {
    let leaf = PathBuf::from(format!("{reference}.lock"));
    if reference != "HEAD" {
        return (common_git_dir, leaf);
    }
    let git_components: PathBuf = git_dir.components().collect();
    let common_components: PathBuf = common_git_dir.components().collect();
    if let Some(relative_git_dir) = git_components
        .strip_prefix(&common_components)
        .ok()
        .filter(|relative| !relative.as_os_str().is_empty())
    {
        return (common_git_dir, relative_git_dir.join(leaf));
    }
    (git_dir, leaf)
}

fn git_reference_lock_check(
    repo_root: &Path,
    context: &RepoContext,
    reference: &str,
    fix: bool,
) -> Option<Check> {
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
    let snapshot = match crate::locks::reference_lock_snapshot(anchor_dir, &relative_lock) {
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
                &format!("reference lock belongs to a live Soda owner ({})", owner.format_summary(crate::locks::current_unix_millis())),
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
        crate::locks::GitLockOwnership::SodaDead(_) | crate::locks::GitLockOwnership::Foreign => {}
    }
    let stale_after =
        match ConfigResolver::from_platform(Some(repo_root.to_path_buf()), BTreeMap::new())
            .and_then(|resolver| resolver.resolve(ConfigKey::DoctorIndexLockStaleHours))
        {
            Ok(Some(resolved)) => match parse_index_lock_stale_age(&resolved.value) {
                Ok(age) => age,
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
        return issue(
            "reference lock exceeds doctor.indexLockStaleHours; owner verification is required before recovery",
            "run `sd doctor fix` to verify that no live owner holds this stale reference lock and recover it safely",
        );
    }
    match crate::locks::reclaim_stale_reference_lock(
        anchor_dir,
        &relative_lock,
        &file_id,
        modified,
        stale_after,
    ) {
        Ok(true) => Some(Check {
            name: "git-reference-lock",
            ok: true,
            detail: format!("removed stale reference lock for {reference} after exclusive owner verification"),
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

pub(super) fn git_index_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("git-index", "not in a repo; skipped"),
    };
    let index_path = context.repository.info().git_dir.join("index");
    let lock_path = context.repository.info().git_dir.join("index.lock");
    let mut preceding = None;
    if let Some(check) = git_index_lock_check(repo_root, &lock_path, fix) {
        if !check.ok {
            return check;
        }
        preceding = Some(check);
    }
    if !index_path.exists() {
        return merge_git_index_check(preceding, Check::ok("git-index", "no git index; skipped"));
    }

    fn git_index_lock_check(repo_root: &Path, lock_path: &Path, fix: bool) -> Option<Check> {
        let metadata = match fs::symlink_metadata(lock_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => return Some(error_check("git-index", error)),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Some(Check::issue(
                "git-index",
                "git index lock is not a regular file",
                "inspect the unsupported index lock entry manually",
                CheckRecord::new(
                    "issue",
                    "git-index-lock",
                    false,
                    Some("unsupported-index-lock"),
                    "the Git index lock is not a non-redirected regular file",
                    "inspect and remove only after proving no Git writer owns it",
                    Some(lock_path),
                ),
            ));
        }
        let now_ms = crate::locks::current_unix_millis();
        match crate::locks::classify_git_lock_owner(lock_path) {
            crate::locks::GitLockOwnership::SodaLive(owner) => {
                let summary = owner.format_summary(now_ms);
                return Some(Check::issue(
                    "git-index",
                    "git index is locked by a live Soda process",
                    "wait for or stop the live Soda process; do not remove an active index lock",
                    CheckRecord::new(
                        "issue",
                        "git-index-lock",
                        false,
                        Some("live-soda-index-lock"),
                        &format!("the git index is locked by a live Soda process ({summary})"),
                        "wait for or stop the live Soda process; do not remove an active index lock",
                        Some(lock_path),
                    ),
                ));
            }
            crate::locks::GitLockOwnership::HostMismatch(owner) => {
                let summary = owner.format_summary(now_ms);
                return Some(Check::issue(
                    "git-index",
                    "git index lock belongs to another host",
                    "inspect the lock on the owning host before removing it",
                    CheckRecord::new(
                        "issue",
                        "git-index-lock",
                        false,
                        Some("host-mismatch-index-lock"),
                        &format!(
                            "the git index lock belongs to another host ({summary}); refusing automatic removal"
                        ),
                        "inspect the lock on the owning host before removing it",
                        Some(lock_path),
                    ),
                ));
            }
            crate::locks::GitLockOwnership::SodaDead(owner) => {
                let summary = owner.format_summary(now_ms);
                if !fix {
                    return Some(Check::issue(
                        "git-index",
                        "git index lock belongs to a dead Soda process",
                        "run `sd doctor fix` to reclaim the dead Soda index lock",
                        CheckRecord::new(
                            "issue",
                            "git-index-lock",
                            false,
                            Some("dead-soda-index-lock"),
                            &format!(
                                "the git index lock belongs to a dead Soda process ({summary})"
                            ),
                            "run `sd doctor fix`",
                            Some(lock_path),
                        ),
                    ));
                }
                return match crate::locks::reclaim_dead_soda_git_lock(lock_path) {
                    Ok(Some(_)) => Some(Check {
                        name: "git-index",
                        ok: true,
                        detail: format!("removed dead Soda git index lock ({summary})"),
                        hint: None,
                        records: vec![fixed_record(
                            "git-index-lock",
                            Some("dead-soda-index-lock"),
                            &format!("removed dead Soda git index lock ({summary})"),
                            "removed",
                            Some(lock_path),
                            "removed",
                        )],
                    }),
                    Ok(None) if !lock_path.exists() => Some(Check::ok(
                        "git-index",
                        "dead Soda git index lock disappeared during repair; preserved replacement state",
                    )),
                    Ok(None) => Some(Check::issue(
                        "git-index",
                        "git index lock changed during inspection",
                        "leave the replacement lock intact and rerun doctor",
                        CheckRecord::new(
                            "issue",
                            "git-index-lock",
                            false,
                            Some("changed-index-lock"),
                            "the git index lock changed after dead-owner inspection",
                            "leave the replacement lock intact and rerun `sd doctor`",
                            Some(lock_path),
                        ),
                    )),
                    Err(error) => Some(error_check("git-index", error)),
                };
            }
            crate::locks::GitLockOwnership::Foreign => {}
        }
        let resolver =
            match ConfigResolver::from_platform(Some(repo_root.to_path_buf()), BTreeMap::new()) {
                Ok(resolver) => resolver,
                Err(error) => return Some(error_check("git-index", error)),
            };
        let resolved = match resolver.resolve(ConfigKey::DoctorIndexLockStaleHours) {
            Ok(Some(resolved)) => resolved,
            Ok(None) => {
                return Some(error_check(
                    "git-index",
                    "doctor.indexLockStaleHours has no effective value",
                ))
            }
            Err(error) => return Some(error_check("git-index", error)),
        };
        let stale_after = match parse_index_lock_stale_age(&resolved.value) {
            Ok(value) => value,
            Err(error) => return Some(error_check("git-index", error)),
        };
        let modified = match metadata.modified() {
            Ok(modified) => modified,
            Err(error) => return Some(error_check("git-index", error)),
        };
        let stale = lock_is_stale(modified, stale_after);
        if !stale {
            return Some(Check::issue(
                "git-index",
                "git index is locked by a recent writer",
                "wait for or stop the other Git writer; do not remove valid index state",
                CheckRecord::new(
                    "issue",
                    "git-index",
                    false,
                    Some("inspection-error"),
                    &format!(
                        "the git index is locked by a writer newer than doctor.indexLockStaleHours={}",
                        resolved.value
                    ),
                    "wait for or stop the other Git writer; do not remove valid index state",
                    Some(lock_path),
                ),
            ));
        }
        if !fix {
            return Some(Check::issue(
                "git-index",
                "git index lock is stale by configured age",
                "run `sd doctor fix` to recheck and remove the stale index lock",
                CheckRecord::new(
                    "issue",
                    "git-index-lock",
                    false,
                    Some("stale-index-lock"),
                    &format!(
                        "the git index lock is at least doctor.indexLockStaleHours={} old",
                        resolved.value
                    ),
                    "run `sd doctor fix`",
                    Some(lock_path),
                ),
            ));
        }
        let unchanged = match fs::symlink_metadata(lock_path) {
            Ok(current) => {
                current.is_file()
                    && !current.file_type().is_symlink()
                    && current.len() == metadata.len()
                    && current.modified().is_ok_and(|value| value == modified)
                    && lock_is_stale(modified, stale_after)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Some(error_check("git-index", error)),
        };
        if !unchanged {
            return Some(Check::issue(
                "git-index",
                "git index lock changed during inspection",
                "leave the replacement lock intact and rerun doctor",
                CheckRecord::new(
                    "issue",
                    "git-index-lock",
                    false,
                    Some("changed-index-lock"),
                    "the git index lock changed after stale-age inspection",
                    "leave the replacement lock intact and rerun `sd doctor`",
                    Some(lock_path),
                ),
            ));
        }
        match fs::remove_file(lock_path) {
            Ok(()) => {
                crate::locks::remove_git_lock_owner(lock_path);
                Some(Check {
                    name: "git-index",
                    ok: true,
                    detail: format!(
                        "removed stale git index lock at doctor.indexLockStaleHours={}",
                        resolved.value
                    ),
                    hint: None,
                    records: vec![fixed_record(
                        "git-index-lock",
                        Some("stale-index-lock"),
                        &format!(
                            "removed stale git index lock after doctor.indexLockStaleHours={}",
                            resolved.value
                        ),
                        "removed",
                        Some(lock_path),
                        "removed",
                    )],
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Check::ok(
                "git-index",
                "stale git index lock disappeared during repair; preserved replacement state",
            )),
            Err(error) => Some(error_check("git-index", error)),
        }
    }

    fn lock_is_stale(modified: SystemTime, stale_after: Duration) -> bool {
        SystemTime::now()
            .duration_since(modified)
            .is_ok_and(|age| age >= stale_after)
    }
    let unreadable = match context.repository.list_index_entries() {
        Ok(_) => {
            let staged_paths = match context.repository.staged_index_paths() {
                Ok(paths) if paths.is_empty() => {
                    return merge_git_index_check(
                        preceding,
                        Check::ok("git-index", "git index is readable"),
                    );
                }
                Ok(paths) => paths,
                Err(error) => return error_check("git-index-staged", error),
            };
            let issues = match context.repository.staged_index_issues() {
                Ok(issues) => issues,
                Err(error) => return error_check("git-index-staged", error),
            };
            if issues.is_empty() {
                return Check::ok("git-index", "git index is readable");
            }
            if fix {
                let backup_path = match context.repository.unstage_index_paths(&staged_paths) {
                    Ok(path) => path,
                    Err(error) => return error_check("git-index-staged", error),
                };
                let remaining = match context.repository.staged_index_paths() {
                    Ok(paths) => paths,
                    Err(error) => {
                        return error_check(
                            "git-index-staged",
                            format!("{error}; original index backup: {}", backup_path.display()),
                        )
                    }
                };
                if !remaining.is_empty() {
                    return error_check(
                        "git-index-staged",
                        format!(
                            "index unstaging left staged paths: {}; original index backup: {}",
                            remaining.join(", "),
                            backup_path.display()
                        ),
                    );
                }
                return merge_git_index_check(
                    preceding,
                    Check {
                    name: "git-index-staged",
                    ok: true,
                    detail: format!(
                        "unstaged {} path(s); original index saved at {}",
                        issues.len(),
                        backup_path.display()
                    ),
                    hint: None,
                    records: issues
                        .into_iter()
                        .map(|(path, issue)| {
                            let mut repair = fixed_record(
                                "git-index-staged",
                                Some(issue),
                                &format!(
                                    "unstaged index content without changing worktree files; original index saved at {}",
                                    backup_path.display()
                                ),
                                "unstaged",
                                Some(&repo_root.join(&path)),
                                "unstaged",
                            );
                            if let Some(object) = repair.as_object_mut() {
                                object.insert(
                                    "backupPath".to_owned(),
                                    Value::String(backup_path.to_string_lossy().into_owned()),
                                );
                            }
                            repair
                        })
                        .collect(),
                    },
                );
            }
            return Check {
                name: "git-index-staged",
                ok: false,
                detail: format!(
                    "{} path(s) have staged or conflicted index content",
                    issues.len()
                ),
                hint: None,
                records: issues
                    .into_iter()
                    .map(|(path, issue)| {
                        record(
                            "issue",
                            "git-index-staged",
                            false,
                            Some(issue),
                            &crate::git_engine::staged_index_detail(&path, issue),
                            "run `sd doctor fix` to back up and unstage this index path without changing worktree files",
                            Some(&repo_root.join(&path)),
                        )
                    })
                    .collect(),
            };
        }
        Err(crate::git_engine::GitRepositoryError::NonUtf8Path) => {
            return Check::issue(
                "git-index",
                "git index contains a valid non-UTF-8 path",
                "inspect staged content and repair it explicitly; sd doctor fix does not rebuild this index",
                CheckRecord::new(
                    "issue",
                    "git-index",
                    false,
                    Some("git-index-non-utf8"),
                    "the git index is readable but contains a non-UTF-8 path",
                    "sd doctor fix preserves valid non-UTF-8 index content",
                    Some(&index_path),
                ),
            );
        }
        Err(_) => true,
    };
    if !unreadable {
        return Check::ok("git-index", "git index is readable");
    }
    if !fix {
        return Check::issue(
            "git-index",
            "git index is unreadable",
            "run `sd doctor fix` to rebuild the git index from HEAD",
            CheckRecord::new(
                "issue",
                "git-index",
                false,
                Some("git-index-unreadable"),
                "the git index is unreadable",
                "run `sd doctor fix`",
                Some(&index_path),
            ),
        );
    }
    match context.repository.rebuild_corrupt_index_from_head() {
        Ok(()) => merge_git_index_check(
            preceding,
            Check {
                name: "git-index",
                ok: true,
                detail: "rebuilt the git index from HEAD".to_owned(),
                hint: None,
                records: vec![fixed_record(
                    "git-index",
                    Some("git-index-unreadable"),
                    "rebuilt the git index from HEAD without changing the worktree",
                    "rebuilt",
                    Some(&index_path),
                    "rebuilt",
                )],
            },
        ),
        Err(error) => error_check("git-index", error),
    }
}

pub(super) fn merge_git_index_check(prefix: Option<Check>, mut current: Check) -> Check {
    let Some(mut prefix) = prefix else {
        return current;
    };
    current.detail = format!("{}; {}", prefix.detail, current.detail);
    prefix.records.append(&mut current.records);
    current.records = prefix.records;
    current
}

pub(super) fn ignored_opened_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("ignored-opened", "not a soda workspace; skipped"),
        Err(_) => return Check::ok("ignored-opened", "not in a repo; skipped"),
    };
    let (store, state) = match pending_state(&context) {
        Ok(value) => value,
        Err(error) => return error_check("ignored-opened", error),
    };
    let mut found = BTreeSet::new();
    for file in state
        .changelists
        .values()
        .flat_map(|changelist| &changelist.files)
    {
        if file.auto != Some(true) {
            continue;
        }
        let Some(relative) = repo_rel(repo_root, &file.workspace_path) else {
            continue;
        };
        match is_ignored_path(repo_root, &relative) {
            Ok(true) => {
                found.insert(relative);
            }
            Ok(false) => {}
            Err(error) => return error_check("ignored-opened", error),
        }
    }
    if found.is_empty() {
        return Check::ok("ignored-opened", "no auto-opened ignored paths");
    }
    if fix {
        if let Err(error) = store.with_pending_lock(&timestamp(), |state| {
            for changelist in state.changelists.values_mut() {
                changelist.files.retain(|file| {
                    repo_rel(repo_root, &file.workspace_path).is_none_or(|relative| {
                        !found.contains(&relative) || file.auto != Some(true)
                    })
                });
            }
            Ok(())
        }) {
            return error_check("ignored-opened", error);
        }
        return Check {
            name: "ignored-opened",
            ok: true,
            detail: format!("dropped {} auto-opened ignored path(s)", found.len()),
            hint: None,
            records: vec![fixed_record(
                "ignored-opened",
                Some("ignored-opened"),
                &format!("dropped {} auto-opened ignored path(s)", found.len()),
                "removed",
                Some(context.workspace.root()),
                "removed",
            )],
        };
    }
    Check {
        name: "ignored-opened",
        ok: false,
        detail: format!("{} auto-opened ignored path(s)", found.len()),
        hint: Some("run `sd doctor fix` to drop auto-opened ignored paths".to_owned()),
        records: found
            .iter()
            .map(|path| {
                record(
                    "issue",
                    "ignored-opened",
                    false,
                    Some("ignored-opened"),
                    &format!("auto-opened ignored path {path}"),
                    "run `sd doctor fix`",
                    Some(Path::new(path)),
                )
            })
            .collect(),
    }
}

pub(super) fn is_ignored_path(repo_root: &Path, relative: &str) -> Result<bool, String> {
    let repository = crate::git_engine::discover_native_repository(repo_root)
        .map_err(|error| error.to_string())?;
    let index = repository.index().map_err(|error| error.to_string())?;
    if index.get_path(Path::new(relative), 0).is_some() {
        return Ok(false);
    }
    repository
        .status_should_ignore(Path::new(relative))
        .map_err(|error| error.to_string())
}

pub(super) fn git_interlock_check(
    repo_root: &Path,
    fix: bool,
    baseline: Option<&Path>,
    backup: Option<&Path>,
) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => {
            return empty_managed_hooks_check(repo_root, fix)
                .unwrap_or_else(|| Check::ok("git-interlock", "not in a repo; skipped"));
        }
        Err(_) => return Check::ok("git-interlock", "not in a repo; skipped"),
    };
    let legacy = match interlock::inspect_legacy_interlock_for_doctor(repo_root) {
        Ok(legacy) => legacy,
        Err(error) => return error_check("git-interlock", error),
    };
    let mut legacy_actions = Vec::new();
    if legacy.has_legacy() {
        if !fix {
            let mut details = Vec::new();
            if legacy.legacy_disabled_marker {
                details.push("legacy .disabled marker");
            }
            if legacy.legacy_provenance {
                details.push("legacy git-hooks-meta.json provenance");
            }
            if legacy.legacy_hooks_dir.is_some() {
                details.push("provenance-less legacy git-hooks directory");
            }
            let detail = format!(
                "legacy Git interlock state detected ({})",
                details.join(", ")
            );
            return Check {
                name: "git-interlock",
                ok: false,
                detail: detail.clone(),
                hint: Some("run `sd doctor fix` to migrate legacy Git interlock state".to_owned()),
                records: vec![record(
                    "issue",
                    "git-interlock",
                    false,
                    Some("legacy-git-interlock"),
                    &detail,
                    "run `sd doctor fix` to migrate legacy Git interlock state",
                    Some(&context.workspace.git_interlock_hooks_dir()),
                )],
            };
        }
        match interlock::migrate_legacy_interlock_for_doctor(repo_root) {
            Ok(actions) => legacy_actions = actions,
            Err(error) => return error_check("git-interlock", error),
        }
    }
    let relocated = if fix {
        match interlock::relocate_git_interlock(repo_root) {
            Ok(relocated) => relocated,
            Err(error) => return error_check("git-interlock", error),
        }
    } else {
        false
    };
    let diagnosis = match crate::hook_recovery::diagnose(repo_root) {
        Ok(diagnosis) => diagnosis,
        Err(error) => return error_check("git-interlock", error),
    };
    if let Some(issue) = diagnosis.issue.as_ref() {
        if fix {
            if let (Some(baseline), Some(backup)) = (baseline, backup) {
                return recover_git_interlock_with_fresh_baseline(
                    repo_root,
                    &context.workspace,
                    baseline,
                    backup,
                );
            }
        }
        if let Some(check) = empty_managed_hooks_check(repo_root, fix) {
            return check;
        }
        let mut issue_record = record(
            "issue",
            "git-interlock",
            false,
            Some("git-interlock"),
            issue,
            "restore the original provenance, or run `sd doctor fix -p <baseline> -o <external-backup>` to capture an explicit new baseline",
            Some(&context.workspace.git_interlock_hooks_dir()),
        );
        let worktrees = match serde_json::to_value(&diagnosis.worktrees) {
            Ok(worktrees) => worktrees,
            Err(error) => return error_check("git-interlock", error),
        };
        let Some(object) = issue_record.as_object_mut() else {
            return error_check("git-interlock", "doctor issue record is not an object");
        };
        object.insert("worktrees".to_owned(), worktrees);
        return Check {
            name: "git-interlock",
            ok: false,
            detail: issue.to_owned(),
            hint: Some(
                "restore the original provenance, or provide an explicit baseline and external backup"
                    .to_owned(),
            ),
            records: vec![issue_record],
        };
    }
    let inspection = match interlock::inspect_git_interlock(repo_root) {
        Ok(inspection) => inspection,
        Err(error) => return error_check("git-interlock", error),
    };
    if inspection.is_managed && inspection.developer_disabled {
        let detail = inspection.developer_disabled_reason.map_or_else(
            || "managed git interlock is explicitly developer-disabled".to_owned(),
            |reason| format!("managed git interlock is explicitly developer-disabled: {reason}"),
        );
        if !legacy_actions.is_empty() {
            let summary = legacy_actions.join("; ");
            return Check {
                name: "git-interlock",
                ok: true,
                detail: format!("{summary}; {detail}"),
                hint: None,
                records: vec![fixed_record(
                    "git-interlock",
                    Some("legacy-git-interlock"),
                    &summary,
                    "migrated",
                    Some(&context.workspace.git_interlock_hooks_dir()),
                    "migrated",
                )],
            };
        }
        return Check::ok("git-interlock", detail);
    }
    if inspection.healthy {
        if relocated || !legacy_actions.is_empty() {
            let mut summary_parts = legacy_actions;
            if relocated {
                summary_parts.push("relocated managed git interlock hooks".to_owned());
            }
            let summary = summary_parts.join("; ");
            return Check {
                name: "git-interlock",
                ok: true,
                detail: summary.clone(),
                hint: None,
                records: vec![fixed_record(
                    "git-interlock",
                    Some("git-interlock"),
                    &summary,
                    "repaired",
                    Some(&context.workspace.git_interlock_hooks_dir()),
                    "repaired",
                )],
            };
        }
        return Check::ok("git-interlock", "git interlock hooks are healthy");
    }
    if fix {
        if let (Some(baseline), Some(backup)) = (baseline, backup) {
            return recover_git_interlock_with_fresh_baseline(
                repo_root,
                &context.workspace,
                baseline,
                backup,
            );
        }
    }
    if matches!(
        fs::symlink_metadata(context.workspace.git_interlock_meta_path()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    ) {
        let external_or_included = match interlock::has_external_or_included_hooks_path(repo_root) {
            Ok(found) => found,
            Err(error) => return error_check("git-interlock", error),
        };
        if external_or_included
            || inspection.status == interlock::GitInterlockStatus::UserOwnedHooksPath
        {
            let action = "restore the original provenance, or run `sd doctor fix -p <baseline> -o <external-backup>` to capture an explicit new baseline";
            let detail = format!("core.hooksPath points to a custom or included hooks path without Git interlock provenance; {action}");
            return interlock_issue_check(&detail, action, action, &inspection.hooks_dir);
        }
    }
    if fix && !inspection.developer_disabled {
        return match interlock::install_git_interlock(repo_root) {
            Ok(repaired) if repaired.healthy => Check {
                name: "git-interlock",
                ok: true,
                detail: "git interlock hooks restored".to_owned(),
                hint: None,
                records: vec![fixed_record(
                    "git-interlock",
                    Some("git-interlock"),
                    "restored managed git interlock hooks",
                    "repaired",
                    Some(&context.workspace.git_interlock_hooks_dir()),
                    "repaired",
                )],
            },
            Ok(repaired) => error_check(
                "git-interlock",
                format!(
                    "git interlock repair could not be applied: {:?}",
                    repaired.status
                ),
            ),
            Err(error) => error_check("git-interlock", error),
        };
    }
    interlock_issue_check(
        "managed git interlock hooks are missing or stale",
        "run `sd doctor fix` to recreate the managed git interlock hooks",
        if inspection.developer_disabled {
            "re-enable the developer-disabled hooks manually"
        } else {
            "run `sd doctor fix`"
        },
        &inspection.hooks_dir,
    )
}

pub(super) fn recover_git_interlock_with_fresh_baseline(
    repo_root: &Path,
    workspace: &WorkspacePaths,
    baseline: &Path,
    backup: &Path,
) -> Check {
    let receipt = match crate::hook_recovery::recover(repo_root, baseline, backup) {
        Ok(receipt) => receipt,
        Err(error) => return error_check("git-interlock", error),
    };
    let worktrees = match serde_json::to_value(&receipt.worktrees) {
        Ok(worktrees) => worktrees,
        Err(error) => return error_check("git-interlock", error),
    };
    let mut repaired = fixed_record(
        "git-interlock",
        Some("git-interlock"),
        "recovered managed git interlock hooks with a verified fresh baseline",
        "repaired",
        Some(&workspace.git_interlock_hooks_dir()),
        "repaired",
    );
    let Some(object) = repaired.as_object_mut() else {
        return error_check("git-interlock", "doctor fix record is not an object");
    };
    object.insert(
        "baseline".to_owned(),
        Value::String(receipt.baseline.to_string_lossy().into_owned()),
    );
    object.insert(
        "backup".to_owned(),
        Value::String(receipt.backup.to_string_lossy().into_owned()),
    );
    object.insert("protected".to_owned(), Value::Bool(true));
    object.insert("verified".to_owned(), Value::Bool(true));
    object.insert("worktrees".to_owned(), worktrees);
    Check {
        name: "git-interlock",
        ok: true,
        detail: "git interlock hooks recovered from the explicit fresh baseline".to_owned(),
        hint: None,
        records: vec![repaired],
    }
}

fn interlock_issue_check(detail: &str, hint: &str, action: &str, path: &Path) -> Check {
    Check::issue(
        "git-interlock",
        detail,
        hint,
        CheckRecord::new(
            "issue",
            "git-interlock",
            false,
            Some("git-interlock"),
            detail,
            action,
            Some(path),
        ),
    )
}

fn empty_managed_hooks_check(repo_root: &Path, fix: bool) -> Option<Check> {
    let plan = match interlock::inspect_empty_managed_hooks(repo_root) {
        Ok(Some(plan)) => plan,
        Ok(None) => return None,
        Err(error) => return Some(error_check("git-interlock", error)),
    };
    if !fix {
        let (detail, hint, action) = if plan.workspace_present {
            (
                format!(
                    "empty managed git interlock directory without provenance at {}",
                    plan.hooks_dir.display()
                ),
                "run `sd doctor fix` to rebuild managed git interlock hooks using default .git/hooks",
                "run `sd doctor fix` to rebuild managed git interlock hooks using default .git/hooks, or run `sd doctor fix -p <baseline> -o <external-backup>` to supply a custom user-hook directory",
            )
        } else {
            (
                format!(
                    "dangling managed core.hooksPath points to missing {} without provenance",
                    plan.hooks_dir.display()
                ),
                "run `sd doctor fix` to clear the dangling core.hooksPath",
                "run `sd doctor fix` to clear the dangling core.hooksPath",
            )
        };
        return Some(interlock_issue_check(
            &detail,
            hint,
            action,
            &plan.hooks_dir,
        ));
    }
    let detail = match interlock::recover_empty_managed_hooks(repo_root) {
        Ok(interlock::EmptyRecoveryOutcome::Reinstalled) => {
            "rebuilt empty managed git interlock hooks using default .git/hooks"
        }
        Ok(interlock::EmptyRecoveryOutcome::ClearedDanglingConfig) => {
            "cleared dangling managed core.hooksPath pointing to missing .sd/git-hooks"
        }
        Err(error) => return Some(error_check("git-interlock", error)),
    };
    Some(Check {
        name: "git-interlock",
        ok: true,
        detail: detail.to_owned(),
        hint: None,
        records: vec![fixed_record(
            "git-interlock",
            Some("git-interlock"),
            detail,
            "repaired",
            Some(&plan.hooks_dir),
            "repaired",
        )],
    })
}

pub(super) fn semantic_recovery_check(repo_root: &Path, _fix: bool) -> Check {
    if repo_context(repo_root).is_err() {
        return Check::ok("semantic-recovery", "not in a repo; skipped");
    }
    let scan = match crate::recovery::run(&["scan".to_owned()], repo_root) {
        Ok(scan) => scan,
        Err(
            crate::recovery::RecoveryError::Invalid(message)
            | crate::recovery::RecoveryError::Failed(message),
        ) => {
            return error_check("semantic-recovery", message);
        }
    };
    let stale = scan
        .get("staleCheckouts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if stale.is_empty() {
        return Check::ok(
            "semantic-recovery",
            "no broken sidequests or stale checkout markers",
        );
    }
    let records = stale
        .iter()
        .map(|marker| {
            let worktree = marker
                .get("worktree")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let from = marker.get("from").and_then(Value::as_str).unwrap_or("");
            let to = marker.get("to").and_then(Value::as_str).unwrap_or("");
            let detail =
                format!("stale checkout marker from {from} to {to} in worktree {worktree}");
            record(
                "issue",
                "semantic-recovery",
                false,
                Some("stale-checkout-marker"),
                &detail,
                "sd recovery fix",
                None,
            )
        })
        .collect();
    Check {
        name: "semantic-recovery",
        ok: false,
        detail: format!("{} stale checkout marker(s)", stale.len()),
        hint: Some("sd recovery fix".to_owned()),
        records,
    }
}
