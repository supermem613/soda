use super::*;

pub(super) fn persistent_state_schema_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:persistent-state-schema");
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => {
            return Check::ok(
                "persistent-state-schema",
                "registered persistent state schemas are current",
            )
        }
        Err(_) => {
            return Check::ok(
                "persistent-state-schema",
                "registered persistent state schemas are current",
            )
        }
    };
    let mut problems = Vec::new();
    let mut records = Vec::new();
    inspect_version_file(
        &context.workspace.meta_path(),
        u64::from(workspace_init::META_VERSION),
        "repo-meta",
        &mut problems,
    );
    let worktrees = context.workspace.worktrees_root();
    if let Ok(entries) = fs::read_dir(worktrees) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let worktree = entry.file_name().to_string_lossy().into_owned();
            match pending_schema_record(&context.workspace, &worktree, fix) {
                Ok(Some(record)) => records.push(record),
                Ok(None) => {}
                Err(error) => {
                    problems.push(("pending-state".to_owned(), path.join("pending.json"), error))
                }
            }
            match conflicts_schema_record(&context.workspace, &worktree, fix) {
                Ok(Some(record)) => records.push(record),
                Ok(None) => {}
                Err(error) => problems.push((
                    "conflict-store".to_owned(),
                    path.join("conflicts.json"),
                    error,
                )),
            }
            inspect_version_file(
                &path.join("state.json"),
                u64::from(sidecar::STATE_VERSION),
                "workspace-state",
                &mut problems,
            );
        }
    }
    match resolution_cache_schema_record(&context.workspace, fix) {
        Ok(Some(record)) => records.push(record),
        Ok(None) => {}
        Err(error) => problems.push((
            "resolution-cache".to_owned(),
            context.workspace.resolution_cache_path(),
            error,
        )),
    }
    match workspace_config_schema_record(&context.workspace, fix) {
        Ok(Some(record)) => records.push(record),
        Ok(None) => {}
        Err(error) => problems.push((
            "workspace-config".to_owned(),
            context.workspace.config_path(),
            error,
        )),
    }
    match shelf_manifest_schema_record(&context.workspace, fix) {
        Ok(Some(record)) => records.push(record),
        Ok(None) => {}
        Err(error) => problems.push((
            "shelf-manifest".to_owned(),
            context.workspace.shelf_manifest_path(),
            error,
        )),
    }
    match undo_snapshot_schema_records(&context.workspace, fix) {
        Ok(undo_records) => records.extend(undo_records),
        Err(error) => problems.push((
            "undo-snapshot-manifest".to_owned(),
            context.workspace.journal_undo_snapshots_root(),
            error,
        )),
    }
    if problems.is_empty() && records.is_empty() {
        return Check::ok(
            "persistent-state-schema",
            "registered persistent state schemas are current",
        );
    }
    records.extend(
        problems
            .into_iter()
            .map(|(kind, path, detail)| {
                record(
                    "issue",
                    "persistent-state-schema",
                    false,
                    Some(&kind),
                    &detail,
                    "inspect and repair manually",
                    Some(&path),
                )
            })
            .collect::<Vec<_>>(),
    );
    Check {
        name: "persistent-state-schema",
        ok: records.iter().all(|record| record["ok"] == true),
        detail: format!(
            "{} registered persistent store(s) need schema attention",
            records.len()
        ),
        hint: Some("inspect the reported persistent state before repair".to_owned()),
        records,
    }
}

pub(super) fn pending_schema_record(
    workspace: &WorkspacePaths,
    worktree: &str,
    fix: bool,
) -> Result<Option<Value>, String> {
    let path = workspace.pending_path(worktree);
    let legacy_version =
        sidecar::inspect_legacy_pending_version(&path).map_err(|error| error.to_string())?;
    let Some(_legacy_version) = legacy_version else {
        return Ok(None);
    };
    if !fix {
        return Ok(Some(record(
            "issue",
            "persistent-state-schema",
            false,
            Some("pending-state"),
            &format!("{} has a supported legacy pending schema", path.display()),
            "run sd doctor fix",
            Some(&path),
        )));
    }
    let lock_path = WorkspaceStore::new(workspace.clone(), worktree).lock_path();
    crate::locks::run_guarded(&lock_path, crate::locks::LockOptions::default(), || {
        sidecar::migrate_legacy_pending_for_doctor(&path).map_err(|error| error.to_string())
    })
    .map_err(|error| error.to_string())?;
    Ok(Some(fixed_record(
        "persistent-state-schema",
        Some("pending-state"),
        "migrated supported pending state to the current native schema",
        "migrated",
        Some(&path),
        "migrated",
    )))
}

pub(super) fn conflicts_schema_record(
    workspace: &WorkspacePaths,
    worktree: &str,
    fix: bool,
) -> Result<Option<Value>, String> {
    let path = workspace.conflicts_path(worktree);
    let has_legacy =
        crate::conflicts::has_legacy_conflict_records(&path).map_err(|error| error.to_string())?;
    if !has_legacy {
        return Ok(None);
    }
    if !fix {
        return Ok(Some(record(
            "issue",
            "persistent-state-schema",
            false,
            Some("conflict-store"),
            &format!("{} has a supported legacy conflict schema", path.display()),
            "run sd doctor fix",
            Some(&path),
        )));
    }
    let now = timestamp();
    let lock_path = WorkspaceStore::new(workspace.clone(), worktree).lock_path();
    crate::locks::run_guarded(&lock_path, crate::locks::LockOptions::default(), || {
        crate::conflicts::migrate_legacy_conflict_store_for_doctor(&path, &now)
            .map_err(|error| error.to_string())
    })
    .map_err(|error| error.to_string())?;
    Ok(Some(fixed_record(
        "persistent-state-schema",
        Some("conflict-store"),
        "migrated legacy conflict records to the canonical schema",
        "migrated",
        Some(&path),
        "migrated",
    )))
}

pub(super) fn resolution_cache_schema_record(
    workspace: &WorkspacePaths,
    fix: bool,
) -> Result<Option<Value>, String> {
    let path = workspace.resolution_cache_path();
    let has_legacy = crate::resolution_cache::inspect_legacy_resolution_cache(&path)
        .map_err(|error| error.to_string())?;
    if !has_legacy {
        return Ok(None);
    }
    if !fix {
        return Ok(Some(record(
            "issue",
            "persistent-state-schema",
            false,
            Some("resolution-cache"),
            &format!(
                "{} has a supported legacy resolution-cache schema",
                path.display()
            ),
            "run sd doctor fix",
            Some(&path),
        )));
    }
    crate::resolution_cache::migrate_legacy_resolution_cache_for_doctor(&path)
        .map_err(|error| error.to_string())?;
    Ok(Some(fixed_record(
        "persistent-state-schema",
        Some("resolution-cache"),
        "migrated legacy resolution cache to the current schema",
        "migrated",
        Some(&path),
        "migrated",
    )))
}

