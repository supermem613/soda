use super::*;

pub(super) fn inspect_repository(
    repository: &GitRepository,
    repo_root: &Path,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let _sample = crate::perf::sample("hook:inspect-interlock");
    let inspection = inspect_repository_hooks(repository, repo_root)?;
    let workspace = WorkspacePaths::from_repo_root(repo_root);
    let metadata_path = workspace.git_interlock_meta_path();
    require_regular_hook_path(&metadata_path, false)?;
    match read_interlock_provenance(&metadata_path) {
        Ok(provenance) => {
            if !valid_provenance(&provenance, repo_root, &workspace.git_interlock_hooks_dir()) {
                return Err(GitInterlockError::Invalid(format!(
                    "invalid Git interlock provenance at {}",
                    metadata_path.display()
                )));
            }
            let prior = if provenance.prior_hooks_path.is_empty() {
                String::new()
            } else {
                slash_path(&provenance_prior_path(&provenance, repo_root))
            };
            require_regular_hook_path(&provenance.resolved_managed_path.join("prior.path"), false)?;
            validate_rebind_prior_pointer(&provenance.resolved_managed_path, &prior)?;
        }
        Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            if legacy_hooks_dir_with_repository(repository, repo_root)?.is_some() {
                return Err(GitInterlockError::Invalid(format!(
                    "legacy Git interlock without provenance at {} is unsupported; run `sd doctor fix` to migrate",
                    metadata_path.display()
                )));
            }
            let explicitly_disabled = inspection.is_managed && inspection.developer_disabled;
            if !explicitly_disabled {
                preflight_managed_installation_provenance(&workspace)?;
            }
        }
        Err(error) => return Err(error.into()),
    }
    Ok(inspection)
}

pub(super) fn require_regular_hook_path(
    path: &Path,
    directory: bool,
) -> Result<(), GitInterlockError> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if metadata.file_type().is_symlink()
                || (directory && !metadata.is_dir())
                || (!directory && !metadata.is_file()) =>
        {
            Err(GitInterlockError::Invalid(format!(
                "Git interlock path must be a non-redirected {}: {}",
                if directory { "directory" } else { "file" },
                path.display()
            )))
        }
        Ok(_) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

pub(super) fn non_redirected_directory(
    path: &Path,
    missing_ok: bool,
) -> Result<bool, GitInterlockError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(true),
        Ok(_) => Err(GitInterlockError::Invalid(format!(
            "Git interlock path must be a non-redirected directory: {}",
            path.display()
        ))),
        Err(source) if source.kind() == io::ErrorKind::NotFound && missing_ok => Ok(false),
        Err(source) => Err(io_error(path, source)),
    }
}

pub(super) fn provenance_record_missing(path: &Path) -> Result<bool, GitInterlockError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(false),
        Ok(_) => Err(GitInterlockError::Invalid(format!(
            "Git interlock provenance must be a non-redirected regular file: {}",
            path.display()
        ))),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(source) => Err(io_error(path, source)),
    }
}

#[derive(Clone, Copy)]
pub(super) enum LegacyHookDirExpectation<'a> {
    Optional,
    FlatOwner,
    ActiveGeneration(&'a Path),
    DetachedOwner,
}

pub(super) fn legacy_hook_directory_healthy(
    hooks_dir: &Path,
    expectation: LegacyHookDirExpectation<'_>,
) -> Result<Option<bool>, GitInterlockError> {
    if !non_redirected_directory(hooks_dir, true)? {
        return Ok(None);
    }

    let mut entries = std::collections::BTreeSet::new();
    let mut eligible = true;
    let mut matching_bodies = true;
    let mut saw_active_generation = false;
    let mut saw_healthy_generation = false;
    for entry in fs::read_dir(hooks_dir).map_err(|source| io_error(hooks_dir, source))? {
        let entry = entry.map_err(|source| io_error(hooks_dir, source))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|source| io_error(&path, source))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            if !file_type.is_file() {
                return Err(GitInterlockError::Invalid(format!(
                    "Git interlock guard must be a non-redirected regular file: {}",
                    path.display()
                )));
            }
            eligible = false;
            continue;
        };
        if file_type.is_dir() && is_generation_dir_name(&name) {
            let child_expectation = match expectation {
                LegacyHookDirExpectation::ActiveGeneration(active) => {
                    if paths_equal(&normalize_path(&path), active) {
                        saw_active_generation = true;
                        LegacyHookDirExpectation::FlatOwner
                    } else {
                        LegacyHookDirExpectation::Optional
                    }
                }
                LegacyHookDirExpectation::DetachedOwner => LegacyHookDirExpectation::FlatOwner,
                LegacyHookDirExpectation::FlatOwner | LegacyHookDirExpectation::Optional => {
                    LegacyHookDirExpectation::Optional
                }
            };
            if legacy_hook_directory_healthy(&path, child_expectation)?.unwrap_or(false) {
                saw_healthy_generation = true;
            } else {
                eligible = false;
            }
            continue;
        }
        if !file_type.is_file() {
            return Err(GitInterlockError::Invalid(format!(
                "Git interlock guard must be a non-redirected regular file: {}",
                path.display()
            )));
        }
        entries.insert(name.clone());
        if name == "prior.path" || name == ".developer-disabled" || name == ".disabled" {
            eligible = false;
        } else if name == ".lock" || name == ".lock.owner" {
            continue;
        } else if REQUIRED_HOOKS
            .iter()
            .any(|(required_name, _, _)| *required_name == name)
        {
            let body = fs::read_to_string(&path).map_err(|source| io_error(&path, source))?;
            if !is_any_managed_hook_body(&name, &body) {
                matching_bodies = false;
            }
        } else {
            eligible = false;
        }
    }

    let hook_count = REQUIRED_HOOKS
        .iter()
        .filter(|(name, _, _)| entries.contains(*name))
        .count();
    let all_hooks = hook_count == REQUIRED_HOOKS.len() && matching_bodies;
    let healthy = eligible
        && match expectation {
            LegacyHookDirExpectation::ActiveGeneration(_) => {
                saw_active_generation && (hook_count == 0 || all_hooks)
            }
            LegacyHookDirExpectation::FlatOwner => all_hooks,
            LegacyHookDirExpectation::DetachedOwner => {
                all_hooks || (hook_count == 0 && saw_healthy_generation)
            }
            LegacyHookDirExpectation::Optional => hook_count == 0 || all_hooks,
        };
    Ok(Some(healthy))
}

