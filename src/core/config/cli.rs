use super::*;

#[derive(Debug)]
pub enum ConfigCommandError {
    Invalid { message: String, hint: String },
    Failed(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ConfigScopeArg {
    Profile,
    Workspace,
}

pub(super) struct ParsedConfigArgs {
    pub(super) operation: String,
    pub(super) operands: Vec<String>,
    pub(super) scope: Option<ConfigScopeArg>,
    pub(super) show_origin: bool,
    pub(super) preview: bool,
}

pub(super) struct ConfigPaths {
    pub(super) home_dir: PathBuf,
    pub(super) workspace_root: Option<PathBuf>,
    pub(super) git_root: Option<PathBuf>,
    pub(super) git_system_path: Option<PathBuf>,
    pub(super) git_global_path: Option<PathBuf>,
}

pub fn run_cli(repo_root: &Path, args: &[String]) -> Result<Value, ConfigCommandError> {
    let _sample = crate::perf::sample("config:run");
    let parsed = parse_args(args)?;
    let workspace_required = parsed.operation == "migrate"
        || parsed.scope == Some(ConfigScopeArg::Workspace)
        || (parsed.scope.is_none() && matches!(parsed.operation.as_str(), "set" | "unset"))
        || (parsed.operation == "repo-defaults"
            && parsed.operands.first().map(String::as_str) == Some("apply"));
    let workspace_optional =
        parsed.scope.is_none() && matches!(parsed.operation.as_str(), "list" | "get");
    let (workspace_root, repository_root) = if workspace_required {
        let dirs = discover_git_dirs(repo_root).map_err(ConfigCommandError::Failed)?;
        let workspace_root = dirs.worktree.ok_or_else(|| {
            ConfigCommandError::Failed("workspace config requires a repository worktree".to_owned())
        })?;
        let repository_root = dirs.common_git_dir.parent().ok_or_else(|| {
            ConfigCommandError::Failed("repository common Git directory has no parent".to_owned())
        })?;
        (Some(workspace_root), Some(repository_root.to_owned()))
    } else if workspace_optional {
        match discover_optional_git_dirs(repo_root).map_err(ConfigCommandError::Failed)? {
            Some(dirs) => match (dirs.worktree, dirs.common_git_dir.parent()) {
                (Some(workspace_root), Some(repository_root)) => {
                    (Some(workspace_root), Some(repository_root.to_owned()))
                }
                _ => (None, None),
            },
            None => (None, None),
        }
    } else {
        (None, None)
    };
    run_parsed(
        parsed,
        ConfigPaths {
            home_dir: platform_home_dir()
                .map_err(|error| ConfigCommandError::Failed(error.to_string()))?,
            git_root: workspace_root.clone(),
            workspace_root,
            git_system_path: None,
            git_global_path: None,
        },
        repository_root,
        true,
    )
}

#[cfg(test)]
pub(super) fn run_with_paths(
    paths: ConfigPaths,
    args: &[String],
) -> Result<Value, ConfigCommandError> {
    run_parsed(parse_args(args)?, paths, None, false)
}

pub(super) fn run_parsed(
    parsed: ParsedConfigArgs,
    paths: ConfigPaths,
    repository_root: Option<PathBuf>,
    read_git_config: bool,
) -> Result<Value, ConfigCommandError> {
    let workspace_root = paths.workspace_root.clone();
    let mut resolver = ConfigResolver::new(paths.home_dir, paths.workspace_root, BTreeMap::new())
        .with_repository_root(repository_root)
        .with_git_root(paths.git_root)
        .with_git_config_paths(paths.git_system_path, paths.git_global_path);
    if read_git_config {
        resolver = resolver.with_git_config(true);
    }
    let scope = parsed.scope;
    let applies_repo_defaults = parsed.operation == "repo-defaults"
        && parsed.operands.first().map(String::as_str) == Some("apply");
    // Without this check, `config set -n` would write the value.
    if parsed.preview && !applies_repo_defaults {
        return Err(invalid(
            "config -n is only for repo-defaults apply.",
            "Use sd config repo-defaults apply -n.",
        ));
    }
    match parsed.operation.as_str() {
        "list" => {
            if !parsed.operands.is_empty() {
                return Err(invalid_usage("Usage: config list [-p|-e] [-s]"));
            }
            let entries = match scope {
                Some(ConfigScopeArg::Profile) => resolver.for_profile().resolve_all(),
                Some(ConfigScopeArg::Workspace) | None => resolver.resolve_all(),
            }
            .map_err(config_failure)?
            .into_iter()
            .map(|entry| entry_json(entry, parsed.show_origin))
            .collect();
            Ok(Value::Array(entries))
        }
        "get" => {
            if parsed.operands.len() != 1 {
                return Err(invalid_usage("Usage: config get <key> [-p|-e] [-s]"));
            }
            let key = parse_key(&parsed.operands[0])?;
            let entry = match scope {
                Some(ConfigScopeArg::Profile) => resolver.for_profile().resolve(key),
                Some(ConfigScopeArg::Workspace) | None => resolver.resolve(key),
            }
            .map_err(config_failure)?
            .ok_or_else(|| ConfigCommandError::Failed(format!("config key {key} is not set.")))?;
            Ok(Value::Array(vec![entry_json(entry, parsed.show_origin)]))
        }
        "set" => {
            if parsed.operands.len() != 2 {
                return Err(invalid_usage("Usage: config set <key> <value> [-p|-e]"));
            }
            let scope = scope.unwrap_or(ConfigScopeArg::Workspace);
            let key = parse_key(&parsed.operands[0])?;
            validate_set(scope, key, &parsed.operands[1])?;
            let path = key_scope_path(&resolver, scope, key)?;
            mutate_config(&path, |config| {
                config.set_value(key, &parsed.operands[1]);
                Ok(())
            })?;
            Ok(Value::Array(vec![entry_json(
                ResolvedConfig {
                    key,
                    value: parsed.operands[1].clone(),
                    source: scope.source(),
                    source_path: Some(path),
                },
                true,
            )]))
        }
        "unset" => {
            if parsed.operands.len() != 1 {
                return Err(invalid_usage("Usage: config unset <key> [-p|-e]"));
            }
            let scope = scope.unwrap_or(ConfigScopeArg::Workspace);
            let key = parse_key(&parsed.operands[0])?;
            if key.is_profile_only() && scope != ConfigScopeArg::Profile {
                return Err(invalid(
                    &format!("config key {key} is profile-only."),
                    "Pass -p to update ~/.sd/config.json.",
                ));
            }
            let path = key_scope_path(&resolver, scope, key)?;
            mutate_config(&path, |config| {
                config.unset_value(key);
                Ok(())
            })?;
            Ok(Value::Array(vec![json!({
                "key": key.as_str(),
                "scope": scope.as_str(),
                "sourcePath": path.to_string_lossy(),
                "action": "unset",
            })]))
        }
        "path" => {
            if !parsed.operands.is_empty() {
                return Err(invalid_usage("Usage: config path [-p|-e]"));
            }
            let scopes = match scope {
                Some(scope) => vec![scope],
                None => vec![ConfigScopeArg::Profile],
            };
            let entries = scopes
                .into_iter()
                .map(|scope| {
                    let path = scope_path(&resolver, scope)?;
                    Ok(json!({
                        "scope": scope.as_str(),
                        "path": path.to_string_lossy(),
                        "exists": path.exists(),
                    }))
                })
                .collect::<Result<Vec<_>, ConfigCommandError>>()?;
            Ok(Value::Array(entries))
        }
        "migrate" => {
            if !parsed.operands.is_empty() {
                return Err(invalid_usage("Usage: config migrate [-p|-e]"));
            }
            let scope = scope.unwrap_or(ConfigScopeArg::Workspace);
            let imports = [
                ConfigKey::UserName,
                ConfigKey::UserEmail,
                ConfigKey::PackClient,
            ]
            .into_iter()
            .filter_map(|key| match resolver.git_value(key) {
                Ok(Some((value, _))) => Some(Ok((key, value))),
                Ok(None) => None,
                Err(error) => Some(Err(config_failure(error))),
            })
            .collect::<Result<Vec<_>, ConfigCommandError>>()?;
            let path = scope_path(&resolver, scope)?;
            mutate_config(&path, |config| {
                for (key, value) in &imports {
                    config.set_value(*key, value);
                }
                Ok(())
            })?;
            if imports.is_empty() {
                return Ok(Value::Array(vec![json!({
                    "scope": scope.as_str(),
                    "action": "migrate",
                    "migrated": 0,
                })]));
            }
            Ok(Value::Array(
                imports
                    .into_iter()
                    .map(|(key, value)| {
                        json!({
                            "key": key.as_str(),
                            "value": value,
                            "scope": scope.as_str(),
                            "sourceType": scope.as_str(),
                            "sourcePath": path.to_string_lossy(),
                        })
                    })
                    .collect(),
            ))
        }
        "repo-defaults" => {
            let subcommand = parsed
                .operands
                .first()
                .map(String::as_str)
                .unwrap_or("list");
            if subcommand != "apply" && scope != Some(ConfigScopeArg::Profile) {
                return Err(invalid(
                    "soda: repo defaults are stored in profile config.",
                    "Use -p with `sd config repo-defaults`.",
                ));
            }
            match subcommand {
                "list" => {
                    if parsed.operands.len() != 1 {
                        return Err(invalid_usage("Usage: config repo-defaults list -p"));
                    }
                    Ok(Value::Array(list_repo_defaults(&resolver)?))
                }
                "set" => {
                    if parsed.operands.len() != 4 {
                        return Err(invalid_usage(
                            "Usage: config repo-defaults set -p <match> <key> <value>",
                        ));
                    }
                    let match_pattern = &parsed.operands[1];
                    let key = parse_repo_default_key(&parsed.operands[2])?;
                    let value = &parsed.operands[3];
                    if match_pattern.trim().is_empty() {
                        return Err(invalid("soda: repo default match cannot be empty.", ""));
                    }
                    if value.trim().is_empty() {
                        return Err(invalid(
                            &format!("soda: repo default {} cannot be empty.", key.as_str()),
                            "",
                        ));
                    }
                    let path = scope_path(&resolver, ConfigScopeArg::Profile)?;
                    mutate_config(&path, |config| {
                        let entries = config.repo_defaults.get_or_insert_with(Vec::new);
                        let entry = entries
                            .iter_mut()
                            .find(|entry| entry.match_pattern == *match_pattern);
                        if let Some(entry) = entry {
                            set_repo_default_value(&mut entry.values, key, value);
                        } else {
                            let mut values = RepoDefaultValues::default();
                            set_repo_default_value(&mut values, key, value);
                            entries.push(RepoDefaultConfig {
                                match_pattern: match_pattern.to_owned(),
                                values,
                            });
                        }
                        Ok(())
                    })?;
                    Ok(Value::Array(vec![json!({
                        "match": match_pattern,
                        "key": key.as_str(),
                        "value": value,
                        "scope": "profile",
                        "sourcePath": path.to_string_lossy(),
                    })]))
                }
                "unset" => {
                    if parsed.operands.len() != 3 {
                        return Err(invalid_usage(
                            "Usage: config repo-defaults unset -p <match> <key>",
                        ));
                    }
                    let match_pattern = &parsed.operands[1];
                    let key = parse_repo_default_key(&parsed.operands[2])?;
                    let path = scope_path(&resolver, ConfigScopeArg::Profile)?;
                    mutate_config(&path, |config| {
                        let remove_repo_defaults = if let Some(entries) =
                            config.repo_defaults.as_mut()
                        {
                            if let Some(entry) = entries
                                .iter_mut()
                                .find(|entry| entry.match_pattern == *match_pattern)
                            {
                                unset_repo_default_value(&mut entry.values, key);
                            }
                            entries.retain(|entry| !repo_default_values_are_empty(&entry.values));
                            entries.is_empty()
                        } else {
                            false
                        };
                        if remove_repo_defaults {
                            config.repo_defaults = None;
                        }
                        Ok(())
                    })?;
                    Ok(Value::Array(vec![json!({
                        "match": match_pattern,
                        "key": key.as_str(),
                        "value": "",
                        "scope": "profile",
                        "sourcePath": path.to_string_lossy(),
                    })]))
                }
                "remove" => {
                    if parsed.operands.len() != 2 {
                        return Err(invalid_usage(
                            "Usage: config repo-defaults remove -p <match>",
                        ));
                    }
                    let match_pattern = &parsed.operands[1];
                    let path = scope_path(&resolver, ConfigScopeArg::Profile)?;
                    mutate_config(&path, |config| {
                        let remove_repo_defaults = if let Some(entries) =
                            config.repo_defaults.as_mut()
                        {
                            entries.retain(|entry| entry.match_pattern != *match_pattern);
                            entries.retain(|entry| !repo_default_values_are_empty(&entry.values));
                            entries.is_empty()
                        } else {
                            false
                        };
                        if remove_repo_defaults {
                            config.repo_defaults = None;
                        }
                        Ok(())
                    })?;
                    Ok(Value::Array(vec![json!({
                        "match": match_pattern,
                        "action": "removed",
                        "scope": "profile",
                        "sourcePath": path.to_string_lossy(),
                    })]))
                }
                "apply" => {
                    if parsed.operands.len() != 1 || scope.is_some() {
                        return Err(invalid_usage("Usage: config repo-defaults apply [-n]"));
                    }
                    let workspace_root = workspace_root.ok_or_else(|| {
                        ConfigCommandError::Failed(
                            "repo-defaults apply requires a repository worktree".to_owned(),
                        )
                    })?;
                    repo_defaults::apply(&resolver, &workspace_root, parsed.preview)
                }
                operation => Err(invalid(
                    &format!("soda: unknown repo-defaults operation \"{operation}\"."),
                    "Use one of: list, set, unset, remove, apply.",
                )),
            }
        }
        operation => Err(invalid(
            &format!("unknown config operation \"{operation}\"."),
            "Use one of: get, set, unset, list, path, migrate.",
        )),
    }
}

pub(super) fn parse_args(args: &[String]) -> Result<ParsedConfigArgs, ConfigCommandError> {
    let mut operation = None;
    let mut operands = Vec::new();
    let mut scope = None;
    let mut show_origin = false;
    let mut preview = false;

    for argument in args {
        match argument.as_str() {
            "-p" => {
                if scope == Some(ConfigScopeArg::Workspace) {
                    return Err(invalid("choose only one config scope.", ""));
                }
                scope = Some(ConfigScopeArg::Profile);
            }
            "-e" => {
                if scope == Some(ConfigScopeArg::Profile) {
                    return Err(invalid("choose only one config scope.", ""));
                }
                scope = Some(ConfigScopeArg::Workspace);
            }
            "-s" => show_origin = true,
            "-n" => preview = true,
            argument if argument.starts_with('-') => {
                return Err(invalid(
                    &format!("unknown config option \"{argument}\"."),
                    "Run 'sd help' for usage.",
                ));
            }
            argument if operation.is_none() => operation = Some(argument.to_owned()),
            argument => operands.push(argument.to_owned()),
        }
    }

    Ok(ParsedConfigArgs {
        operation: operation.unwrap_or_else(|| "list".to_owned()),
        operands,
        scope,
        show_origin,
        preview,
    })
}

pub(super) fn parse_key(raw: &str) -> Result<ConfigKey, ConfigCommandError> {
    ConfigKey::ALL
        .into_iter()
        .find(|key| key.as_str() == raw)
        .ok_or_else(|| {
            invalid(
                &format!("unknown config key \"{raw}\"."),
                &format!(
                    "Known keys: {}.",
                    ConfigKey::ALL
                        .into_iter()
                        .map(|key| key.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })
}

pub(super) fn validate_set(
    scope: ConfigScopeArg,
    key: ConfigKey,
    value: &str,
) -> Result<(), ConfigCommandError> {
    key.validate_mode(value)
        .map_err(|message| invalid(&format!("config key {key} {message}"), ""))?;
    if key == ConfigKey::DoctorIndexLockStaleHours {
        parse_index_lock_stale_age(value)
            .map_err(|message| invalid(&format!("config key {key} {message}"), ""))?;
    }
    if value.trim().is_empty() {
        return Err(invalid(&format!("config key {key} cannot be empty."), ""));
    }
    if matches!(
        key,
        ConfigKey::RemoteTracePath | ConfigKey::UpdateSourceRoot
    ) && value.contains('\0')
    {
        return Err(invalid(
            &format!("config key {key} must not contain NUL bytes."),
            "",
        ));
    }
    if key.is_profile_only() && scope != ConfigScopeArg::Profile {
        return Err(invalid(
            &format!("config key {key} is profile-only."),
            "Pass -p to update ~/.sd/config.json.",
        ));
    }
    if matches!(
        key,
        ConfigKey::SidequestEnabled
            | ConfigKey::PushBlocked
            | ConfigKey::CommitBlocked
            | ConfigKey::RemoteTraceEnabled
    ) && value != "true"
        && value != "false"
    {
        return Err(invalid(
            &format!("config key {key} must be true or false."),
            "",
        ));
    }
    Ok(())
}

pub(super) fn list_repo_defaults(
    resolver: &ConfigResolver,
) -> Result<Vec<Value>, ConfigCommandError> {
    let path = scope_path(resolver, ConfigScopeArg::Profile)?;
    let Some((config, ordered)) = read_config_file_with_order(&path).map_err(config_failure)?
    else {
        return Ok(Vec::new());
    };
    if config.repo_defaults.is_none() {
        return Ok(Vec::new());
    }
    Ok(ordered
        .repo_defaults
        .unwrap_or_default()
        .into_iter()
        .flat_map(|entry| {
            let match_pattern = entry.match_pattern;
            entry.values.0.into_iter().map({
                let source_path = path.to_string_lossy().to_string();
                move |(key, value)| {
                    json!({
                        "match": match_pattern,
                        "key": key,
                        "value": value,
                        "scope": "profile",
                        "sourcePath": source_path,
                    })
                }
            })
        })
        .collect())
}

pub(super) fn parse_repo_default_key(raw: &str) -> Result<ConfigKey, ConfigCommandError> {
    match raw {
        "sidequest.root" => Ok(ConfigKey::SidequestRoot),
        "sidequest.setup" => Ok(ConfigKey::SidequestSetup),
        "sidequest.sparse" => Ok(ConfigKey::SidequestSparse),
        _ => Err(invalid(
            &format!("soda: repo defaults cannot set \"{raw}\"."),
            "Allowed repo default keys: sidequest.root, sidequest.setup, sidequest.sparse.",
        )),
    }
}

pub(super) fn set_repo_default_value(values: &mut RepoDefaultValues, key: ConfigKey, value: &str) {
    match key {
        ConfigKey::SidequestRoot => values.sidequest_root = Some(value.to_owned()),
        ConfigKey::SidequestSetup => values.sidequest_setup = Some(value.to_owned()),
        ConfigKey::SidequestSparse => values.sidequest_sparse = Some(value.to_owned()),
        _ => unreachable!("repo-default key parser only returns supported keys"),
    }
}

pub(super) fn unset_repo_default_value(values: &mut RepoDefaultValues, key: ConfigKey) {
    match key {
        ConfigKey::SidequestRoot => values.sidequest_root = None,
        ConfigKey::SidequestSetup => values.sidequest_setup = None,
        ConfigKey::SidequestSparse => values.sidequest_sparse = None,
        _ => unreachable!("repo-default key parser only returns supported keys"),
    }
}

pub(super) fn repo_default_values_are_empty(values: &RepoDefaultValues) -> bool {
    values.sidequest_root.is_none()
        && values.sidequest_setup.is_none()
        && values.sidequest_sparse.is_none()
}

pub(super) fn entry_json(entry: ResolvedConfig, show_origin: bool) -> Value {
    let mut result = serde_json::Map::new();
    result.insert("key".to_owned(), json!(entry.key.as_str()));
    result.insert("value".to_owned(), json!(entry.value));
    if show_origin {
        result.insert("scope".to_owned(), json!(entry.source.as_str()));
        result.insert("sourceType".to_owned(), json!(entry.source.as_str()));
        result.insert(
            "sourcePath".to_owned(),
            json!(entry.source_path.unwrap_or_default().to_string_lossy()),
        );
    }
    Value::Object(result)
}

impl ConfigScopeArg {
    fn as_str(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Workspace => "workspace",
        }
    }

    fn source(self) -> ConfigSource {
        match self {
            Self::Profile => ConfigSource::Profile,
            Self::Workspace => ConfigSource::Workspace,
        }
    }
}

impl ConfigSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Profile => "profile",
            Self::Workspace => "workspace",
            Self::Git => "git",
            Self::Cli => "cli",
        }
    }
}

pub(super) fn scope_path(
    resolver: &ConfigResolver,
    scope: ConfigScopeArg,
) -> Result<PathBuf, ConfigCommandError> {
    match scope {
        ConfigScopeArg::Profile => Ok(resolver.profile_path()),
        ConfigScopeArg::Workspace => resolver.workspace_path().ok_or_else(|| {
            ConfigCommandError::Failed(
                "workspace config requires a git repository. Run from inside a repo, or pass -p for user-level config."
                    .to_owned(),
            )
        }),
    }
}

pub(super) fn key_scope_path(
    resolver: &ConfigResolver,
    scope: ConfigScopeArg,
    key: ConfigKey,
) -> Result<PathBuf, ConfigCommandError> {
    if scope == ConfigScopeArg::Workspace && key.is_repository_policy() {
        resolver.repository_path().ok_or_else(|| {
            ConfigCommandError::Failed("repository config requires a git repository.".to_owned())
        })
    } else {
        scope_path(resolver, scope)
    }
}

pub(super) fn mutate_config<F>(path: &Path, mutation: F) -> Result<(), ConfigCommandError>
where
    F: FnOnce(&mut ConfigFile) -> Result<(), ConfigError>,
{
    mutate_config_with_options(path, locks::LockOptions::default(), mutation)
}

pub(super) fn mutate_config_with_options<F>(
    path: &Path,
    options: locks::LockOptions,
    mutation: F,
) -> Result<(), ConfigCommandError>
where
    F: FnOnce(&mut ConfigFile) -> Result<(), ConfigError>,
{
    let resource = locks::LockResource::config_file(path);
    let result = locks::run_guarded_resource(&resource, options, || {
        let mut config = read_config_file(path)?.unwrap_or_else(|| ConfigFile {
            version: CONFIG_VERSION,
            ..ConfigFile::default()
        });
        mutation(&mut config)?;
        write_config_file(path, &config)
    });
    match result {
        Ok(()) => Ok(()),
        Err(GuardedError::Acquire(error)) => Err(ConfigCommandError::Failed(error.to_string())),
        Err(GuardedError::Release(error)) => Err(ConfigCommandError::Failed(error.to_string())),
        Err(GuardedError::Operation(error)) => Err(config_failure(error)),
        Err(GuardedError::Compromised(error)) => Err(ConfigCommandError::Failed(error.to_string())),
    }
}

impl ConfigFile {
    pub(super) fn set_value(&mut self, key: ConfigKey, value: &str) {
        match key {
            ConfigKey::UserName => {
                self.user.get_or_insert_with(UserConfig::default).name = Some(value.to_owned())
            }
            ConfigKey::UserEmail => {
                self.user.get_or_insert_with(UserConfig::default).email = Some(value.to_owned())
            }
            ConfigKey::PackClient => {
                self.pack.get_or_insert_with(PackConfig::default).client = Some(value.to_owned())
            }
            ConfigKey::PushBlocked => {
                self.push.get_or_insert_with(PushConfig::default).blocked = Some(value.to_owned())
            }
            ConfigKey::CommitBlocked => {
                self.commit
                    .get_or_insert_with(CommitConfig::default)
                    .blocked = Some(value.to_owned())
            }
            ConfigKey::PullIntegrationMode => {
                self.pull
                    .get_or_insert_with(PullConfig::default)
                    .integration_mode = Some(value.to_owned())
            }
            ConfigKey::SidequestEnabled => {
                self.sidequest
                    .get_or_insert_with(SidequestConfig::default)
                    .enabled = Some(value.to_owned())
            }
            ConfigKey::SidequestRoot => {
                self.sidequest
                    .get_or_insert_with(SidequestConfig::default)
                    .root = Some(value.to_owned())
            }
            ConfigKey::SidequestSetup => {
                self.sidequest
                    .get_or_insert_with(SidequestConfig::default)
                    .setup = Some(value.to_owned())
            }
            ConfigKey::SidequestIntegrationMode => {
                self.sidequest
                    .get_or_insert_with(SidequestConfig::default)
                    .integration_mode = Some(value.to_owned())
            }
            ConfigKey::SidequestFinishMode => {
                self.sidequest
                    .get_or_insert_with(SidequestConfig::default)
                    .finish_mode = Some(value.to_owned())
            }
            ConfigKey::SidequestSparse => {
                self.sidequest
                    .get_or_insert_with(SidequestConfig::default)
                    .sparse = Some(value.to_owned())
            }
            ConfigKey::SidequestFinishCheck => {
                self.sidequest
                    .get_or_insert_with(SidequestConfig::default)
                    .finish_check = Some(value.to_owned())
            }
            ConfigKey::JournalRingMaxBytes => {
                self.journal
                    .get_or_insert_with(JournalConfig::default)
                    .ring_max_bytes = Some(value.to_owned())
            }
            ConfigKey::JournalSegmentMaxBytes => {
                self.journal
                    .get_or_insert_with(JournalConfig::default)
                    .segment_max_bytes = Some(value.to_owned())
            }
            ConfigKey::JournalOutputPreviewCapBytes => {
                self.journal
                    .get_or_insert_with(JournalConfig::default)
                    .output_preview_cap_bytes = Some(value.to_owned())
            }
            ConfigKey::JournalUndoMaxEntries => {
                self.journal
                    .get_or_insert_with(JournalConfig::default)
                    .undo
                    .get_or_insert_with(UndoConfig::default)
                    .max_entries = Some(value.to_owned())
            }
            ConfigKey::JournalUndoMaxBytes => {
                self.journal
                    .get_or_insert_with(JournalConfig::default)
                    .undo
                    .get_or_insert_with(UndoConfig::default)
                    .max_bytes = Some(value.to_owned())
            }
            ConfigKey::JournalUndoMinEntries => {
                self.journal
                    .get_or_insert_with(JournalConfig::default)
                    .undo
                    .get_or_insert_with(UndoConfig::default)
                    .min_entries = Some(value.to_owned())
            }
            ConfigKey::LifecycleHooksEnabled => {
                self.lifecycle_hooks
                    .get_or_insert_with(LifecycleHooksConfig::default)
                    .enabled = Some(value.to_owned())
            }
            ConfigKey::DoctorIndexLockStaleHours => {
                self.doctor
                    .get_or_insert_with(DoctorConfig::default)
                    .index_lock_stale_hours = Some(value.to_owned())
            }
            ConfigKey::RemoteTraceEnabled => {
                self.remote
                    .get_or_insert_with(RemoteConfig::default)
                    .trace
                    .get_or_insert_with(RemoteTraceConfig::default)
                    .enabled = Some(value.to_owned())
            }
            ConfigKey::RemoteTracePath => {
                self.remote
                    .get_or_insert_with(RemoteConfig::default)
                    .trace
                    .get_or_insert_with(RemoteTraceConfig::default)
                    .path = Some(value.to_owned())
            }
            ConfigKey::UpdateSourceRoot => {
                self.update
                    .get_or_insert_with(UpdateConfig::default)
                    .source_root = Some(value.to_owned())
            }
        }
    }