pub(super) fn workspace_config_schema_record(
    workspace: &WorkspacePaths,
    fix: bool,
) -> Result<Option<Value>, String> {
    let path = workspace.config_path();
    let has_legacy = crate::config::inspect_legacy_workspace_routing_config(&path)
        .map_err(|error| error.to_string())?;
    if !has_legacy {
        return Ok(None);
    }
    if !fix {
        return Ok(Some(record(
            "issue",
            "persistent-state-schema",
            false,
            Some("workspace-config"),
            &format!(
                "{} uses a legacy versionless routing config",
                path.display()
            ),
            "run sd doctor fix",
            Some(&path),
        )));
    }
    crate::config::migrate_legacy_workspace_routing_config_for_doctor(&path)
        .map_err(|error| error.to_string())?;
    Ok(Some(fixed_record(
        "persistent-state-schema",
        Some("workspace-config"),
        "migrated legacy versionless workspace config to the current schema",
        "migrated",
        Some(&path),
        "migrated",
    )))
}

pub(super) fn shelf_manifest_schema_record(
    workspace: &WorkspacePaths,
    fix: bool,
) -> Result<Option<Value>, String> {
    let path = workspace.shelf_manifest_path();
    let has_legacy = crate::shelf_manifest::inspect_legacy_shelf_manifest(workspace)
        .map_err(|error| error.to_string())?;
    if !has_legacy {
        return Ok(None);
    }
    if !fix {
        return Ok(Some(record(
            "issue",
            "persistent-state-schema",
            false,
            Some("shelf-manifest"),
            &format!(
                "{} has a supported legacy shelf manifest schema",
                path.display()
            ),
            "run sd doctor fix",
            Some(&path),
        )));
    }
    crate::shelf_manifest::migrate_legacy_shelf_manifest_for_doctor(workspace)
        .map_err(|error| error.to_string())?;
    Ok(Some(fixed_record(
        "persistent-state-schema",
        Some("shelf-manifest"),
        "migrated legacy shelf manifest to the current schema",
        "migrated",
        Some(&path),
        "migrated",
    )))
}

pub(super) fn undo_snapshot_schema_records(
    workspace: &WorkspacePaths,
    fix: bool,
) -> Result<Vec<Value>, String> {
    let legacy = crate::undo::inspect_legacy_undo_snapshot_manifests(workspace)
        .map_err(|error| error.to_string())?;
    if legacy.is_empty() {
        return Ok(Vec::new());
    }
    if !fix {
        return Ok(legacy
            .into_iter()
            .map(|path| {
                record(
                    "issue",
                    "persistent-state-schema",
                    false,
                    Some("undo-snapshot-manifest"),
                    &format!(
                        "{} uses the retired array-format undo snapshot manifest",
                        path.display()
                    ),
                    "run sd doctor fix",
                    Some(&path),
                )
            })
            .collect());
    }
    let migrated = crate::undo::migrate_legacy_undo_snapshot_manifests_for_doctor(workspace)
        .map_err(|error| error.to_string())?;
    Ok(migrated
        .into_iter()
        .map(|path| {
            fixed_record(
                "persistent-state-schema",
                Some("undo-snapshot-manifest"),
                "migrated legacy undo snapshot manifest to the current count schema",
                "migrated",
                Some(&path),
                "migrated",
            )
        })
        .collect())
}

pub(super) fn inspect_version_file(
    path: &Path,
    expected: u64,
    kind: &str,
    problems: &mut Vec<(String, PathBuf, String)>,
) {
    let value = match read_json(path) {
        Ok(Some(value)) => value,
        Ok(None) => return,
        Err(error) => {
            problems.push((kind.to_owned(), path.to_path_buf(), error));
            return;
        }
    };
    if value.get("version").and_then(Value::as_u64) != Some(expected) {
        problems.push((
            kind.to_owned(),
            path.to_path_buf(),
            format!("{} has an unsupported or missing version", path.display()),
        ));
    }
}

pub(super) fn repo_meta_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:repo-meta");
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("repo-meta", "not in a repo; skipped"),
        Err(_) => return Check::ok("repo-meta", "not in a repo; skipped"),
    };
    let meta = match workspace_init::read_repo_meta(repo_root) {
        Ok(meta) => meta,
        Err(error) => return error_check("repo-meta", error),
    };
    let first_commit = context
        .repository
        .first_commit()
        .ok()
        .flatten()
        .map(|commit| commit.to_string());
    let origin = context.repository.origin_url().ok().flatten();
    let mut issues = Vec::new();
    match meta.as_ref() {
        None => issues.push("repo metadata file is missing".to_owned()),
        Some(meta) => {
            if !interlock::paths_equal(
                &interlock::normalize_path(Path::new(&meta.repo_path)),
                &interlock::normalize_path(repo_root),
            ) {
                issues.push(format!(
                    "repo meta repoPath {} does not match current repo root {}",
                    meta.repo_path,
                    repo_root.display()
                ));
            }
            if meta.origin_url != origin {
                issues.push("repo meta originUrl does not match the live originUrl".to_owned());
            }
            if meta.first_commit_sha != first_commit {
                issues.push(
                    "repo meta firstCommitSha does not match the live first commit".to_owned(),
                );
            }
        }
    }
    if issues.is_empty() {
        return Check::ok("repo-meta", "repo metadata is healthy");
    }
    if fix {
        match workspace_init::initialize_or_adopt(repo_root, timestamp()) {
            Ok(_) => Check {
                name: "repo-meta",
                ok: true,
                detail: format!("repaired {} repo metadata issue(s)", issues.len()),
                hint: None,
                records: issues
                    .iter()
                    .map(|issue| {
                        fixed_record(
                            "repo-meta",
                            Some("repo-meta"),
                            &format!("repaired {issue}"),
                            "repaired",
                            Some(&context.workspace.meta_path()),
                            "repaired",
                        )
                    })
                    .collect(),
            },
            Err(error) => error_check("repo-meta", error),
        }
    } else {
        Check {
            name: "repo-meta",
            ok: false,
            detail: format!("{} repo metadata issue(s)", issues.len()),
            hint: Some("run `sd doctor fix` to repair stale repo metadata".to_owned()),
            records: issues
                .iter()
                .map(|issue| {
                    record(
                        "issue",
                        "repo-meta",
                        false,
                        Some("repo-meta"),
                        issue,
                        "run sd doctor fix",
                        Some(&context.workspace.meta_path()),
                    )
                })
                .collect(),
        }
    }
}