pub(super) fn inspect_repository_hooks(
    repository: &GitRepository,
    repo_root: &Path,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let workspace = WorkspacePaths::from_repo_root(repo_root);
    let local_hooks_dir = workspace.git_interlock_hooks_dir();
    require_regular_hook_path(&local_hooks_dir, true)?;
    let local_hooks_abs = absolute_path_without_io(&local_hooks_dir);
    let configured_value = repository.local_config_value("core.hooksPath")?;
    let configured_hooks_path = configured_value.clone().map(PathBuf::from);
    let configured_normalized = configured_value
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(|value| normalize_configured_path(repo_root, value));
    let is_managed = configured_normalized
        .as_deref()
        .is_some_and(|configured| is_managed_hooks_path_for(configured, &local_hooks_abs));
    let hooks_dir = if is_managed {
        configured_normalized
            .clone()
            .unwrap_or(local_hooks_dir.clone())
    } else if let Ok(metadata) = read_interlock_provenance(&workspace.git_interlock_meta_path()) {
        if valid_metadata(&metadata, repo_root, &local_hooks_abs) {
            normalize_path(&metadata.resolved_managed_path)
        } else {
            local_hooks_dir.clone()
        }
    } else {
        local_hooks_dir.clone()
    };
    require_regular_hook_path(&hooks_dir, true)?;

    let mut hooks = Vec::with_capacity(REQUIRED_HOOKS.len());
    for (name, _, _) in REQUIRED_HOOKS {
        let path = hooks_dir.join(name);
        require_regular_hook_path(&path, false)?;
        let body = match fs::read_to_string(&path) {
            Ok(body) => Some(body),
            Err(source) if source.kind() == io::ErrorKind::NotFound => None,
            Err(source) => return Err(io_error(&path, source)),
        };
        hooks.push(GitInterlockHookInspection {
            name: name.to_owned(),
            path,
            exists: body.is_some(),
            matches: body
                .as_deref()
                .is_some_and(|body| body == hook_body_for(name)),
        });
    }

    let developer_disabled = developer_disabled_state(&local_hooks_dir)?;
    if !paths_equal(&hooks_dir, &local_hooks_abs) {
        reject_legacy_disabled_marker(&hooks_dir)?;
    }
    let missing_hooks = hooks
        .iter()
        .filter(|hook| !hook.exists)
        .map(|hook| hook.name.clone())
        .collect::<Vec<_>>();
    let stale_hooks = hooks
        .iter()
        .filter(|hook| hook.exists && !hook.matches)
        .map(|hook| hook.name.clone())
        .collect::<Vec<_>>();

    let shared_protection = if is_managed {
        false
    } else if let Some(configured) = configured_value.as_deref() {
        shared_baseline_protection(repository, repo_root, configured)?
    } else {
        false
    };
    let status = if developer_disabled.disabled {
        GitInterlockStatus::DeveloperDisabled
    } else if configured_value.as_deref().is_none_or(str::is_empty) {
        GitInterlockStatus::MissingCoreHooksPath
    } else if !is_managed && !shared_protection {
        GitInterlockStatus::UserOwnedHooksPath
    } else if !missing_hooks.is_empty() || !stale_hooks.is_empty() {
        GitInterlockStatus::MissingStaleManagedHooks
    } else {
        GitInterlockStatus::Healthy
    };
    let healthy = status == GitInterlockStatus::Healthy;

    Ok(GitInterlockInspection {
        repo_root: repo_root.to_path_buf(),
        workspace_dir: workspace.root().to_path_buf(),
        hooks_dir,
        configured_hooks_path,
        is_managed,
        installed: healthy,
        healthy,
        status,
        developer_disabled: developer_disabled.disabled,
        developer_disabled_reason: developer_disabled.reason,
        missing_hooks,
        stale_hooks,
        hooks,
    })
}