    fn unset_value(&mut self, key: ConfigKey) {
        let _ = match key {
            ConfigKey::UserName => self.user.as_mut().map(|value| value.name = None),
            ConfigKey::UserEmail => self.user.as_mut().map(|value| value.email = None),
            ConfigKey::PackClient => self.pack.as_mut().map(|value| value.client = None),
            ConfigKey::PushBlocked => self.push.as_mut().map(|value| value.blocked = None),
            ConfigKey::CommitBlocked => self.commit.as_mut().map(|value| value.blocked = None),
            ConfigKey::PullIntegrationMode => self
                .pull
                .as_mut()
                .map(|value| value.integration_mode = None),
            ConfigKey::SidequestEnabled => {
                self.sidequest.as_mut().map(|value| value.enabled = None)
            }
            ConfigKey::SidequestRoot => self.sidequest.as_mut().map(|value| value.root = None),
            ConfigKey::SidequestSetup => self.sidequest.as_mut().map(|value| value.setup = None),
            ConfigKey::SidequestIntegrationMode => self
                .sidequest
                .as_mut()
                .map(|value| value.integration_mode = None),
            ConfigKey::SidequestFinishMode => self
                .sidequest
                .as_mut()
                .map(|value| value.finish_mode = None),
            ConfigKey::SidequestSparse => self.sidequest.as_mut().map(|value| value.sparse = None),
            ConfigKey::SidequestFinishCheck => self
                .sidequest
                .as_mut()
                .map(|value| value.finish_check = None),
            ConfigKey::JournalRingMaxBytes => self
                .journal
                .as_mut()
                .map(|value| value.ring_max_bytes = None),
            ConfigKey::JournalSegmentMaxBytes => self
                .journal
                .as_mut()
                .map(|value| value.segment_max_bytes = None),
            ConfigKey::JournalOutputPreviewCapBytes => self
                .journal
                .as_mut()
                .map(|value| value.output_preview_cap_bytes = None),
            ConfigKey::JournalUndoMaxEntries => self
                .journal
                .as_mut()
                .and_then(|value| value.undo.as_mut())
                .map(|value| value.max_entries = None),
            ConfigKey::JournalUndoMaxBytes => self
                .journal
                .as_mut()
                .and_then(|value| value.undo.as_mut())
                .map(|value| value.max_bytes = None),
            ConfigKey::JournalUndoMinEntries => self
                .journal
                .as_mut()
                .and_then(|value| value.undo.as_mut())
                .map(|value| value.min_entries = None),
            ConfigKey::LifecycleHooksEnabled => self
                .lifecycle_hooks
                .as_mut()
                .map(|value| value.enabled = None),
            ConfigKey::DoctorIndexLockStaleHours => self
                .doctor
                .as_mut()
                .map(|value| value.index_lock_stale_hours = None),
            ConfigKey::RemoteTraceEnabled => self
                .remote
                .as_mut()
                .and_then(|value| value.trace.as_mut())
                .map(|value| value.enabled = None),
            ConfigKey::RemoteTracePath => self
                .remote
                .as_mut()
                .and_then(|value| value.trace.as_mut())
                .map(|value| value.path = None),
            ConfigKey::UpdateSourceRoot => {
                self.update.as_mut().map(|value| value.source_root = None)
            }
        };
        if self.user.as_ref().is_some_and(UserConfig::is_empty) {
            self.user = None;
        }
        if self.pack.as_ref().is_some_and(PackConfig::is_empty) {
            self.pack = None;
        }
        if self.push.as_ref().is_some_and(PushConfig::is_empty) {
            self.push = None;
        }
        if self
            .commit
            .as_ref()
            .is_some_and(|value| value.blocked.is_none())
        {
            self.commit = None;
        }
        if self
            .pull
            .as_ref()
            .is_some_and(|value| value.integration_mode.is_none())
        {
            self.pull = None;
        }
        if self
            .sidequest
            .as_ref()
            .is_some_and(SidequestConfig::is_empty)
        {
            self.sidequest = None;
        }
        if self.journal.as_ref().is_some_and(JournalConfig::is_empty) {
            self.journal = None;
        }
        if self
            .lifecycle_hooks
            .as_ref()
            .is_some_and(LifecycleHooksConfig::is_empty)
        {
            self.lifecycle_hooks = None;
        }
        if self
            .doctor
            .as_ref()
            .is_some_and(|value| value.index_lock_stale_hours.is_none())
        {
            self.doctor = None;
        }
        if let Some(remote) = self.remote.as_mut() {
            if remote
                .trace
                .as_ref()
                .is_some_and(RemoteTraceConfig::is_empty)
            {
                remote.trace = None;
            }
        }
        if self.remote.as_ref().is_some_and(RemoteConfig::is_empty) {
            self.remote = None;
        }
        if self.update.as_ref().is_some_and(UpdateConfig::is_empty) {
            self.update = None;
        }
    }
}

pub(super) fn invalid(message: &str, hint: &str) -> ConfigCommandError {
    ConfigCommandError::Invalid {
        message: message.to_owned(),
        hint: hint.to_owned(),
    }
}

pub(super) fn invalid_usage(message: &str) -> ConfigCommandError {
    invalid(message, "Run 'sd help' for usage.")
}

pub(super) fn config_failure(error: ConfigError) -> ConfigCommandError {
    ConfigCommandError::Failed(error.to_string())
}

pub(crate) enum CommitIdentityError {
    Invalid(String),
    Clock(String),
}

pub(crate) struct ResolvedCommitIdentity {
    pub(crate) name: String,
    pub(crate) email: String,
    pub(crate) timestamp_seconds: i64,
}

pub(crate) fn resolve_commit_identity(
    home_dir: &Path,
    workspace_root: &Path,
    git_root: &Path,
) -> Result<ResolvedCommitIdentity, CommitIdentityError> {
    let resolver = ConfigResolver::new(
        home_dir,
        Some(workspace_root.to_path_buf()),
        BTreeMap::new(),
    )
    .with_git_root(Some(git_root.to_path_buf()));
    let configured_name = resolver
        .resolve(ConfigKey::UserName)
        .map_err(|error| CommitIdentityError::Invalid(error.to_string()))?;
    let configured_email = resolver
        .resolve(ConfigKey::UserEmail)
        .map_err(|error| CommitIdentityError::Invalid(error.to_string()))?;
    let needs_default_name = configured_name
        .as_ref()
        .is_none_or(|value| value.source == ConfigSource::Default);
    if (needs_default_name || configured_email.is_none())
        && resolver
            .git_identity_defaults_forbidden()
            .map_err(|error| CommitIdentityError::Invalid(error.to_string()))?
    {
        return Err(CommitIdentityError::Invalid(
            "soda: Git user.useConfigOnly forbids default commit identity. Configure user.name and user.email."
                .to_owned(),
        ));
    }
    let name = match configured_name {
        Some(value) if value.source != ConfigSource::Default => value.value,
        _ => default_identity_name()?,
    };
    let email = match configured_email {
        Some(value) => value.value,
        None => default_identity_email()?,
    };
    let timestamp_seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| CommitIdentityError::Clock("system clock is before Unix epoch".to_owned()))?
        .as_secs() as i64;
    Ok(ResolvedCommitIdentity {
        name,
        email,
        timestamp_seconds,
    })
}