pub(super) fn repo_identity_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:repo-identity");
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("repo-identity", "not in a repo; skipped"),
        Err(_) => return Check::ok("repo-identity", "not in a repo; skipped"),
    };
    match workspace_init::read_repo_identity(repo_root) {
        Ok(Some(_)) => Check::ok("repo-identity", "repo identity is initialized"),
        Ok(None) if fix => match workspace_init::initialize_or_adopt(repo_root, timestamp()) {
            Ok(_) => Check {
                name: "repo-identity",
                ok: true,
                detail: "initialized the missing repo identity".to_owned(),
                hint: None,
                records: vec![fixed_record(
                    "repo-identity",
                    Some("missing-repo-identity"),
                    "initialized the missing repo identity",
                    "initialized",
                    Some(&context.workspace.repo_id_path()),
                    "fixed",
                )],
            },
            Err(error) => error_check("repo-identity", error),
        },
        Ok(None) => Check::issue(
            "repo-identity",
            "repo identity file .sd/repo-id is missing",
            "run `sd doctor fix` to initialize it",
            CheckRecord::new(
                "issue",
                "repo-identity",
                false,
                Some("missing-repo-identity"),
                "repo identity file .sd/repo-id is missing",
                "run `sd doctor fix`",
                Some(&context.workspace.repo_id_path()),
            ),
        ),
        Err(error) => error_check("repo-identity", error),
    }
}

pub(super) fn workspace_fs_parity_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:workspace-fs-parity");
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("workspace-fs-parity", "no soda workspace yet; skipped"),
        Err(_) => return Check::ok("workspace-fs-parity", "not in a repo; skipped"),
    };
    let exclude = context
        .repository
        .info()
        .common_git_dir
        .join("info")
        .join("exclude");
    let contents = match fs::read(&exclude) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return error_check("workspace-fs-parity", error),
    };
    if bytes_contain_exclude_rule(&contents, b"/.sd/") {
        return Check::ok(
            "workspace-fs-parity",
            "workspace exclude and visibility are healthy",
        );
    }
    if fix {
        let mut next = contents;
        if !next.is_empty() && !next.ends_with(b"\n") {
            next.push(b'\n');
        }
        next.extend_from_slice(b"/.sd/\n");
        match write_bytes_atomic(&exclude, &next) {
            Ok(()) => Check {
                name: "workspace-fs-parity",
                ok: true,
                detail: "restored the workspace exclude setting".to_owned(),
                hint: None,
                records: vec![fixed_record(
                    "workspace-fs-parity",
                    Some("workspace-exclude"),
                    "restored the /.sd/ workspace exclude",
                    "repaired",
                    Some(&exclude),
                    "fixed",
                )],
            },
            Err(error) => error_check("workspace-fs-parity", error),
        }
    } else {
        Check::issue(
            "workspace-fs-parity",
            "workspace filesystem parity degraded: /.sd/ is missing from .git/info/exclude",
            "run `sd doctor fix` to restore the workspace exclude",
            CheckRecord::new(
                "issue",
                "workspace-fs-parity",
                false,
                Some("workspace-exclude"),
                "workspace filesystem parity degraded: /.sd/ is missing from .git/info/exclude",
                "run `sd doctor fix`",
                Some(&exclude),
            ),
        )
    }
}

pub(super) fn bytes_contain_exclude_rule(bytes: &[u8], rule: &[u8]) -> bool {
    bytes.split(|&byte| byte == b'\n').any(|line| {
        let start = line
            .iter()
            .position(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\x0c' | b'\x0b'))
            .unwrap_or(line.len());
        let end = line
            .iter()
            .rposition(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\x0c' | b'\x0b'))
            .map_or(start, |index| index + 1);
        &line[start..end] == rule
    })
}

pub(super) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let mut temp_path = parent.join(format!(".{file_name}.tmp-{}", uuid::Uuid::new_v4()));
    let mut file = loop {
        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp_path)
        {
            Ok(file) => break file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                temp_path = parent.join(format!(".{file_name}.tmp-{}", uuid::Uuid::new_v4()));
            }
            Err(error) => return Err(error),
        }
    };
    if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    drop(file);
    if let Err(error) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    Ok(())
}

pub(super) fn profile_store_path(repo_root: &Path) -> Result<PathBuf, String> {
    let workspace = WorkspacePaths::from_repo_root(repo_root);
    if let Some(config) = read_json(&workspace.config_path())? {
        if let Some(path) = config.get("profileDir") {
            return path
                .as_str()
                .filter(|path| !path.trim().is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| "profileDir must be a nonempty path".to_owned());
        }
    }
    crate::config::platform_home_dir()
        .map(|home| crate::sidequest_registry::profile_dir(&home))
        .map_err(|error| error.to_string())
}

pub(super) fn sidequest_identity_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:sidequest-identity");
    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("sidequest-identity", error),
    };
    let path = profile.join("sidequests.json");
    let registry = match crate::sidequest_registry::read_profile_sidequests(&profile) {
        Ok(registry) => registry,
        Err(error) => return error_check("sidequest-identity", error),
    };
    let missing = |entry: &crate::sidequest_registry::SidequestEntry| {
        matches!(entry.state.as_str(), "active" | "finishing")
            && entry
                .repo_identity
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
            && interlock::paths_equal(
                &interlock::normalize_path(Path::new(&entry.repo_root)),
                &interlock::normalize_path(repo_root),
            )
    };
    if !registry.sidequests.values().any(missing) {
        return Check::ok(
            "sidequest-identity",
            "local active sidequests carry a repo identity",
        );
    }
    let identity = match workspace_init::read_repo_identity(repo_root) {
        Ok(identity) => identity.map(|identity| identity.to_string()),
        Err(error) => return error_check("sidequest-identity", error),
    };
    let mut records = Vec::new();
    if let Some(identity) = identity.filter(|_| fix) {
        let result = crate::sidequest_registry::mutate_profile_sidequests(&profile, |registry| {
            for entry in registry
                .sidequests
                .values_mut()
                .filter(|entry| missing(entry))
            {
                entry.repo_identity = Some(identity.clone());
                records.push(fixed_record(
                    "sidequest-identity",
                    Some("missing-repo-identity"),
                    &format!("restored repo identity for sidequest {}", entry.name),
                    "repaired",
                    Some(&path),
                    "fixed",
                ));
            }
            Ok(())
        });
        if let Err(error) = result {
            return error_check("sidequest-identity", error);
        }
    } else {
        for entry in registry.sidequests.values().filter(|entry| missing(entry)) {
            records.push(record(
                "issue",
                "sidequest-identity",
                false,
                Some("missing-repo-identity"),
                &format!("sidequest {} is missing repoIdentity", entry.name),
                "initialize the repository identity, then run sd doctor fix",
                Some(&path),
            ));
        }
    }
    Check {
        name: "sidequest-identity",
        ok: records.iter().all(|record| record["ok"] == true),
        detail: format!("{} local sidequest identity finding(s)", records.len()),
        hint: None,
        records,
    }
}