pub(super) fn shared_baseline_protection(
    repository: &GitRepository,
    root: &Path,
    configured: &str,
) -> Result<bool, GitInterlockError> {
    let workspace = WorkspacePaths::from_repo_root(root);
    let own = match read_interlock_provenance(&workspace.git_interlock_meta_path()) {
        Ok(metadata) => metadata,
        Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            return Ok(false)
        }
        Err(error) => return Err(error.into()),
    };
    if !valid_metadata(&own, root, &workspace.git_interlock_hooks_dir()) {
        return Err(GitInterlockError::Invalid(
            "invalid fresh-baseline provenance".to_owned(),
        ));
    }
    let configured = normalize_configured_path(root, configured);
    let Some(owner_path) = managed_hooks_owner(&configured) else {
        return Ok(false);
    };
    let Some(owner) =
        repository.find_worktree_at(|path| paths_equal(&normalize_path(path), &owner_path))?
    else {
        return Ok(false);
    };
    let owner_workspace = WorkspacePaths::from_repo_root(&owner.path);
    let owner_metadata = read_interlock_provenance(&owner_workspace.git_interlock_meta_path())?;
    if !valid_metadata(
        &owner_metadata,
        &owner.path,
        &owner_workspace.git_interlock_hooks_dir(),
    ) || !paths_equal(
        &normalize_path(&owner_metadata.resolved_managed_path),
        &configured,
    ) {
        return Err(GitInterlockError::Invalid(
            "shared managed hooks do not have matching authenticated fresh baselines".to_owned(),
        ));
    }
    let own_prior =
        resolve_prior_hooks_policy_with_repository(repository, root, &own.prior_hooks_path, true)?
            .0;
    let owner_prior = resolve_prior_hooks_policy_with_repository(
        repository,
        &owner.path,
        &slash_path(&configured),
        true,
    )?
    .0;
    for (metadata, metadata_root) in [(&own, root), (&owner_metadata, owner.path.as_path())] {
        let pointer = metadata.resolved_managed_path.join("prior.path");
        if metadata.prior_hooks_path.is_empty() {
            match fs::symlink_metadata(&pointer) {
                Err(source) if source.kind() == io::ErrorKind::NotFound => {}
                Err(source) => return Err(io_error(&pointer, source)),
                Ok(_) => {
                    return Err(GitInterlockError::Invalid(format!(
                        "unexpected fresh-baseline prior pointer: {}",
                        pointer.display()
                    )));
                }
            }
        } else {
            let contents =
                fs::read_to_string(&pointer).map_err(|source| io_error(&pointer, source))?;
            if !paths_equal(
                Path::new(contents.trim_end_matches(['\r', '\n'])),
                &provenance_prior_path(metadata, metadata_root),
            ) {
                return Err(GitInterlockError::Invalid(format!(
                    "invalid fresh-baseline prior pointer: {}",
                    pointer.display()
                )));
            }
        }
    }
    if !paths_equal(&own_prior, &owner_prior) {
        return Ok(false);
    }
    if developer_disabled_state(&owner_workspace.git_interlock_hooks_dir())?.disabled {
        return Ok(false);
    }
    for (name, blocked_verb, guidance) in REQUIRED_HOOKS {
        let path = configured.join(name);
        if fs::read_to_string(&path).map_err(|source| io_error(&path, source))?
            != hook_body(blocked_verb, guidance)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn inspect_developer_git_interlock_at(
    repo_root: &Path,
) -> Result<GitInterlockDeveloperInspection, GitInterlockError> {
    let hooks_dir = WorkspacePaths::from_repo_root(repo_root).git_interlock_hooks_dir();
    let state = developer_disabled_state(&hooks_dir)?;
    let marker_path = state
        .disabled
        .then(|| hooks_dir.join(".developer-disabled"));
    Ok(GitInterlockDeveloperInspection {
        repo_root: repo_root.to_path_buf(),
        hooks_dir,
        disabled: state.disabled,
        reason: state.reason,
        marker_path,
    })
}

pub(super) fn hook_body_for(name: &str) -> String {
    REQUIRED_HOOKS
        .iter()
        .find(|(required_name, _, _)| *required_name == name)
        .map(|(_, blocked_verb, guidance)| hook_body(blocked_verb, guidance))
        .unwrap_or_default()
}

pub(super) fn is_any_managed_hook_body(name: &str, body: &str) -> bool {
    if body == hook_body_for(name) {
        return true;
    }
    REQUIRED_HOOKS
        .iter()
        .find(|(required_name, _, _)| *required_name == name)
        .is_some_and(|(_, blocked_verb, guidance)| {
            let legacy = legacy_flat_hook_body(blocked_verb, guidance);
            let legacy_with_disabled = with_legacy_disabled_check(&legacy);
            let legacy_v1_old = legacy_v1_old_flat_hook_body(blocked_verb, guidance);
            let legacy_v1_old_with_disabled = with_legacy_disabled_check(&legacy_v1_old);
            body == legacy
                || body == legacy_with_disabled
                || body == legacy_v1_old
                || body == legacy_v1_old_with_disabled
        })
}

fn with_legacy_disabled_check(body: &str) -> String {
    body.replace(
        "if [ -f \"$hook_dir/.developer-disabled\" ]; then",
        "if [ -f \"$hook_dir/.developer-disabled\" ] || [ -f \"$hook_dir/.disabled\" ]; then",
    )
}

pub(crate) fn resolve_adopted_prior_hooks_path(
    repository: &GitRepository,
    repository_root: &Path,
    configured: &str,
) -> Result<String, GitInterlockError> {
    let (_, adoption_override) =
        resolve_prior_hooks_policy_with_repository(repository, repository_root, configured, false)?;
    Ok(adoption_override.map_or_else(|| configured.to_owned(), |path| slash_path(&path)))
}

pub(crate) fn resolve_prior_hooks_policy(
    repository_root: &Path,
    configured: &str,
    verify_dispatchers: bool,
) -> Result<(PathBuf, Option<PathBuf>), GitInterlockError> {
    if !configured.is_empty() {
        // A user-owned path needs no repository.
        let prior = normalize_path(&super::raw_configured_path(
            repository_root,
            Path::new(configured),
        )?);
        if managed_hooks_owner(&prior).is_none() {
            return Ok((prior, None));
        }
    }
    resolve_prior_hooks_policy_with_repository(
        &GitRepository::discover(repository_root)?,
        repository_root,
        configured,
        verify_dispatchers,
    )
}

/// `repository` can be any worktree of the repository that holds `repository_root`, because only
/// shared Git data is read from it.
fn resolve_prior_hooks_policy_with_repository(
    repository: &GitRepository,
    repository_root: &Path,
    configured: &str,
    verify_dispatchers: bool,
) -> Result<(PathBuf, Option<PathBuf>), GitInterlockError> {
    let default_hooks = repository.info().common_git_dir.join("hooks");
    let mut prior = if configured.is_empty() {
        default_hooks.clone()
    } else {
        normalize_path(&super::raw_configured_path(
            repository_root,
            Path::new(configured),
        )?)
    };
    let mut visited = std::collections::BTreeSet::new();
    let mut selecting_prior = true;
    let mut adoption_override = None;
    loop {
        let Some(owner_root) = managed_hooks_owner(&prior) else {
            return Ok((prior, adoption_override));
        };
        if !visited.insert(path_key(&prior)) {
            return Err(GitInterlockError::Invalid(
                "managed-hook cycle: cyclic Git interlock prior hooks path".to_owned(),
            ));
        }
        let owner_workspace = WorkspacePaths::from_repo_root(&owner_root);
        let Some(owner) =
            repository.find_worktree_at(|path| paths_equal(&normalize_path(path), &owner_root))?
        else {
            return Err(GitInterlockError::Invalid(format!(
                    "managed prior hooks belong to another Git workspace at {}; select a user-hook baseline with `sd doctor fix -p <directory> -o <new-external-backup>`",
                    owner_root.display()
                )));
        };
        let metadata_path = owner_workspace.git_interlock_meta_path();
        for directory in [
            owner_workspace.root().to_path_buf(),
            owner_workspace.git_interlock_hooks_dir(),
        ] {
            let metadata = fs::symlink_metadata(&directory).map_err(|source| {
                if source.kind() == io::ErrorKind::NotFound {
                    GitInterlockError::Invalid(format!(
                        "missing Git interlock provenance at {}; restore the original provenance before adopting or repairing managed hooks (or run `sd doctor fix` if managed hooks are empty)",
                        metadata_path.display()
                    ))
                } else {
                    io_error(&directory, source)
                }
            })?;
            if !metadata.file_type().is_dir() {
                return Err(GitInterlockError::Invalid(format!(
                    "unsafe managed dispatcher directory: {}",
                    directory.display()
                )));
            }
        }
        let file = fs::symlink_metadata(&metadata_path).map_err(|source| {
            if source.kind() == io::ErrorKind::NotFound {
                GitInterlockError::Invalid(format!(
                    "missing Git interlock provenance at {}; restore the original provenance before adopting or repairing managed hooks (or run `sd doctor fix` if managed hooks are empty)",
                    metadata_path.display()
                ))
            } else {
                io_error(&metadata_path, source)
            }
        })?;
        if !file.file_type().is_file() {
            return Err(GitInterlockError::Invalid(format!(
                "unsafe Git interlock provenance file: {}",
                metadata_path.display()
            )));
        }
        let metadata = match read_interlock_provenance(&metadata_path) {
            Ok(metadata) => metadata,
            Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                return Err(GitInterlockError::Invalid(format!(
                    "missing Git interlock provenance at {}; restore the original provenance before adopting or repairing managed hooks (or run `sd doctor fix` if managed hooks are empty)",
                    metadata_path.display()
                )))
            }
            Err(error) => {
                return Err(GitInterlockError::Invalid(format!(
                    "invalid Git interlock provenance at {}: {error}",
                    metadata_path.display()
                )))
            }
        };
        if !valid_provenance(
            &metadata,
            &owner_root,
            &owner_workspace.git_interlock_hooks_dir(),
        ) {
            return Err(GitInterlockError::Invalid(format!(
                "invalid Git interlock provenance at {}",
                metadata_path.display()
            )));
        }
        let active_dir = normalize_path(&metadata.resolved_managed_path);
        if verify_dispatchers {
            if developer_disabled_state(&owner_workspace.git_interlock_hooks_dir())?.disabled {
                return Err(GitInterlockError::Invalid(format!(
                    "managed prior hooks are developer-disabled: {}",
                    prior.display()
                )));
            }
            for (name, blocked_verb, guidance) in REQUIRED_HOOKS {
                let path = active_dir.join(name);
                require_regular_hook_path(&path, false)?;
                let body = fs::read_to_string(&path).map_err(|source| io_error(&path, source))?;
                if body != hook_body(blocked_verb, guidance) {
                    return Err(GitInterlockError::Invalid(format!(
                        "invalid managed prior hook: {}",
                        path.display()
                    )));
                }
            }
        }
        let pointer_path = active_dir.join("prior.path");
        let resolved = if metadata.prior_hooks_path.is_empty() {
            default_hooks.clone()
        } else {
            provenance_prior_path(&metadata, &owner_root)
        };
        match fs::symlink_metadata(&pointer_path) {
            Ok(file) if file.file_type().is_file() && !metadata.prior_hooks_path.is_empty() => {
                let pointer = fs::read_to_string(&pointer_path)
                    .map_err(|source| io_error(&pointer_path, source))?;
                let pointer = pointer
                    .strip_suffix("\r\n")
                    .or_else(|| pointer.strip_suffix('\n'))
                    .unwrap_or(&pointer);
                if !paths_equal(Path::new(pointer), &resolved) {
                    return Err(GitInterlockError::Invalid(format!(
                        "invalid Git interlock prior-hook pointer at {}",
                        pointer_path.display()
                    )));
                }
            }
            Ok(_) => {
                return Err(GitInterlockError::Invalid(format!(
                    "unsafe or inconsistent Git interlock prior pointer: {}",
                    pointer_path.display()
                )))
            }
            Err(source)
                if source.kind() == io::ErrorKind::NotFound
                    && metadata.prior_hooks_path.is_empty() => {}
            Err(source) => {
                return Err(io_error(&pointer_path, source));
            }
        }
        // Detached sidequests can be pruned independently. Stop changing the
        // adopted path at the first stable dispatcher, but validate the entire chain.
        let detached_link = owner.detached
            && repository
                .info()
                .common_git_dir
                .parent()
                .is_some_and(|main| !same_worktree_path(main, &owner_root));
        selecting_prior &= detached_link || metadata.scope == "doctor-fresh-baseline-recovery";
        if selecting_prior {
            adoption_override = Some(resolved.clone());
        }
        prior = resolved;
    }
}