pub(super) fn default_identity_error(
    field: &str,
    detail: impl fmt::Display,
) -> CommitIdentityError {
    CommitIdentityError::Invalid(format!(
        "soda: cannot determine default user.{field}: {detail}. Configure user.{field}."
    ))
}

pub(super) fn default_identity_name() -> Result<String, CommitIdentityError> {
    let name = match whoami::realname() {
        Ok(name) => name,
        Err(error) => {
            let error = std::io::Error::from(error);
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(default_identity_error("name", error));
            }
            whoami::username().map_err(|error| default_identity_error("name", error))?
        }
    };
    let mut name = name.split(',').next().unwrap_or_default().trim().to_owned();
    if name.contains('&') {
        let mut username =
            whoami::username().map_err(|error| default_identity_error("name", error))?;
        if let Some(first) = username.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        name = name.replace('&', &username);
    }
    if name.is_empty() {
        return Err(default_identity_error("name", "account name is empty"));
    }
    Ok(name)
}

pub(super) fn default_identity_email() -> Result<String, CommitIdentityError> {
    let account = whoami::account().map_err(|error| default_identity_error("email", error))?;
    if account.contains('@') {
        return Ok(account);
    }
    #[cfg(unix)]
    match fs::read_to_string("/etc/mailname") {
        Ok(mailname) => {
            if let Some(domain) = mailname.lines().next().filter(|line| !line.is_empty()) {
                return Ok(format!("{account}@{domain}"));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(default_identity_error("email", error)),
    }
    let hostname = whoami::hostname().map_err(|error| default_identity_error("email", error))?;
    let domain = if hostname.contains('.') {
        hostname
    } else {
        // AI_CANONNAME is the Windows/POSIX getaddrinfo flag, not a retry or size limit.
        const AI_CANONNAME: i32 = 2;
        let hints = dns_lookup::AddrInfoHints {
            flags: AI_CANONNAME,
            ..Default::default()
        };
        let addresses = dns_lookup::getaddrinfo(Some(&hostname), None, Some(hints))
            .map_err(|error| default_identity_error("email", error))?;
        let mut domain = None;
        for address in addresses {
            let address = address.map_err(|error| default_identity_error("email", error))?;
            if let Some(name) = address.canonname.filter(|name| name.contains('.')) {
                domain = Some(name);
                break;
            }
        }
        domain.ok_or_else(|| {
            default_identity_error("email", "account has no qualified email domain")
        })?
    };
    Ok(format!("{account}@{domain}"))
}