pub(super) fn sidequest_metadata_check(repo_root: &Path, _fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:sidequest-metadata");
    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("sidequest-metadata", error),
    };
    match crate::sidequest_registry::read_profile_sidequests(&profile) {
        Ok(_) => Check::ok(
            "sidequest-metadata",
            "native sidequest registry and metadata are valid",
        ),
        Err(error) => error_check("sidequest-metadata", error),
    }
}

pub(super) fn sidequest_belongs_to_repo(
    entry: &crate::sidequest_registry::SidequestEntry,
    repo_root: &Path,
    identity: Option<&str>,
) -> bool {
    interlock::paths_equal(
        &interlock::normalize_path(Path::new(&entry.repo_root)),
        &interlock::normalize_path(repo_root),
    ) && entry
        .repo_identity
        .as_deref()
        .is_none_or(|entry_id| Some(entry_id) == identity)
}

pub(super) fn sidequest_integrity_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:sidequest-integrity");
    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("sidequest-integrity", error),
    };
    let registry = match crate::sidequest_registry::read_profile_sidequests(&profile) {
        Ok(registry) => registry,
        Err(error) => return error_check("sidequest-integrity", error),
    };
    let identity = match workspace_init::read_repo_identity(repo_root) {
        Ok(identity) => identity.map(|identity| identity.to_string()),
        Err(workspace_init::WorkspaceInitError::Discovery(error)) => {
            return repository_error_check("sidequest-integrity", error);
        }
        Err(error) => return error_check("sidequest-integrity", error),
    };
    let origin_context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => match GitRepository::discover(repo_root) {
            Ok(_) => return error_check("sidequest-integrity", "could not inspect repository"),
            Err(error) => return repository_error_check("sidequest-integrity", error),
        },
    };
    let origin = &origin_context.repository;
    let records: Vec<_> = registry
        .sidequests
        .values()
        .filter(|entry| {
            matches!(entry.state.as_str(), "active" | "finishing")
                && sidequest_belongs_to_repo(entry, repo_root, identity.as_deref())
        })
        .filter_map(|entry| {
            let path = Path::new(&entry.path);
            let valid = crate::git_engine::open_native_repository(path).is_ok_and(|repository| {
                repository.is_worktree()
                    && interlock::paths_equal(repository.commondir(), &origin.info().common_git_dir)
            });
            if valid {
                None
            } else if fix && entry.state == "active" {
                Some(match repair_partial_sidequest_abandon(
                    &origin_context,
                    &profile,
                    entry,
                    identity.as_deref(),
                ) {
                    Ok(()) => fixed_record(
                        "sidequest-integrity",
                        Some("broken-worktree"),
                        &format!("cleared stale registry entry for sidequest {}", entry.name),
                        "removed the empty directory if present; kept the stream and ledger",
                        Some(path),
                        "removed",
                    ),
                    Err(error) => {
                        let mut retained = record(
                            "fix",
                            "sidequest-integrity",
                            false,
                            Some("broken-worktree"),
                            &format!("could not repair sidequest {}: {error}", entry.name),
                            "inspect the sidequest path and Git worktree registration before recovery",
                            Some(path),
                        );
                        retained["fixStatus"] = Value::String("retained".to_owned());
                        retained
                    }
                })
            } else {
                Some(record(
                    "issue",
                    "sidequest-integrity",
                    false,
                    Some("broken-worktree"),
                    &format!(
                        "sidequest {} has invalid native worktree bookkeeping",
                        entry.name
                    ),
                    "inspect the sidequest path and Git worktree registration before recovery",
                    Some(path),
                ))
            }
        })
        .collect();
    Check {
        name: "sidequest-integrity",
        ok: records.iter().all(|record| record["ok"] == true),
        detail: format!("{} local sidequest worktree finding(s)", records.len()),
        hint: None,
        records,
    }
}