pub(super) fn path_key(path: &Path) -> String {
    let value = slash_path(path);
    if cfg!(windows) {
        value.to_ascii_lowercase()
    } else {
        value
    }
}

pub(super) struct GenerationPublishSpec<'a> {
    pub(super) prior_hooks_path: &'a str,
    pub(super) resolved_prior_pointer: Option<&'a Path>,
    pub(super) scope: &'a str,
    pub(super) generation: u64,
    pub(super) captured_at: Option<String>,
    pub(super) update_config: bool,
}

pub(super) fn publish_hook_generation(
    root: &Path,
    spec: GenerationPublishSpec<'_>,
) -> Result<InterlockMetadata, GitInterlockError> {
    let _sample = crate::perf::sample("hook:write-files");
    let workspace = WorkspacePaths::from_repo_root(root);
    let hooks_root = workspace.git_interlock_hooks_dir();
    require_regular_hook_path(&hooks_root, true)?;
    fs::create_dir_all(&hooks_root).map_err(|source| io_error(&hooks_root, source))?;

    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let gen_name = format!("gen-{}-{}", spec.generation, &nonce[..8]);
    let gen_dir = hooks_root.join(&gen_name);
    fs::create_dir(&gen_dir).map_err(|source| io_error(&gen_dir, source))?;

    let stage_result = (|| -> Result<InterlockMetadata, GitInterlockError> {
        for (name, blocked_verb, guidance) in REQUIRED_HOOKS {
            write_managed_hook_atomic(&gen_dir, name, &hook_body(blocked_verb, guidance))?;
        }
        if let Some(prior_pointer) = spec.resolved_prior_pointer {
            write_text_atomic(
                &gen_dir,
                "prior.path",
                &format!("{}\n", slash_path(prior_pointer)),
                false,
            )?;
        }
        let resolved_managed_path = absolute_path(&gen_dir)?;
        let current_config = slash_path(&resolved_managed_path);
        let captured_at = match spec.captured_at {
            Some(timestamp) => timestamp,
            None => captured_at()?,
        };
        Ok(InterlockMetadata {
            version: 1,
            restoration_token: restoration_token(
                spec.prior_hooks_path,
                &resolved_managed_path,
                spec.scope,
                spec.generation,
                &captured_at,
                &current_config,
            ),
            prior_hooks_path: spec.prior_hooks_path.to_owned(),
            resolved_managed_path,
            repository_root: root.to_path_buf(),
            scope: spec.scope.to_owned(),
            generation: spec.generation,
            captured_at,
            current_config,
        })
    })();

    let metadata = match stage_result {
        Ok(metadata) => metadata,
        Err(error) => {
            let _ = fs::remove_dir_all(&gen_dir);
            return Err(error);
        }
    };

    let metadata_path = workspace.git_interlock_meta_path();
    let previous_metadata = match fs::read(&metadata_path) {
        Ok(bytes) => Some(bytes),
        Err(source) if source.kind() == io::ErrorKind::NotFound => None,
        Err(source) => {
            let _ = fs::remove_dir_all(&gen_dir);
            return Err(io_error(&metadata_path, source));
        }
    };

    if let Err(error) = write_interlock_meta(&metadata_path, &metadata) {
        let _ = fs::remove_dir_all(&gen_dir);
        return Err(error.into());
    }

    if spec.update_config {
        if let Err(error) = set_effective_hooks_path(root, &metadata.current_config) {
            if let Some(previous) = previous_metadata {
                let _ = write_bytes_atomic(&metadata_path, &previous);
            } else {
                let _ = fs::remove_file(&metadata_path);
            }
            let _ = fs::remove_dir_all(&gen_dir);
            return Err(error);
        }
    }

    best_effort_prune_superseded_generations(&hooks_root, &gen_name);
    Ok(metadata)
}

pub(super) fn best_effort_prune_superseded_generations(hooks_root: &Path, keep_gen_name: &str) {
    let Ok(entries) = fs::read_dir(hooks_root) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name == keep_gen_name {
            continue;
        }
        let path = entry.path();
        if is_generation_dir_name(&name) {
            let _ = fs::remove_dir_all(&path);
        } else if name == "prior.path"
            || (REQUIRED_HOOKS
                .iter()
                .any(|(required, _, _)| *required == name)
                && fs::read_to_string(&path)
                    .ok()
                    .is_some_and(|body| is_any_managed_hook_body(&name, &body)))
        {
            let _ = fs::remove_file(&path);
        }
    }
}

pub(crate) fn install_fresh_baseline(
    repository_root: &Path,
    baseline: &Path,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let (repository, root) = open_repository(repository_root)?;
    let baseline_metadata =
        fs::symlink_metadata(baseline).map_err(|source| io_error(baseline, source))?;
    if baseline_metadata.file_type().is_symlink() || !baseline_metadata.file_type().is_dir() {
        return Err(GitInterlockError::Invalid(format!(
            "baseline must be an accessible non-symlink user-hook directory: {}",
            baseline.display()
        )));
    }
    let workspace = WorkspacePaths::from_repo_root(&root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    match fs::symlink_metadata(&hooks_dir) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() => {
            return Err(GitInterlockError::Invalid(format!(
                "unsafe managed-hook directory {}",
                hooks_dir.display()
            )));
        }
        Ok(_) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(&hooks_dir, source)),
    }
    let disabled = developer_disabled_state(&hooks_dir)?;
    if disabled.disabled {
        return Err(GitInterlockError::Invalid(format!(
            "developer-disabled hooks cannot be recovered without changing the bypass marker at {}",
            hooks_dir.display()
        )));
    }
    let abs_baseline = absolute_path(baseline)?;
    let prior = slash_path(&abs_baseline);
    let generation = match read_interlock_provenance(&workspace.git_interlock_meta_path()) {
        Ok(existing) => existing.generation.saturating_add(1),
        Err(_) => 1,
    };
    publish_hook_generation(
        &root,
        GenerationPublishSpec {
            prior_hooks_path: &prior,
            resolved_prior_pointer: Some(&abs_baseline),
            scope: "doctor-fresh-baseline-recovery",
            generation,
            captured_at: None,
            update_config: true,
        },
    )?;
    inspect_repository(&repository, &root)
}