fn repair_partial_sidequest_abandon(
    context: &RepoContext,
    profile: &Path,
    entry: &crate::sidequest_registry::SidequestEntry,
    identity: Option<&str>,
) -> Result<(), String> {
    use crate::sidequest_registry::{mutate_profile_sidequests, SidequestStoreError};

    crate::workspace::validate_changelist_name(&entry.name).map_err(|error| error.to_string())?;
    let registered_path = Path::new(&entry.path);
    let expected_path = profile.join("sidequests").join(&entry.name);
    let path = expected_path.as_path();
    // Filesystem equivalence is insufficient here: a profile junction can alias an outside root.
    let same_path = if cfg!(windows) {
        interlock::slash_path(registered_path).eq_ignore_ascii_case(&interlock::slash_path(path))
    } else {
        registered_path == path
    };
    if identity.is_none()
        || entry.repo_identity.as_deref() != identity
        || entry.wt_name != entry.name
        || entry.wt_name == context.worktree
        || entry.wt_name == "main"
        || !registered_path.is_absolute()
        || registered_path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        || !same_path
    {
        return Err(
            "sidequest does not have a verified profile path and repository identity".to_owned(),
        );
    }

    mutate_profile_sidequests(profile, |registry| {
        let error = |detail| SidequestStoreError::Io {
            path: path.to_path_buf(),
            detail,
        };
        if registry.sidequests.get(&entry.name) != Some(entry)
            || registry.sidequests.iter().any(|(name, other)| {
                name != &entry.name && interlock::paths_equal(Path::new(&other.path), path)
            })
        {
            return Err(error(
                "sidequest ownership changed or is ambiguous".to_owned(),
            ));
        }

        let repository = crate::git_engine::open_native_repository(
            context.repository.info().common_git_dir.as_path(),
        )
        .map_err(|err| error(err.to_string()))?;
        let admin = repository
            .commondir()
            .join("worktrees")
            .join(&entry.wt_name);
        match fs::symlink_metadata(&admin) {
            Ok(_) => {
                return Err(error(
                    "native worktree administration data remains".to_owned(),
                ))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(error(err.to_string())),
        }
        let canonical = crate::workspace_paths::try_canonical_existing_path(path)
            .map_err(|err| error(err.to_string()))?;
        let names = repository
            .worktrees()
            .map_err(|err| error(err.to_string()))?;
        for name in &names {
            let name = name
                .map_err(|err| error(err.to_string()))?
                .ok_or_else(|| error("invalid native worktree name".to_owned()))?;
            let worktree = repository
                .find_worktree(name)
                .map_err(|err| error(err.to_string()))?;
            let registered = crate::workspace_paths::try_canonical_existing_path(worktree.path())
                .map_err(|err| error(err.to_string()))?;
            if name == entry.wt_name || interlock::paths_equal(&canonical, &registered) {
                return Err(error("the native worktree is still registered".to_owned()));
            }
        }

        // The stream and ledger can still contain work even when the checkout is empty.
        match crate::workflows::sidequest_lifecycle::remove_empty_sidequest_directory(path) {
            Ok(()) => {}
            // A prior repair can remove the directory before its registry update persists.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(error(err.to_string())),
        }
        registry.sidequests.remove(&entry.name);
        Ok(())
    })
    .map(|_| ())
    .map_err(|error| error.to_string())
}

pub(super) fn git_worktrees_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:git-worktrees");
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("git-worktrees", "not in a repo; skipped"),
    };
    let repository = &context.repository;
    let prunable = match repository.prunable_worktrees() {
        Ok(prunable) => prunable,
        Err(error) => return error_check("git-worktrees", error),
    };
    if prunable.is_empty() {
        return Check::ok("git-worktrees", "no prunable git worktree registrations");
    }

    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("git-worktrees", error),
    };
    let registry = match crate::sidequest_registry::read_profile_sidequests(&profile) {
        Ok(registry) => registry,
        Err(error) => return error_check("git-worktrees", error),
    };
    let identity = match workspace_init::read_repo_identity(repo_root) {
        Ok(identity) => identity.map(|identity| identity.to_string()),
        Err(error) => return error_check("git-worktrees", error),
    };

    let normalize_sidequest_path = |path: &Path| {
        let normalized = interlock::normalize_path(path);
        let text = normalized.to_string_lossy();
        if let Some(stripped) = text.strip_prefix("\\\\?\\") {
            PathBuf::from(stripped)
        } else {
            normalized
        }
    };
    let active_sidequest_paths: Vec<_> = registry
        .sidequests
        .values()
        .filter(|entry| matches!(entry.state.as_str(), "active" | "finishing"))
        .filter(|entry| sidequest_belongs_to_repo(entry, repo_root, identity.as_deref()))
        .map(|entry| normalize_sidequest_path(Path::new(&entry.path)))
        .collect();

    let mut records = Vec::new();
    for entry in prunable {
        let worktree_path = normalize_sidequest_path(&entry.worktree_path);
        if active_sidequest_paths
            .iter()
            .any(|sidequest_path| interlock::paths_equal(sidequest_path, &worktree_path))
        {
            continue;
        }

        let detail = format!(
            "prunable git worktree {} at {}",
            entry.name,
            entry.worktree_path.display()
        );
        if !fix {
            records.push(record(
                "issue",
                "git-worktrees",
                false,
                Some("prunable-git-worktree"),
                &detail,
                "run `sd doctor fix`",
                Some(&entry.admin_dir),
            ));
        } else {
            match repository.prune_worktree_by_name(&entry.name) {
                Ok(true) => records.push(fixed_record(
                    "git-worktrees",
                    Some("prunable-git-worktree"),
                    &detail,
                    "pruned stale git worktree registration",
                    Some(&entry.admin_dir),
                    "removed",
                )),
                Ok(false) => {}
                Err(error) => {
                    let mut failed = record(
                        "fix",
                        "git-worktrees",
                        false,
                        Some("prunable-git-worktree"),
                        &format!(
                            "failed to prune git worktree {} at {}: {}",
                            entry.name,
                            entry.worktree_path.display(),
                            error
                        ),
                        "manual action required",
                        Some(&entry.admin_dir),
                    );
                    if let Some(object) = failed.as_object_mut() {
                        object.insert("fixStatus".to_owned(), Value::String("failed".to_owned()));
                    }
                    records.push(failed);
                }
            }
        }
    }

    Check {
        name: "git-worktrees",
        ok: records
            .iter()
            .all(|record| record["ok"] == Value::Bool(true)),
        detail: format!("{} prunable git worktree registration(s)", records.len()),
        hint: None,
        records,
    }
}

pub(super) fn worktree_ledger_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:worktree-ledger");
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("worktree-ledger", "no soda workspace in scope"),
        Err(_) => return Check::ok("worktree-ledger", "no soda workspace in scope"),
    };
    let root = context.workspace.worktrees_root();
    let entries = match fs::read_dir(&root) {
        Ok(entries) => match entries.collect::<Result<Vec<_>, _>>() {
            Ok(entries) => entries,
            Err(error) => return error_check("worktree-ledger", error),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Check::ok("worktree-ledger", "no orphan worktree ledgers");
        }
        Err(error) => return error_check("worktree-ledger", error),
    };
    let mut live_names = match context.repository.existing_worktree_names() {
        Ok(names) => names,
        Err(error) => return error_check("worktree-ledger", error),
    };
    live_names.insert("main".to_owned());
    live_names.insert(context.worktree.clone());
    match read_json(&context.workspace.streams_path()) {
        Ok(Some(streams)) => {
            if streams["schemaVersion"].as_u64()
                != Some(u64::from(crate::stream::STREAMS_SCHEMA_VERSION))
            {
                return Check::ok(
                    "worktree-ledger",
                    "ledger audit waits for stream schema repair",
                );
            }
            let current = match serde_json::from_value::<BTreeMap<String, String>>(
                streams["current"].clone(),
            ) {
                Ok(current) => current,
                Err(error) => return error_check("worktree-ledger", error),
            };
            live_names.extend(current.into_keys());
        }
        Ok(None) => {}
        Err(error) => return error_check("worktree-ledger", error),
    }
    let mut reclaimable = Vec::new();
    let mut retained = Vec::new();
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(error) => return error_check("worktree-ledger", error),
        };
        if live_names.contains(&name) || !kind.is_dir() {
            continue;
        }
        let path = entry.path();
        match ledger_cleanup_issue(&path) {
            Ok(Some(reason)) => {
                retained.push((path, reason));
                continue;
            }
            Err(error) => {
                retained.push((path, error));
                continue;
            }
            Ok(None) => {}
        }
        match sidecar::read_pending(
            &path.join("pending.json"),
            crate::workspace::default_pending_state(String::new()),
        ) {
            Ok((pending, _)) => {
                if pending_has_work(&pending) {
                    retained.push((
                        path,
                        "Pending changelist files remain in this ledger.".to_owned(),
                    ));
                } else {
                    reclaimable.push(path);
                }
            }
            Err(error) => retained.push((
                path,
                format!("Unreadable or corrupt pending state: {error}"),
            )),
        }
    }
    reclaimable.sort();
    retained.sort_by(|left, right| left.0.cmp(&right.0));
    let mut records = Vec::new();
    let mut unresolved = retained.len();
    for path in reclaimable {
        if fix {
            match fs::remove_dir_all(&path) {
                Ok(()) => records.push(fixed_record(
                    "worktree-ledger",
                    Some("orphaned-worktree-ledger"),
                    &format!("removed orphan worktree ledger at {}", path.display()),
                    "removed",
                    Some(&path),
                    "removed",
                )),
                Err(error) => {
                    unresolved += 1;
                    let mut failed = record(
                        "fix",
                        "worktree-ledger",
                        false,
                        Some("orphaned-worktree-ledger"),
                        &format!(
                            "failed to remove orphan worktree ledger at {}: {error}",
                            path.display()
                        ),
                        "manual action required",
                        Some(&path),
                    );
                    failed["fixStatus"] = Value::String("failed".to_owned());
                    failed["error"] = Value::String(error.to_string());
                    records.push(failed);
                }
            }
        } else {
            unresolved += 1;
            records.push(record(
                "issue",
                "worktree-ledger",
                false,
                Some("orphaned-worktree-ledger"),
                &format!(
                    "reclaimable orphan worktree ledger at {}; remove it with sd doctor fix",
                    path.display()
                ),
                "run sd doctor fix to remove this reclaimable ledger",
                Some(&path),
            ));
        }
    }
    for (path, reason) in retained {
        let mut retained_record = record(
            if fix { "fix" } else { "issue" },
            "worktree-ledger",
            false,
            Some("orphaned-worktree-ledger"),
            &format!(
                "retained orphan worktree ledger at {}; pending work requires manual inspection",
                path.display()
            ),
            "manual inspection required; retain pending work",
            Some(&path),
        );
        retained_record["hint"] = Value::String(reason);
        if fix {
            retained_record["fixStatus"] = Value::String("retained".to_owned());
        }
        records.push(retained_record);
    }
    if records.is_empty() {
        Check::ok("worktree-ledger", "no orphan worktree ledgers")
    } else {
        Check {
            name: "worktree-ledger",
            ok: unresolved == 0,
            detail: format!("{} orphan worktree ledger(s)", records.len()),
            hint: Some("run `sd doctor fix` to remove reclaimable orphan ledgers".to_owned()),
            records,
        }
    }
}

pub(super) fn pending_has_work(pending: &PendingState) -> bool {
    pending
        .chunk_ownership
        .as_ref()
        .is_some_and(|ownership| !ownership.is_empty())
        || pending.changelists.iter().any(|(name, cl)| {
            !cl.files.is_empty()
                || cl.blocks.as_ref().is_some_and(|blocks| !blocks.is_empty())
                || name != crate::workspace::DEFAULT_CHANGELIST
                || cl.description != crate::workspace::DEFAULT_CHANGELIST_DESCRIPTION
        })
}

pub(super) fn ledger_cleanup_issue(path: &Path) -> Result<Option<String>, String> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
    };
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        if !matches!(
            name.to_str(),
            Some("pending.json" | "state.json" | "conflicts.json" | ".lock")
        ) || !entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_file()
        {
            return Ok(Some(format!(
                "unverified ledger data at {}",
                entry.path().display()
            )));
        }
    }
    let (conflicts, _) = crate::conflicts::read_conflict_store(&path.join("conflicts.json"))
        .map_err(|error| error.to_string())?;
    if !conflicts.conflicts.is_empty() || !conflicts.extra.is_empty() {
        return Ok(Some(
            "worktree conflict data needs recovery before cleanup".to_owned(),
        ));
    }
    if read_json(&path.join("state.json"))?.is_some_and(|state| {
        !state.is_object()
            || state
                .get("staleCheckout")
                .is_some_and(|value| !value.is_null())
    }) {
        return Ok(Some(
            "worktree state needs recovery before cleanup".to_owned(),
        ));
    }
    Ok(None)
}

pub(super) fn sidequest_root_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:sidequest-root");
    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("sidequest-root", error),
    };
    let registry = match crate::sidequest_registry::read_profile_sidequests(&profile) {
        Ok(registry) => registry,
        Err(error) => return error_check("sidequest-root", error),
    };
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("sidequest-root", "not in a repo; skipped"),
    };
    let identity = match workspace_init::read_repo_identity(repo_root) {
        Ok(identity) => identity.map(|identity| identity.to_string()),
        Err(error) => return error_check("sidequest-root", error),
    };
    let mut records = Vec::new();
    for (name, entry) in &registry.sidequests {
        if entry.state != "orphaned"
            || !sidequest_belongs_to_repo(entry, repo_root, identity.as_deref())
        {
            continue;
        }
        let result = if fix {
            interlock::with_hook_leases(repo_root, || {
                crate::sidequest_registry::mutate_profile_sidequests(&profile, |registry| {
                    if registry.sidequests.get(name) != Some(entry) {
                        return Err(crate::sidequest_registry::SidequestStoreError::Io {
                            path: PathBuf::from(&entry.path),
                            detail: "sidequest changed during cleanup; retry the audit".to_owned(),
                        });
                    }
                    repair_orphan(&context, &profile, entry, true).map_err(|detail| {
                        crate::sidequest_registry::SidequestStoreError::Io {
                            path: PathBuf::from(&entry.path),
                            detail,
                        }
                    })?;
                    registry.sidequests.remove(name);
                    Ok(())
                })
                .map_err(|error| interlock::GitInterlockError::Invalid(error.to_string()))?;
                Ok(())
            })
            .map_err(|error| error.to_string())
        } else {
            repair_orphan(&context, &profile, entry, false)
        };
        let path = Path::new(&entry.path);
        records.push(match result {
            Ok(()) if fix => fixed_record(
                "sidequest-root",
                Some("orphaned-sidequest"),
                &format!("removed merged sidequest residue for {name}"),
                "removed",
                Some(path),
                "removed",
            ),
            Ok(()) => record(
                "issue",
                "sidequest-root",
                false,
                Some("orphaned-sidequest"),
                &format!("merged sidequest {name} has reclaimable residue"),
                "run sd doctor fix",
                Some(path),
            ),
            Err(error) => {
                let mut retained = record(
                    if fix { "fix" } else { "issue" },
                    "sidequest-root",
                    false,
                    Some("orphaned-sidequest"),
                    &format!("retained sidequest {name}: {error}"),
                    "inspect retained sidequest data and ownership before cleanup",
                    Some(path),
                );
                if fix {
                    retained["fixStatus"] = Value::String("retained".to_owned());
                }
                retained
            }
        });
    }
    Check {
        name: "sidequest-root",
        ok: records.iter().all(|record| record["ok"] == true),
        detail: format!("{} local orphaned sidequest finding(s)", records.len()),
        hint: None,
        records,
    }
}