pub(crate) fn valid_provenance(
    metadata: &InterlockMetadata,
    repo_root: &Path,
    managed_path: &Path,
) -> bool {
    valid_metadata(metadata, repo_root, managed_path)
}

pub(super) fn valid_provenance_for_doctor(
    metadata: &InterlockProvenance,
    repo_root: &Path,
    managed_path: &Path,
) -> bool {
    match metadata {
        InterlockProvenance::Native(metadata) => valid_metadata(metadata, repo_root, managed_path),
        InterlockProvenance::Legacy(metadata) => {
            valid_legacy_metadata(metadata, repo_root, managed_path)
        }
    }
}

pub(super) fn valid_legacy_metadata(
    metadata: &LegacyInterlockMetadata,
    repo_root: &Path,
    managed_path: &Path,
) -> bool {
    let resolved_prior = resolve_legacy_path(repo_root, &metadata.prior_hooks_path);
    let configured_managed = resolve_legacy_path(repo_root, &metadata.current_config);
    if metadata.version != 1
        || metadata.generation == 0
        || metadata.captured_at.is_empty()
        || metadata.scope != "install-adopt-prior-hooks"
        || !paths_equal(
            &resolved_prior,
            &normalize_path(Path::new(&metadata.resolved_prior_path)),
        )
        || !is_managed_hooks_path_for(&configured_managed, managed_path)
    {
        return false;
    }
    let generation = metadata.generation.to_string();
    let values = [
        metadata.prior_hooks_path.as_str(),
        metadata.resolved_prior_path.as_str(),
        metadata.scope.as_str(),
        generation.as_str(),
        metadata.captured_at.as_str(),
        metadata.current_config.as_str(),
    ];
    let token = Sha256::digest(values.join("\0").as_bytes());
    let token: String = token.iter().map(|byte| format!("{byte:02x}")).collect();
    token == metadata.restoration_token
}

pub(crate) fn provenance_prior_path(metadata: &InterlockMetadata, repo_root: &Path) -> PathBuf {
    resolve_legacy_path(repo_root, &metadata.prior_hooks_path)
}

pub(super) fn provenance_prior_path_for_doctor(
    metadata: &InterlockProvenance,
    repo_root: &Path,
) -> PathBuf {
    match metadata {
        InterlockProvenance::Native(metadata) => {
            resolve_legacy_path(repo_root, &metadata.prior_hooks_path)
        }
        InterlockProvenance::Legacy(metadata) => PathBuf::from(&metadata.resolved_prior_path),
    }
}

pub(super) fn resolve_legacy_path(repo_root: &Path, configured: &str) -> PathBuf {
    normalize_configured_path(repo_root, configured)
}

pub(super) fn valid_metadata(
    metadata: &InterlockMetadata,
    repo_root: &Path,
    managed_path: &Path,
) -> bool {
    if metadata.version != 1
        || !paths_equal(
            &normalize_path(&metadata.repository_root),
            &normalize_path(repo_root),
        )
        || !is_managed_hooks_path_for(&metadata.resolved_managed_path, managed_path)
        || !paths_equal(
            &normalize_path(Path::new(&metadata.current_config)),
            &normalize_path(&metadata.resolved_managed_path),
        )
        || !matches!(
            metadata.scope.as_str(),
            "install-adopt-prior-hooks" | "doctor-fresh-baseline-recovery"
        )
        || metadata.generation == 0
    {
        return false;
    }

    restoration_token(
        &metadata.prior_hooks_path,
        &metadata.resolved_managed_path,
        &metadata.scope,
        metadata.generation,
        &metadata.captured_at,
        &metadata.current_config,
    ) == metadata.restoration_token
}

pub(super) fn reject_legacy_disabled_marker(hooks_dir: &Path) -> Result<(), GitInterlockError> {
    let legacy_marker = hooks_dir.join(".disabled");
    match fs::symlink_metadata(&legacy_marker) {
        Ok(_) => Err(GitInterlockError::Invalid(format!(
            "legacy Git interlock marker {} is unsupported; run `sd doctor fix` to migrate",
            legacy_marker.display()
        ))),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(&legacy_marker, source)),
    }
}

pub(super) fn developer_disabled_state(
    hooks_dir: &Path,
) -> Result<DeveloperDisabledState, GitInterlockError> {
    reject_legacy_disabled_marker(hooks_dir)?;
    let developer_marker = hooks_dir.join(".developer-disabled");
    match fs::metadata(&developer_marker) {
        Ok(_) => {
            let reason = fs::read_to_string(&developer_marker)
                .map_err(|source| io_error(&developer_marker, source))?;
            Ok(DeveloperDisabledState {
                disabled: true,
                reason: (!reason.trim().is_empty()).then(|| reason.trim().to_owned()),
            })
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(DeveloperDisabledState {
            disabled: false,
            reason: None,
        }),
        Err(source) => Err(io_error(&developer_marker, source)),
    }
}

pub(super) fn remove_developer_marker(path: &Path) -> Result<(), GitInterlockError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

pub(super) fn write_managed_hook_atomic(
    hooks_dir: &Path,
    name: &str,
    body: &str,
) -> Result<(), GitInterlockError> {
    write_text_atomic(hooks_dir, name, body, true)
}

pub(super) fn write_text_atomic(
    dir: &Path,
    name: &str,
    body: &str,
    executable: bool,
) -> Result<(), GitInterlockError> {
    let target = dir.join(name);
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let temp = dir.join(format!(".tmp-{name}-{}", &nonce[..8]));
    let write_result = (|| -> Result<(), GitInterlockError> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|source| io_error(&temp, source))?;
        file.write_all(body.as_bytes())
            .map_err(|source| io_error(&temp, source))?;
        #[cfg(unix)]
        if executable {
            use std::os::unix::fs::PermissionsExt;

            let mut permissions = file
                .metadata()
                .map_err(|source| io_error(&temp, source))?
                .permissions();
            permissions.set_mode(0o755);
            file.set_permissions(permissions)
                .map_err(|source| io_error(&temp, source))?;
        }
        #[cfg(not(unix))]
        let _ = executable;
        file.sync_all().map_err(|source| io_error(&temp, source))?;
        drop(file);
        fs::rename(&temp, &target).map_err(|source| io_error(&target, source))?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    write_result
}

pub(super) fn write_bytes_atomic(target: &Path, bytes: &[u8]) -> Result<(), GitInterlockError> {
    let parent = target.parent().ok_or_else(|| {
        GitInterlockError::Invalid(format!("missing parent for {}", target.display()))
    })?;
    let name = target
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("meta");
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let temp = parent.join(format!(".tmp-{name}-{}", &nonce[..8]));
    let write_result = (|| -> Result<(), GitInterlockError> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|source| io_error(&temp, source))?;
        file.write_all(bytes)
            .map_err(|source| io_error(&temp, source))?;
        file.sync_all().map_err(|source| io_error(&temp, source))?;
        drop(file);
        fs::rename(&temp, target).map_err(|source| io_error(target, source))?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    write_result
}

#[cfg(test)]
pub(super) fn write_managed_hook(
    hooks_dir: &Path,
    name: &str,
    body: &str,
) -> Result<(), GitInterlockError> {
    write_managed_hook_atomic(hooks_dir, name, body)
}

pub(super) fn normalize_configured_path(repo_root: &Path, configured: &str) -> PathBuf {
    let configured_path = Path::new(configured);
    let path = super::raw_configured_path(repo_root, configured_path).unwrap_or_else(|_| {
        if configured_path.is_absolute() {
            configured_path.to_path_buf()
        } else {
            repo_root.join(configured_path)
        }
    });
    normalize_path(&path)
}

pub(super) fn absolute_path(path: &Path) -> Result<PathBuf, GitInterlockError> {
    if path.is_absolute() {
        return Ok(normalize_path(path));
    }
    let current_dir = std::env::current_dir().map_err(|source| io_error(Path::new("."), source))?;
    Ok(normalize_path(&current_dir.join(path)))
}

pub(super) fn absolute_path_without_io(path: &Path) -> PathBuf {
    if path.is_absolute() {
        normalize_path(path)
    } else {
        std::env::current_dir()
            .map(|current_dir| normalize_path(&current_dir.join(path)))
            .unwrap_or_else(|_| normalize_path(path))
    }
}

pub(super) fn io_error(path: &Path, source: io::Error) -> GitInterlockError {
    GitInterlockError::Io {
        path: path.to_path_buf(),
        source,
    }
}

pub(super) fn captured_at() -> Result<String, GitInterlockError> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| GitInterlockError::Invalid("system clock is before Unix epoch".to_owned()))?;
    let days = duration.as_secs() / 86_400;
    let seconds = duration.as_secs() % 86_400;
    let (year, month, day) = civil_date(days as i64);
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        seconds / 3_600,
        (seconds % 3_600) / 60,
        seconds % 60,
        duration.subsec_millis()
    ))
}

pub(super) fn civil_date(days_since_epoch: i64) -> (i64, i64, i64) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = month_part + if month_part < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month, day)
}

pub(super) fn restoration_token(
    prior_hooks_path: &str,
    managed_path: &Path,
    scope: &str,
    generation: u64,
    captured_at: &str,
    current_config: &str,
) -> String {
    let mut digest = Sha256::new();
    for value in [
        prior_hooks_path,
        &slash_path(managed_path),
        scope,
        &generation.to_string(),
        captured_at,
        current_config,
    ] {
        digest.update(value.as_bytes());
        digest.update([0]);
    }
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EmptyManagedHooksRecovery {
    pub workspace_present: bool,
    pub hooks_dir: PathBuf,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EmptyRecoveryOutcome {
    Reinstalled,
    ClearedDanglingConfig,
}

pub(crate) fn inspect_empty_managed_hooks(
    repository_root: &Path,
) -> Result<Option<EmptyManagedHooksRecovery>, GitInterlockError> {
    inspect_empty_managed_hooks_with_lock_owner(repository_root, false)
}

fn inspect_empty_managed_hooks_with_lock_owner(
    repository_root: &Path,
    allow_lock_owner: bool,
) -> Result<Option<EmptyManagedHooksRecovery>, GitInterlockError> {
    let (repository, root) = open_repository(repository_root)?;
    let workspace = WorkspacePaths::from_repo_root(&root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    let metadata_path = workspace.git_interlock_meta_path();

    let Some(configured) = direct_local_hooks_path(&repository.info().common_git_dir)? else {
        return Ok(None);
    };
    if !configured_points_to_managed_hooks_dir(&root, &configured) {
        return Ok(None);
    }

    match fs::symlink_metadata(&metadata_path) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => return Ok(None),
        Err(source) => return Err(io_error(&metadata_path, source)),
    }

    let workspace_present = match fs::symlink_metadata(workspace.root()) {
        Ok(metadata) if !metadata.file_type().is_symlink() && metadata.file_type().is_dir() => true,
        Err(source) if source.kind() == io::ErrorKind::NotFound => false,
        Ok(_) => return Ok(None),
        Err(source) => return Err(io_error(workspace.root(), source)),
    };

    if !is_empty_or_absent_hooks_dir(&hooks_dir, allow_lock_owner)? {
        return Ok(None);
    }

    if has_worktree_config_hooks_path(&repository.info().git_dir)?
        || has_env_override_hooks_path()?
        || has_global_or_system_hooks_path()?
    {
        return Ok(None);
    }

    // WHY: Shared core.hooksPath requires explicit -p/-o recovery in multi-worktree repos.
    if has_registered_linked_worktrees(&repository, &root)? {
        return Ok(None);
    }

    if !default_hooks_dir_is_safe_baseline(&repository.info().common_git_dir.join("hooks"))? {
        return Ok(None);
    }

    Ok(Some(EmptyManagedHooksRecovery {
        workspace_present,
        hooks_dir,
    }))
}

pub(crate) fn has_external_or_included_hooks_path(
    repository_root: &Path,
) -> Result<bool, GitInterlockError> {
    let (repository, _) = open_repository(repository_root)?;
    if repository.config_value("core.hooksPath")?.is_some() {
        return Ok(true);
    }
    if has_worktree_config_hooks_path(&repository.info().git_dir)?
        || has_env_override_hooks_path()?
        || has_global_or_system_hooks_path()?
    {
        return Ok(true);
    }
    let common_config_path = repository.info().common_git_dir.join("config");
    match fs::metadata(&common_config_path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(io_error(&common_config_path, error)),
    }
    let config = git2::Config::open(&common_config_path).map_err(|error| {
        GitInterlockError::Invalid(format!(
            "could not read Git config {}: {error}",
            common_config_path.display()
        ))
    })?;
    let mut entries = config.entries(None).map_err(|error| {
        GitInterlockError::Invalid(format!(
            "could not read entries from Git config {}: {error}",
            common_config_path.display()
        ))
    })?;
    let mut nested_includes = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not read entry from Git config {}: {error}",
                common_config_path.display()
            ))
        })?;
        let name = entry.name().map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not read entry name from Git config {}: {error}",
                common_config_path.display()
            ))
        })?;
        let lower = name.to_ascii_lowercase();
        if lower == "core.hookspath" && entry.include_depth() > 0 {
            return Ok(true);
        }
        if lower == "include.path" || (lower.starts_with("includeif.") && lower.ends_with(".path"))
        {
            let value = entry.value().map_err(|error| {
                GitInterlockError::Invalid(format!(
                    "could not read include path value from {}: {error}",
                    common_config_path.display()
                ))
            })?;
            if let Some(target) = resolve_git_include_path(&common_config_path, value)? {
                nested_includes.push(target);
            }
        }
    }
    let mut visited = std::collections::HashSet::new();
    for include_path in nested_includes {
        if config_file_declares_hooks_path(&include_path, &mut visited)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn recover_empty_managed_hooks(
    repository_root: &Path,
) -> Result<EmptyRecoveryOutcome, GitInterlockError> {
    let (_, root) = open_repository(repository_root)?;
    let Some(plan) = inspect_empty_managed_hooks(&root)? else {
        return Err(GitInterlockError::Invalid(
            "repository is not eligible for empty managed-hooks recovery".to_owned(),
        ));
    };
    if !plan.workspace_present {
        // WHY: Skip hook leases here so uninitialized repos do not get .sd/ created before sd init.
        unset_effective_hooks_path(&root)?;
        return Ok(EmptyRecoveryOutcome::ClearedDanglingConfig);
    }

    with_hook_leases(&root, || {
        let Some(verified) = inspect_empty_managed_hooks_with_lock_owner(&root, true)? else {
            return Err(GitInterlockError::Invalid(
                "repository changed before empty managed-hooks recovery could apply".to_owned(),
            ));
        };
        if !verified.workspace_present {
            unset_effective_hooks_path(&root)?;
            return Ok(EmptyRecoveryOutcome::ClearedDanglingConfig);
        }
        publish_hook_generation(
            &root,
            GenerationPublishSpec {
                prior_hooks_path: "",
                resolved_prior_pointer: None,
                scope: "doctor-fresh-baseline-recovery",
                generation: 1,
                captured_at: None,
                update_config: true,
            },
        )?;
        let (repository, current_root) = open_repository(&root)?;
        let inspection = inspect_repository(&repository, &current_root)?;
        if !inspection.healthy {
            return Err(GitInterlockError::Invalid(format!(
                "empty managed-hooks recovery did not reach a healthy state: {:?}",
                inspection.status
            )));
        }
        Ok(EmptyRecoveryOutcome::Reinstalled)
    })
}

fn configured_points_to_managed_hooks_dir(root: &Path, configured: &str) -> bool {
    if configured.is_empty() || configured != configured.trim() || configured.starts_with('~') {
        return false;
    }
    let path = Path::new(configured);
    // WHY: Reject parent traversal so symlinked aliases like alias/../.sd/git-hooks cannot collapse lexically.
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return false;
    }
    let base = match (
        path.file_name().and_then(|name| name.to_str()),
        path.parent(),
    ) {
        (Some(name), Some(parent)) if is_strict_soda_generation_dir_name(name) => parent,
        _ => path,
    };
    let Some(hooks_name) = base.file_name() else {
        return false;
    };
    let Some(sd_dir) = base.parent() else {
        return false;
    };
    let Some(sd_name) = sd_dir.file_name() else {
        return false;
    };
    if !component_name_matches(sd_name, ".sd") || !component_name_matches(hooks_name, "git-hooks") {
        return false;
    }
    let Some(prefix) = sd_dir.parent() else {
        return false;
    };
    if path.is_absolute() {
        let prefix_is_real_dir = fs::symlink_metadata(prefix).is_ok_and(|metadata| {
            !metadata.file_type().is_symlink() && metadata.file_type().is_dir()
        });
        if !prefix_is_real_dir {
            return false;
        }
        let normalized_prefix = normalize_path(prefix);
        let normalized_root = normalize_path(root);
        let canonical_root = crate::workspace_paths::canonical_existing_path(root);
        // WHY: Reject in-repo alias loops while allowing parent-directory junctions like ~/repos -> P:\.
        let inside_root = normalized_prefix.ancestors().skip(1).any(|ancestor| {
            paths_equal(ancestor, &normalized_root) || paths_equal(ancestor, &canonical_root)
        });
        !inside_root && same_worktree_path(prefix, root)
    } else {
        prefix
            .components()
            .all(|component| matches!(component, std::path::Component::CurDir))
    }
}