pub(super) fn repair_orphan(
    context: &RepoContext,
    profile: &Path,
    entry: &crate::sidequest_registry::SidequestEntry,
    fix: bool,
) -> Result<(), String> {
    let root = context
        .repository
        .info()
        .worktree
        .as_deref()
        .ok_or("missing repository worktree")?;
    let identity = workspace_init::read_repo_identity(root)
        .map_err(|error| error.to_string())?
        .map(|identity| identity.to_string());
    if identity.is_none() || entry.repo_identity != identity {
        return Err("a verified repository identity is required".to_owned());
    }
    for name in [&entry.name, &entry.wt_name, &entry.stream] {
        crate::workspace::validate_changelist_name(name).map_err(|error| error.to_string())?;
    }
    if entry.wt_name == "main" || entry.wt_name == context.worktree || entry.stream == "default" {
        return Err("the current worktree or default stream cannot be reclaimed".to_owned());
    }
    let path = Path::new(&entry.path);
    let expected = profile.join("sidequests").join(&entry.name);
    if !interlock::paths_equal(
        &interlock::normalize_path(path),
        &interlock::normalize_path(&expected),
    ) {
        return Err("sidequest path is outside its registered profile location".to_owned());
    }
    for directory in [
        profile.to_path_buf(),
        profile.join("sidequests"),
        path.to_path_buf(),
    ] {
        match fs::symlink_metadata(&directory) {
            Ok(metadata) if !metadata.file_type().is_dir() => {
                return Err(format!("unsafe directory at {}", directory.display()));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot inspect {}: {error}", directory.display())),
        }
    }
    let head = context
        .repository
        .info()
        .head
        .as_deref()
        .ok_or("missing repository HEAD")?;
    let merged = Oid::from_str(
        entry
            .merged_commit
            .as_deref()
            .ok_or("no verified merge receipt")?,
    )
    .map_err(|error| error.to_string())?;
    if !context
        .repository
        .is_ancestor(
            merged,
            Oid::from_str(head).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?
    {
        return Err("the merge receipt is not reachable from repository HEAD".to_owned());
    }
    let ledger = context.workspace.worktree_dir(&entry.wt_name);
    if let Some(reason) = ledger_cleanup_issue(&ledger)? {
        return Err(reason);
    }
    let (pending, _) = sidecar::read_pending(
        &ledger.join("pending.json"),
        crate::workspace::default_pending_state(String::new()),
    )
    .map_err(|error| error.to_string())?;
    if pending_has_work(&pending) {
        return Err("pending sidequest work requires recovery".to_owned());
    }
    let repository =
        crate::git_engine::open_native_repository(root).map_err(|error| error.to_string())?;
    let mut registered = false;
    for name in &repository.worktrees().map_err(|error| error.to_string())? {
        let name = name
            .map_err(|error| error.to_string())?
            .ok_or("invalid worktree name")?;
        let worktree = repository
            .find_worktree(name)
            .map_err(|error| error.to_string())?;
        if interlock::paths_equal(
            &interlock::normalize_path(worktree.path()),
            &interlock::normalize_path(path),
        ) {
            if !matches!(
                worktree.is_locked().map_err(|error| error.to_string())?,
                git2::WorktreeLockStatus::Unlocked
            ) {
                return Err("the sidequest Git worktree is locked".to_owned());
            }
            let admin = repository.commondir().join("worktrees").join(name);
            let child = crate::git_engine::open_native_repository(admin)
                .map_err(|error| error.to_string())?;
            let head = child.head().map_err(|error| error.to_string())?;
            let tip = head.peel_to_commit().map_err(|error| error.to_string())?;
            if head.is_branch()
                || !context
                    .repository
                    .is_ancestor(tip.id(), merged)
                    .map_err(|error| error.to_string())?
            {
                return Err("the sidequest has an attached branch or unmerged commits".to_owned());
            }
            let tree = tip.tree().map_err(|error| error.to_string())?;
            let index = child.index().map_err(|error| error.to_string())?;
            if child
                .diff_tree_to_index(Some(&tree), Some(&index), None)
                .map_err(|error| error.to_string())?
                .deltas()
                .next()
                .is_some()
            {
                return Err("the sidequest has staged Git index changes".to_owned());
            }
            registered = true;
        }
    }
    protect_selected_sidequest_hooks(&repository, root, path)?;
    validate_orphan_contents(path, registered)?;
    let stream_ref = crate::stream::named_ref(&entry.stream);
    let stream_tip = match repository.find_reference(&stream_ref) {
        Ok(reference) => {
            let tip = reference
                .target()
                .ok_or("sidequest stream ref is symbolic")?;
            if !context
                .repository
                .is_ancestor(tip, merged)
                .map_err(|error| error.to_string())?
            {
                return Err("the sidequest stream ref contains unmerged work".to_owned());
            }
            Some(tip)
        }
        Err(error) if error.code() == git2::ErrorCode::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    let streams_path = context.workspace.streams_path();
    let mut streams = read_json(&streams_path)?;
    let mut changed_streams = false;
    if let Some(state) = streams.as_mut() {
        let current = state["current"]
            .as_object()
            .ok_or("invalid current stream map")?;
        if state["schemaVersion"].as_u64() != Some(u64::from(crate::stream::STREAMS_SCHEMA_VERSION))
            || !state["streams"].is_object()
            || current.iter().any(|(name, stream)| {
                stream.as_str().is_none()
                    || (stream.as_str() == Some(&entry.stream) && name != &entry.wt_name)
            })
            || current
                .get(&entry.wt_name)
                .is_some_and(|stream| stream.as_str() != Some(&entry.stream))
        {
            return Err("sidequest stream metadata has an ambiguous or active binding".to_owned());
        }
        if let Some(tip) = state["streams"][&entry.stream]
            .get("tip")
            .filter(|tip| !tip.is_null())
        {
            let tip = Oid::from_str(tip.as_str().ok_or("invalid stream tip")?)
                .map_err(|error| error.to_string())?;
            if !context
                .repository
                .is_ancestor(tip, merged)
                .map_err(|error| error.to_string())?
            {
                return Err("sidequest stream metadata contains unmerged work".to_owned());
            }
        }
        changed_streams |= state["current"]
            .as_object_mut()
            .ok_or("invalid current stream map")?
            .remove(&entry.wt_name)
            .is_some();
        changed_streams |= state["streams"]
            .as_object_mut()
            .ok_or("invalid streams map")?
            .remove(&entry.stream)
            .is_some();
    }
    if !fix {
        return Ok(());
    }
    if registered {
        context
            .repository
            .worktree_remove_force(path)
            .map_err(|error| error.to_string())?;
    }
    match fs::symlink_metadata(path) {
        Ok(_) => fs::remove_dir_all(path)
            .map_err(|error| format!("cannot remove {}: {error}", path.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    if let Some(tip) = stream_tip {
        context
            .repository
            .delete_reference(&stream_ref, Some(tip))
            .map_err(|error| error.to_string())?;
    }
    if changed_streams {
        write_json(
            &streams_path,
            streams.as_ref().ok_or("missing stream store")?,
        )?;
    }
    Ok(())
}

pub(super) fn protect_selected_sidequest_hooks(
    repository: &git2::Repository,
    root: &Path,
    candidate: &Path,
) -> Result<(), String> {
    let mut roots = vec![root.to_path_buf()];
    for name in &repository.worktrees().map_err(|error| error.to_string())? {
        let name = name
            .map_err(|error| error.to_string())?
            .ok_or("invalid worktree name")?;
        roots.push(
            repository
                .find_worktree(name)
                .map_err(|error| error.to_string())?
                .path()
                .to_path_buf(),
        );
    }
    for root in roots {
        let child = match crate::git_engine::open_native_repository(&root) {
            Ok(child) => child,
            Err(error) if error.code() == git2::ErrorCode::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        let configured = match child
            .config()
            .map_err(|error| error.to_string())?
            .get_path("core.hooksPath")
        {
            Ok(path) => path,
            Err(error) if error.code() == git2::ErrorCode::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        let mut path = if configured.is_absolute() {
            configured
        } else {
            root.join(configured)
        };
        let mut visited = BTreeSet::new();
        loop {
            let normalized = interlock::normalize_path(&path);
            let actual = fs::canonicalize(&path).unwrap_or_else(|_| normalized.clone());
            let candidate_actual = fs::canonicalize(candidate)
                .unwrap_or_else(|_| interlock::normalize_path(candidate));
            if normalized
                .ancestors()
                .any(|parent| interlock::paths_equal(parent, candidate))
                || actual
                    .ancestors()
                    .any(|parent| interlock::paths_equal(parent, &candidate_actual))
            {
                return Err("a selected Git hook dispatcher still uses the sidequest".to_owned());
            }
            let Some(owner) = interlock::managed_hooks_owner(&path) else {
                break;
            };
            if !visited.insert(crate::workspace::normalize_workspace_path(
                &normalized.to_string_lossy(),
            )) {
                return Err("a selected hook chain contains a cycle".to_owned());
            }
            let provenance = crate::interlock_meta::read_interlock_provenance(
                &owner.join(".sd").join("git-hooks-meta.json"),
            )
            .map_err(|error| error.to_string())?;
            if !interlock::valid_provenance(
                &provenance,
                &owner,
                &owner.join(".sd").join("git-hooks"),
            ) {
                return Err("a selected hook chain has unverified provenance".to_owned());
            }
            path = interlock::provenance_prior_path(&provenance, &owner);
        }
    }
    Ok(())
}

pub(super) fn validate_orphan_contents(root: &Path, registered: bool) -> Result<(), String> {
    let mut directories = vec![root.to_path_buf()];
    let mut has_hooks = false;
    while let Some(directory) = directories.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && directory == root => {
                continue
            }
            Err(error) => return Err(format!("cannot inspect {}: {error}", directory.display())),
        };
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            if kind.is_dir()
                && (matches!(relative.as_str(), ".sd" | ".sd/git-hooks")
                    || relative.strip_prefix(".sd/git-hooks/").is_some_and(|name| {
                        !name.contains('/') && interlock::is_generation_dir_name(name)
                    }))
            {
                directories.push(path);
                continue;
            }
            if !kind.is_file() {
                return Err(format!("unverified sidequest data at {}", path.display()));
            }
            let hook_file_name =
                relative.strip_prefix(".sd/git-hooks/").and_then(|rest| {
                    match rest.split_once('/') {
                        Some((gen_dir, file))
                            if interlock::is_generation_dir_name(gen_dir)
                                && !file.contains('/') =>
                        {
                            Some(file)
                        }
                        None => Some(rest),
                        _ => None,
                    }
                });
            match relative.as_str() {
                ".git" if registered => {}
                ".sd/git-hooks-meta.json" => has_hooks = true,
                ".sd/git-hooks/.lock"
                    if entry.metadata().map_err(|error| error.to_string())?.len() == 0 => {}
                _ if hook_file_name == Some("prior.path") => has_hooks = true,
                _ if matches!(
                    hook_file_name,
                    Some("pre-commit" | "reference-transaction" | "pre-push")
                ) =>
                {
                    let (verb, guidance) = if hook_file_name == Some("pre-push") {
                        ("push", "sd push")
                    } else {
                        ("commit", "sd submit")
                    };
                    if fs::read_to_string(&path).map_err(|error| error.to_string())?
                        != interlock::hook_body(verb, guidance)
                    {
                        return Err(format!("unverified hook content at {}", path.display()));
                    }
                    has_hooks = true;
                }
                _ => return Err(format!("unverified sidequest data at {}", path.display())),
            }
        }
    }
    if has_hooks {
        let hooks = root.join(".sd").join("git-hooks");
        let provenance = crate::interlock_meta::read_interlock_provenance(
            &root.join(".sd").join("git-hooks-meta.json"),
        )
        .map_err(|error| error.to_string())?;
        if !interlock::valid_provenance(&provenance, root, &hooks) {
            return Err("sidequest hook provenance is not authentic".to_owned());
        }
        let pointer = provenance.resolved_managed_path.join("prior.path");
        match fs::read_to_string(&pointer) {
            Ok(pointer)
                if interlock::paths_equal(
                    Path::new(pointer.trim_end()),
                    &interlock::provenance_prior_path(&provenance, root),
                ) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err("sidequest prior hook pointer is not authentic".to_owned()),
        }
    }
    Ok(())
}