fn component_name_matches(actual: &std::ffi::OsStr, expected: &str) -> bool {
    actual.to_str().is_some_and(|value| {
        if cfg!(windows) {
            value.eq_ignore_ascii_case(expected)
        } else {
            value == expected
        }
    })
}

fn same_worktree_path(left: &Path, right: &Path) -> bool {
    paths_equal(&normalize_path(left), &normalize_path(right))
        || paths_equal(
            &crate::workspace_paths::canonical_existing_path(left),
            &crate::workspace_paths::canonical_existing_path(right),
        )
}

fn direct_local_hooks_path(common_git_dir: &Path) -> Result<Option<String>, GitInterlockError> {
    let common_config_path = common_git_dir.join("config");
    match fs::metadata(&common_config_path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(&common_config_path, error)),
    }
    let config = git2::Config::open(&common_config_path).map_err(|error| {
        GitInterlockError::Invalid(format!(
            "could not read Git config {}: {error}",
            common_config_path.display()
        ))
    })?;
    let mut entries = config.entries(None).map_err(|error| {
        GitInterlockError::Invalid(format!(
            "could not read entries from Git config {}: {error}",
            common_config_path.display()
        ))
    })?;
    let mut direct_values = Vec::new();
    let mut nested_includes = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not read entry from Git config {}: {error}",
                common_config_path.display()
            ))
        })?;
        let name = entry.name().map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not read entry name from Git config {}: {error}",
                common_config_path.display()
            ))
        })?;
        let lower = name.to_ascii_lowercase();
        if lower == "core.hookspath" {
            // WHY: Included core.hooksPath cannot be unset cleanly from .git/config alone.
            if entry.include_depth() > 0 {
                return Ok(None);
            }
            let value = entry.value().map_err(|error| {
                GitInterlockError::Invalid(format!(
                    "could not read core.hooksPath value from {}: {error}",
                    common_config_path.display()
                ))
            })?;
            direct_values.push(value.to_owned());
        } else if lower == "include.path"
            || (lower.starts_with("includeif.") && lower.ends_with(".path"))
        {
            let value = entry.value().map_err(|error| {
                GitInterlockError::Invalid(format!(
                    "could not read include path value from {}: {error}",
                    common_config_path.display()
                ))
            })?;
            if let Some(target) = resolve_git_include_path(&common_config_path, value)? {
                nested_includes.push(target);
            }
        }
    }
    if direct_values.len() != 1 {
        return Ok(None);
    }
    let mut visited = std::collections::HashSet::new();
    for include_path in nested_includes {
        if config_file_declares_hooks_path(&include_path, &mut visited)? {
            return Ok(None);
        }
    }
    Ok(direct_values
        .into_iter()
        .next()
        .filter(|value| !value.is_empty()))
}

fn is_strict_soda_generation_dir_name(name: &str) -> bool {
    let rest = if cfg!(windows) {
        name.get(..4)
            .filter(|prefix| prefix.eq_ignore_ascii_case("gen-"))
            .and_then(|_| name.get(4..))
    } else {
        name.strip_prefix("gen-")
    };
    let Some((generation, nonce)) = rest.and_then(|value| value.split_once('-')) else {
        return false;
    };
    !generation.is_empty()
        && generation.bytes().all(|byte| byte.is_ascii_digit())
        && generation
            .parse::<u64>()
            .ok()
            .is_some_and(|value| value >= 1)
        && nonce.len() == 8
        && nonce.bytes().all(|byte| {
            if cfg!(windows) {
                byte.is_ascii_hexdigit()
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

fn has_worktree_config_hooks_path(git_dir: &Path) -> Result<bool, GitInterlockError> {
    let worktree_config_path = git_dir.join("config.worktree");
    let mut visited = std::collections::HashSet::new();
    config_file_declares_hooks_path(&worktree_config_path, &mut visited)
}

fn has_env_override_hooks_path() -> Result<bool, GitInterlockError> {
    if let Some(raw_params) = gix_path::env::var("GIT_CONFIG_PARAMETERS") {
        let lower = raw_params.to_string_lossy().to_ascii_lowercase();
        if lower.contains("core.hookspath")
            || lower.contains("include.path")
            || lower.contains("includeif.")
        {
            return Ok(true);
        }
    }
    let Ok(env_config) = gix_config::File::from_environment_overrides() else {
        // WHY: Malformed GIT_CONFIG_COUNT overrides fail closed instead of allowing overwrite.
        return Ok(true);
    };
    let mut visited = std::collections::HashSet::new();
    for section in env_config.sections() {
        let name = String::from_utf8_lossy(section.header().name().as_ref());
        if name.eq_ignore_ascii_case("core")
            && section.header().subsection_name().is_none()
            && !section.body().values("hooksPath").is_empty()
        {
            return Ok(true);
        }
        let is_include = (name.eq_ignore_ascii_case("include")
            && section.header().subsection_name().is_none())
            || name.eq_ignore_ascii_case("includeIf");
        if is_include {
            for include_value in section.body().values("path") {
                let raw = String::from_utf8_lossy(include_value.as_ref());
                if let Some(target) = resolve_git_include_path(Path::new("."), raw.as_ref())? {
                    if config_file_declares_hooks_path_with_policy(&target, &mut visited, true)? {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

fn has_global_or_system_hooks_path() -> Result<bool, GitInterlockError> {
    let mut candidates = Vec::new();
    if let Some(path) = gix_config::Source::Git.storage_location(&mut gix_path::env::var) {
        candidates.push(path);
    }
    if let Some(path) = gix_config::Source::User.storage_location(&mut gix_path::env::var) {
        candidates.push(path);
    }
    let no_system = gix_path::env::var("GIT_CONFIG_NOSYSTEM")
        .and_then(|value| gix_config::Boolean::try_from(value).ok())
        .is_some_and(|flag| flag.0);
    if !no_system {
        if let Some(raw_system) = gix_path::env::var("GIT_CONFIG_SYSTEM") {
            candidates.push(PathBuf::from(raw_system));
        } else if let Ok(system_path) = git2::Config::find_system() {
            candidates.push(system_path);
        }
        if cfg!(windows) {
            if let Some(program_data) = gix_path::env::var("PROGRAMDATA") {
                candidates.push(PathBuf::from(program_data).join("Git").join("config"));
            }
        }
    }
    let mut visited = std::collections::HashSet::new();
    for candidate in candidates {
        if config_file_declares_hooks_path_with_policy(&candidate, &mut visited, true)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_null_config_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    raw.is_empty() || raw == "/dev/null" || (cfg!(windows) && raw.eq_ignore_ascii_case("nul"))
}

fn config_file_declares_hooks_path(
    config_path: &Path,
    visited: &mut std::collections::HashSet<PathBuf>,
) -> Result<bool, GitInterlockError> {
    config_file_declares_hooks_path_with_policy(config_path, visited, false)
}

fn config_file_declares_hooks_path_with_policy(
    config_path: &Path,
    visited: &mut std::collections::HashSet<PathBuf>,
    allow_symlink_file: bool,
) -> Result<bool, GitInterlockError> {
    if allow_symlink_file {
        if is_null_config_path(config_path) {
            return Ok(false);
        }
        match fs::metadata(config_path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io_error(config_path, error)),
        }
    } else {
        match fs::symlink_metadata(config_path) {
            Ok(metadata)
                if !metadata.file_type().is_symlink() && metadata.file_type().is_file() => {}
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io_error(config_path, error)),
        }
    }
    let canonical = crate::workspace_paths::try_canonical_existing_path(config_path)
        .map_err(|source| io_error(config_path, source))?;
    if !visited.insert(canonical) {
        return Ok(false);
    }
    let config = git2::Config::open(config_path).map_err(|error| {
        GitInterlockError::Invalid(format!(
            "could not read Git config {}: {error}",
            config_path.display()
        ))
    })?;
    let mut entries = config.entries(None).map_err(|error| {
        GitInterlockError::Invalid(format!(
            "could not read entries from Git config {}: {error}",
            config_path.display()
        ))
    })?;
    let mut nested_includes = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not read entry from Git config {}: {error}",
                config_path.display()
            ))
        })?;
        let name = entry.name().map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not read entry name from Git config {}: {error}",
                config_path.display()
            ))
        })?;
        let lower = name.to_ascii_lowercase();
        if lower == "core.hookspath" {
            return Ok(true);
        }
        if lower == "include.path" || (lower.starts_with("includeif.") && lower.ends_with(".path"))
        {
            let value = entry.value().map_err(|error| {
                GitInterlockError::Invalid(format!(
                    "could not read include path value from {}: {error}",
                    config_path.display()
                ))
            })?;
            if let Some(target) = resolve_git_include_path(config_path, value)? {
                nested_includes.push(target);
            }
        }
    }
    for include_path in nested_includes {
        if config_file_declares_hooks_path_with_policy(&include_path, visited, allow_symlink_file)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn has_registered_linked_worktrees(
    repository: &GitRepository,
    root: &Path,
) -> Result<bool, GitInterlockError> {
    let info = repository.info();
    if !same_worktree_path(&info.git_dir, &info.common_git_dir) {
        return Ok(true);
    }
    let worktrees_dir = info.common_git_dir.join("worktrees");
    match fs::symlink_metadata(&worktrees_dir) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() => {
            return Ok(true);
        }
        Ok(_) => {
            if fs::read_dir(&worktrees_dir)
                .map_err(|source| io_error(&worktrees_dir, source))?
                .next()
                .is_some()
            {
                return Ok(true);
            }
        }
        Err(source) => return Err(io_error(&worktrees_dir, source)),
    }
    Ok(repository
        .list_worktrees()?
        .iter()
        .any(|worktree| !same_worktree_path(&worktree.path, root)))
}

fn is_empty_or_absent_hooks_dir(
    hooks_dir: &Path,
    allow_lock_owner: bool,
) -> Result<bool, GitInterlockError> {
    match fs::symlink_metadata(hooks_dir) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(true),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() => {
            return Ok(false)
        }
        Ok(_) => {}
        Err(source) => return Err(io_error(hooks_dir, source)),
    }
    for entry in fs::read_dir(hooks_dir).map_err(|source| io_error(hooks_dir, source))? {
        let entry = entry.map_err(|source| io_error(hooks_dir, source))?;
        let file_type = entry
            .file_type()
            .map_err(|source| io_error(&entry.path(), source))?;
        let name = entry.file_name();
        let allowed = name == ".lock" || (allow_lock_owner && name == ".lock.owner");
        if file_type.is_symlink() || !file_type.is_file() || !allowed {
            return Ok(false);
        }
    }
    Ok(true)
}

fn default_hooks_dir_is_safe_baseline(default_hooks: &Path) -> Result<bool, GitInterlockError> {
    match fs::symlink_metadata(default_hooks) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(true),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() => {
            return Ok(false)
        }
        Ok(_) => {}
        Err(source) => return Err(io_error(default_hooks, source)),
    }
    for entry in fs::read_dir(default_hooks).map_err(|source| io_error(default_hooks, source))? {
        let entry = entry.map_err(|source| io_error(default_hooks, source))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|source| io_error(&path, source))?;
        if file_type.is_symlink() {
            return Ok(false);
        }
        let name = entry.file_name();
        if !file_type.is_file() {
            if REQUIRED_HOOKS
                .iter()
                .any(|(required_name, _, _)| component_name_matches(&name, required_name))
            {
                return Ok(false);
            }
            continue;
        }
        let bytes = fs::read(&path).map_err(|source| io_error(&path, source))?;
        if let Ok(body) = std::str::from_utf8(&bytes) {
            if REQUIRED_HOOKS
                .iter()
                .any(|(required_name, _, _)| is_any_managed_hook_body(required_name, body))
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
