use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LegacyWorkspaceRouting {
    #[serde(rename = "profileDir")]
    pub(super) profile_dir: String,
}

#[derive(Debug)]
pub(super) struct OrderedConfigFile {
    pub(super) repo_defaults: Option<Vec<OrderedRepoDefaultConfig>>,
}

#[derive(Debug)]
pub(super) enum DeferredJson {
    String(String),
    Array(Vec<Self>),
    Object(Vec<(String, Self)>),
    Other,
}

impl<'de> Deserialize<'de> for DeferredJson {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct DeferredJsonVisitor;

        impl<'de> Visitor<'de> for DeferredJsonVisitor {
            type Value = DeferredJson;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E>(self, _value: bool) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_f64<E>(self, _value: f64) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_i64<E>(self, _value: i64) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_none<E>(self) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut values = Vec::new();
                while let Some(value) = sequence.next_element()? {
                    values.push(value);
                }
                Ok(DeferredJson::Array(values))
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::String(value.to_owned()))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::String(value))
            }

            fn visit_u64<E>(self, _value: u64) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut values = Vec::new();
                while let Some((key, value)) = map.next_entry()? {
                    values.push((key, value));
                }
                Ok(DeferredJson::Object(values))
            }
        }

        deserializer.deserialize_any(DeferredJsonVisitor)
    }
}

impl<'de> Deserialize<'de> for OrderedConfigFile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct OrderedConfigFileVisitor;

        impl<'de> Visitor<'de> for OrderedConfigFileVisitor {
            type Value = OrderedConfigFile;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a config object")
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut repo_defaults = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "repoDefaults" => {
                            repo_defaults = Some(map.next_value::<DeferredJson>()?);
                        }
                        _ => {
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }
                let repo_defaults = repo_defaults.map(parse_ordered_repo_defaults).transpose()?;
                Ok(OrderedConfigFile { repo_defaults })
            }
        }

        deserializer.deserialize_map(OrderedConfigFileVisitor)
    }
}

#[derive(Debug)]
pub(super) struct OrderedRepoDefaultConfig {
    pub(super) match_pattern: String,
    pub(super) values: OrderedRepoDefaultValues,
}

#[derive(Debug)]
pub(super) struct OrderedRepoDefaultValues(pub(super) Vec<(String, String)>);

pub(super) fn parse_ordered_repo_defaults<E>(
    value: DeferredJson,
) -> Result<Vec<OrderedRepoDefaultConfig>, E>
where
    E: DeError,
{
    let DeferredJson::Array(entries) = value else {
        return Err(E::custom("expected a repo defaults array"));
    };
    entries
        .into_iter()
        .map(parse_ordered_repo_default)
        .collect()
}

pub(super) fn parse_ordered_repo_default<E>(
    value: DeferredJson,
) -> Result<OrderedRepoDefaultConfig, E>
where
    E: DeError,
{
    let DeferredJson::Object(members) = value else {
        return Err(E::custom("expected a repo default object"));
    };
    let mut match_pattern = None;
    let mut values = None;
    for (key, value) in members {
        match key.as_str() {
            "match" => match_pattern = Some(value),
            "values" => values = Some(value),
            _ => {}
        }
    }
    let match_pattern = match_pattern.ok_or_else(|| E::missing_field("match"))?;
    let values = values.ok_or_else(|| E::missing_field("values"))?;
    Ok(OrderedRepoDefaultConfig {
        match_pattern: deferred_string(match_pattern)?,
        values: parse_ordered_repo_default_values(values)?,
    })
}

pub(super) fn parse_ordered_repo_default_values<E>(
    value: DeferredJson,
) -> Result<OrderedRepoDefaultValues, E>
where
    E: DeError,
{
    let DeferredJson::Object(members) = value else {
        return Err(E::custom("expected an object of repo default values"));
    };
    let mut values = Vec::new();
    for (key, value) in members {
        if let Some(index) = values.iter().position(|(existing, _)| existing == &key) {
            values[index].1 = value;
        } else {
            values.push((key, value));
        }
    }
    let values = values
        .into_iter()
        .map(|(key, value)| deferred_string(value).map(|value| (key, value)))
        .collect::<Result<Vec<_>, E>>()?;
    Ok(OrderedRepoDefaultValues(values))
}

pub(super) fn deferred_string<E>(value: DeferredJson) -> Result<String, E>
where
    E: DeError,
{
    match value {
        DeferredJson::String(value) => Ok(value),
        DeferredJson::Array(_) | DeferredJson::Object(_) | DeferredJson::Other => {
            Err(E::custom("expected a string"))
        }
    }
}

#[derive(Clone)]
pub(super) struct GitIncludeEdge {
    pub(super) condition: Option<String>,
    pub(super) hasconfig_condition: Option<String>,
    pub(super) source_path: Option<PathBuf>,
    pub(super) metadata: gix_config::file::Metadata,
}

pub(super) struct GitRemoteUrl {
    pub(super) subsection: Vec<u8>,
    pub(super) value: Vec<u8>,
}

pub(super) fn collect_eligible_remote_urls(
    source_paths: &[gix_config::file::Metadata],
    home_dir: &Path,
    options: gix_config::file::includes::Options<'_>,
) -> Result<Vec<GitRemoteUrl>, ConfigError> {
    let mut remote_urls = Vec::new();
    for metadata in source_paths {
        collect_eligible_remote_urls_from_file(metadata, 0, home_dir, options, &mut remote_urls)?;
    }
    Ok(remote_urls)
}

pub(super) fn collect_eligible_remote_urls_from_file(
    metadata: &gix_config::file::Metadata,
    depth: u8,
    home_dir: &Path,
    options: gix_config::file::includes::Options<'_>,
    remote_urls: &mut Vec<GitRemoteUrl>,
) -> Result<(), ConfigError> {
    if depth == options.max_depth {
        if options.err_on_max_depth_exceeded {
            return Err(git_include_depth_error(options.max_depth));
        }
        return Ok(());
    }
    let Some(path) = metadata.path.as_deref() else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let Some(config) = git_config_file(metadata)? else {
        return Ok(());
    };
    remote_urls.extend(git_remote_urls(&config));
    for section in config.sections() {
        for edge in git_include_paths_for_section(section, home_dir)? {
            if edge.hasconfig_condition.is_some()
                || !git_include_is_enabled(&edge, remote_urls, options)?
            {
                continue;
            }
            if edge.metadata.path.as_deref().is_some_and(Path::is_file) {
                collect_eligible_remote_urls_from_file(
                    &edge.metadata,
                    depth + 1,
                    home_dir,
                    options,
                    remote_urls,
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn load_git_config_with_includes(
    source_paths: &[gix_config::file::Metadata],
    home_dir: &Path,
    eligible_remote_urls: &[GitRemoteUrl],
    options: gix_config::file::includes::Options<'_>,
) -> Result<gix_config::File, ConfigError> {
    let mut config = gix_config::File::default();
    for metadata in source_paths {
        append_git_config_file(
            &mut config,
            metadata,
            false,
            0,
            home_dir,
            eligible_remote_urls,
            options,
        )?;
    }
    Ok(config)
}

pub(super) fn append_git_config_file(
    target: &mut gix_config::File,
    metadata: &gix_config::file::Metadata,
    reached_through_hasconfig: bool,
    depth: u8,
    home_dir: &Path,
    eligible_remote_urls: &[GitRemoteUrl],
    options: gix_config::file::includes::Options<'_>,
) -> Result<(), ConfigError> {
    if depth == options.max_depth {
        if options.err_on_max_depth_exceeded {
            return Err(git_include_depth_error(options.max_depth));
        }
        return Ok(());
    }
    let Some(path) = metadata.path.as_deref() else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let Some(config) = git_config_file(metadata)? else {
        return Ok(());
    };
    if reached_through_hasconfig && git_file_has_remote_url(&config) {
        return Err(ConfigError::Git(format!(
            "remote URL entries in hasconfig-included Git config are not supported: {}",
            path.display()
        )));
    }
    for section in config.sections() {
        let include_edges = git_include_paths_for_section(section, home_dir)?;
        target.push_section(section.to_owned()).map_err(|error| {
            ConfigError::Git(format!("could not append Git config section: {error}"))
        })?;
        for edge in include_edges {
            if !git_include_is_enabled(&edge, eligible_remote_urls, options)? {
                continue;
            }
            if edge.metadata.path.as_deref().is_some_and(Path::is_file) {
                append_git_config_file(
                    target,
                    &edge.metadata,
                    reached_through_hasconfig || edge.hasconfig_condition.is_some(),
                    depth + 1,
                    home_dir,
                    eligible_remote_urls,
                    options,
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn git_include_depth_error(max_depth: u8) -> ConfigError {
    ConfigError::Git(format!(
        "could not read Git config: The maximum allowed length {max_depth} of the file include chain built by following nested resolve_includes is exceeded"
    ))
}

pub(super) fn git_include_paths_for_section(
    section: gix_config::file::SectionRef<'_>,
    home_dir: &Path,
) -> Result<Vec<GitIncludeEdge>, ConfigError> {
    let section_name = String::from_utf8_lossy(section.header().name().as_ref());
    let source_path = section.meta().path.clone();
    let (condition, hasconfig_condition) = if section_name.eq_ignore_ascii_case("include")
        && section.header().subsection_name().is_none()
    {
        (None, None)
    } else if section_name.eq_ignore_ascii_case("includeIf") {
        let Some(condition) = section.header().subsection_name() else {
            return Ok(Vec::new());
        };
        let condition = String::from_utf8_lossy(condition.as_ref()).into_owned();
        let hasconfig_condition =
            hasconfig_condition(&condition, source_path.as_deref())?.map(str::to_owned);
        (Some(condition), hasconfig_condition)
    } else {
        return Ok(Vec::new());
    };
    let mut includes = Vec::new();
    for include_path in section.body().values("path") {
        let include_path = gix_config::Path::from(include_path)
            .interpolate(gix_config::path::interpolate::Context {
                git_install_dir: None,
                home_dir: Some(home_dir),
                home_for_user: Some(gix_config::path::interpolate::home_for_user),
            })
            .map_err(|error| {
                let source = source_path
                    .as_deref()
                    .map_or_else(|| "<unknown>".to_owned(), |path| path.display().to_string());
                ConfigError::Git(format!(
                    "could not interpolate Git include path in {source}: {error}"
                ))
            })?;
        let include_path = if include_path.is_absolute() {
            include_path
        } else {
            source_path
                .as_deref()
                .and_then(Path::parent)
                .unwrap_or_else(|| Path::new("."))
                .join(include_path)
        };
        let mut metadata = section.meta().clone();
        metadata.path = Some(include_path);
        metadata.level += 1;
        includes.push(GitIncludeEdge {
            condition: condition.clone(),
            hasconfig_condition: hasconfig_condition.clone(),
            source_path: source_path.clone(),
            metadata,
        });
    }
    Ok(includes)
}

pub(super) fn hasconfig_condition<'a>(
    condition: &'a str,
    source_path: Option<&Path>,
) -> Result<Option<&'a str>, ConfigError> {
    let Some(rest) = condition.strip_prefix("hasconfig:") else {
        return Ok(None);
    };
    let malformed = rest
        .split_once(':')
        .is_none_or(|(key_pattern, value_pattern)| {
            key_pattern.trim().is_empty() || value_pattern.trim().is_empty()
        });
    if malformed {
        let source =
            source_path.map_or_else(|| "<unknown>".to_owned(), |path| path.display().to_string());
        return Err(ConfigError::Git(format!(
            "malformed hasconfig include condition in {source}: {condition}"
        )));
    }
    Ok(Some(condition))
}

pub(super) fn git_include_is_enabled(
    edge: &GitIncludeEdge,
    eligible_remote_urls: &[GitRemoteUrl],
    options: gix_config::file::includes::Options<'_>,
) -> Result<bool, ConfigError> {
    if let Some(condition) = edge.hasconfig_condition.as_deref() {
        return Ok(git_hasconfig_condition_matches(
            eligible_remote_urls,
            condition,
        ));
    }
    let Some(condition) = edge.condition.as_deref() else {
        return Ok(true);
    };
    let Some((kind, pattern)) = condition.split_once(':') else {
        return Ok(false);
    };
    match kind {
        "gitdir" => gitdir_condition_matches(pattern, edge.source_path.as_deref(), options, false),
        "gitdir/i" => gitdir_condition_matches(pattern, edge.source_path.as_deref(), options, true),
        _ => Ok(false),
    }
}

pub(super) fn gitdir_condition_matches(
    condition_path: &str,
    source_path: Option<&Path>,
    options: gix_config::file::includes::Options<'_>,
    ignore_case: bool,
) -> Result<bool, ConfigError> {
    let git_dir = options.conditional.git_dir.ok_or_else(|| {
        ConfigError::Git(
            "could not read Git config: git directory is required for gitdir includes".to_owned(),
        )
    })?;
    let mut pattern = gix_config::Path::from(condition_path)
        .interpolate(options.interpolate)
        .map_err(|error| {
            ConfigError::Git(format!(
                "could not interpolate Git include condition {condition_path}: {error}"
            ))
        })?
        .to_string_lossy()
        .replace('\\', "/");
    if let Some(relative) = pattern.strip_prefix("./") {
        let Some(parent) = source_path.and_then(Path::parent) else {
            if options.err_on_missing_config_path {
                return Err(ConfigError::Git(
                    "could not resolve relative gitdir include without a config path".to_owned(),
                ));
            }
            return Ok(false);
        };
        pattern = parent.join(relative).to_string_lossy().replace('\\', "/");
    } else if !Path::new(&pattern).is_absolute() && !pattern.starts_with('/') {
        pattern.insert_str(0, "**/");
    }
    if pattern.ends_with('/') {
        pattern.push_str("**");
    }
    let mut mode = gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL;
    if ignore_case {
        mode |= gix_glob::wildmatch::Mode::IGNORE_CASE;
    }
    let git_dir_text = git_dir.to_string_lossy().replace('\\', "/");
    if git_glob_matches(pattern.as_bytes(), git_dir_text.as_bytes(), mode) {
        return Ok(true);
    }
    let real_git_dir = gix_path::realpath(git_dir)
        .map_err(|error| ConfigError::Git(format!("could not resolve Git directory: {error}")))?;
    let real_git_dir_text = real_git_dir.to_string_lossy().replace('\\', "/");
    #[cfg(not(windows))]
    {
        Ok(git_glob_matches(
            pattern.as_bytes(),
            real_git_dir_text.as_bytes(),
            mode,
        ))
    }
    #[cfg(windows)]
    {
        if git_glob_matches(pattern.as_bytes(), real_git_dir_text.as_bytes(), mode) {
            return Ok(true);
        }
        let canonical_git_dir = crate::workspace_paths::canonical_existing_path(git_dir)
            .to_string_lossy()
            .replace('\\', "/");
        let canonical_git_dir_slash = if canonical_git_dir.ends_with('/') {
            canonical_git_dir.clone()
        } else {
            format!("{canonical_git_dir}/")
        };
        let canonical_pattern =
            canonicalize_windows_gitdir_pattern(&pattern).unwrap_or_else(|| pattern.clone());
        for candidate_pattern in [&pattern, &canonical_pattern] {
            for candidate_dir in [&git_dir_text, &canonical_git_dir, &canonical_git_dir_slash] {
                if git_glob_matches(candidate_pattern.as_bytes(), candidate_dir.as_bytes(), mode) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

#[cfg(windows)]
pub(super) fn canonicalize_windows_gitdir_pattern(pattern: &str) -> Option<String> {
    let prefix_end = pattern
        .find(['*', '?', '['])
        .and_then(|glob_index| pattern[..glob_index].rfind('/'))
        .unwrap_or(pattern.len());
    let literal_prefix = &pattern[..prefix_end];
    if literal_prefix.is_empty() {
        return None;
    }
    let resolved = crate::workspace_paths::canonical_existing_path(Path::new(literal_prefix))
        .to_string_lossy()
        .replace('\\', "/");
    if resolved.eq_ignore_ascii_case(literal_prefix) {
        return None;
    }
    Some(format!("{resolved}{}", &pattern[prefix_end..]))
}

pub(super) fn git_hasconfig_condition_matches(
    remote_urls: &[GitRemoteUrl],
    condition: &str,
) -> bool {
    let Some(rest) = condition.strip_prefix("hasconfig:") else {
        return false;
    };
    let Some((key_pattern, value_pattern)) = rest.split_once(':') else {
        return false;
    };
    let mut key_parts = key_pattern.split('.');
    let (Some(section_pattern), Some(subsection_pattern), Some(key_name), None) = (
        key_parts.next(),
        key_parts.next(),
        key_parts.next(),
        key_parts.next(),
    ) else {
        return false;
    };
    if !key_name.eq_ignore_ascii_case("url")
        || !git_glob_matches(
            section_pattern.as_bytes(),
            b"remote",
            gix_glob::wildmatch::Mode::IGNORE_CASE,
        )
    {
        return false;
    }
    remote_urls.iter().any(|remote| {
        git_glob_matches(
            subsection_pattern.as_bytes(),
            &remote.subsection,
            gix_glob::wildmatch::Mode::empty(),
        ) && git_glob_matches(
            value_pattern.as_bytes(),
            &remote.value,
            gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
        )
    })
}

pub(super) fn git_glob_matches(
    pattern: &[u8],
    value: &[u8],
    mode: gix_glob::wildmatch::Mode,
) -> bool {
    gix_glob::wildmatch(pattern.as_bstr(), value.as_bstr(), mode)
}

pub(super) fn git_remote_subsection(section: &gix_config::file::SectionRef<'_>) -> Option<Vec<u8>> {
    let section_name = String::from_utf8_lossy(section.header().name().as_ref());
    if section_name.eq_ignore_ascii_case("remote") {
        return section.header().subsection_name().map(|name| name.to_vec());
    }
    section_name
        .split_once('.')
        .filter(|(prefix, suffix)| prefix.eq_ignore_ascii_case("remote") && !suffix.is_empty())
        .map(|(_, suffix)| suffix.as_bytes().to_vec())
}

pub(super) fn git_remote_urls(config: &gix_config::File) -> Vec<GitRemoteUrl> {
    let mut urls = Vec::new();
    for section in config.sections() {
        let Some(subsection) = git_remote_subsection(&section) else {
            continue;
        };
        urls.extend(
            section
                .body()
                .values("url")
                .into_iter()
                .map(|value| GitRemoteUrl {
                    subsection: subsection.clone(),
                    value: value.to_vec(),
                }),
        );
    }
    urls
}

pub(super) fn git_file_has_remote_url(config: &gix_config::File) -> bool {
    config.sections().any(|section| {
        git_remote_subsection(&section).is_some() && !section.body().values("url").is_empty()
    })
}

pub(super) fn git_config_file(
    metadata: &gix_config::file::Metadata,
) -> Result<Option<gix_config::File>, ConfigError> {
    gix_config::File::from_paths_metadata(
        std::iter::once(metadata.clone()),
        gix_config::file::init::Options::default(),
    )
    .map_err(|error| ConfigError::Git(format!("could not read Git config: {error}")))
}

pub(super) fn default_value(key: ConfigKey) -> Option<&'static str> {
    match key {
        ConfigKey::UserName => Some("soda"),
        ConfigKey::PackClient => Some("SODA-CLIENT"),
        ConfigKey::PushBlocked => Some("false"),
        ConfigKey::CommitBlocked => Some("false"),
        ConfigKey::PullIntegrationMode => Some("rebase"),
        ConfigKey::SidequestEnabled => Some("true"),
        ConfigKey::SidequestSetup => Some("auto"),
        ConfigKey::SidequestIntegrationMode => Some("rebase"),
        ConfigKey::SidequestFinishMode => Some("squash"),
        ConfigKey::SidequestFinishCheck => Some("off"),
        ConfigKey::JournalRingMaxBytes => Some("16777216"),
        ConfigKey::JournalSegmentMaxBytes => Some("4194304"),
        ConfigKey::JournalOutputPreviewCapBytes => Some("32768"),
        ConfigKey::JournalUndoMaxEntries => Some("25"),
        ConfigKey::JournalUndoMaxBytes => Some("134217728"),
        ConfigKey::JournalUndoMinEntries => Some("10"),
        ConfigKey::LifecycleHooksEnabled => Some("true"),
        // Operator recovery policy, not proof that the lock owner has stopped.
        ConfigKey::DoctorIndexLockStaleHours => Some("24"),
        ConfigKey::RemoteTraceEnabled => Some("false"),
        ConfigKey::UserEmail
        | ConfigKey::SidequestRoot
        | ConfigKey::SidequestSparse
        | ConfigKey::RemoteTracePath
        | ConfigKey::UpdateSourceRoot => None,
    }
}

pub(super) fn validate_config_file(config: &ConfigFile, path: &Path) -> Result<(), ConfigError> {
    if config
        .profile_dir
        .as_deref()
        .is_some_and(|value| value.trim().is_empty() || value.contains('\0'))
    {
        return Err(ConfigError::InvalidField {
            path: path.to_owned(),
            key: "profileDir",
            message: "must be a non-empty path without NUL bytes",
        });
    }
    let fields = [
        (
            ConfigKey::UserName,
            config.user.as_ref().and_then(|value| value.name.as_deref()),
        ),
        (
            ConfigKey::UserEmail,
            config
                .user
                .as_ref()
                .and_then(|value| value.email.as_deref()),
        ),
        (
            ConfigKey::PackClient,
            config
                .pack
                .as_ref()
                .and_then(|value| value.client.as_deref()),
        ),
        (
            ConfigKey::PushBlocked,
            config
                .push
                .as_ref()
                .and_then(|value| value.blocked.as_deref()),
        ),
        (
            ConfigKey::CommitBlocked,
            config
                .commit
                .as_ref()
                .and_then(|value| value.blocked.as_deref()),
        ),
        (
            ConfigKey::PullIntegrationMode,
            config
                .pull
                .as_ref()
                .and_then(|value| value.integration_mode.as_deref()),
        ),
        (
            ConfigKey::SidequestEnabled,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.enabled.as_deref()),
        ),
        (
            ConfigKey::SidequestRoot,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.root.as_deref()),
        ),
        (
            ConfigKey::SidequestSetup,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.setup.as_deref()),
        ),
        (
            ConfigKey::SidequestIntegrationMode,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.integration_mode.as_deref()),
        ),
        (
            ConfigKey::SidequestFinishMode,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.finish_mode.as_deref()),
        ),
        (
            ConfigKey::SidequestSparse,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.sparse.as_deref()),
        ),
        (
            ConfigKey::SidequestFinishCheck,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.finish_check.as_deref()),
        ),
        (
            ConfigKey::JournalRingMaxBytes,
            config
                .journal
                .as_ref()
                .and_then(|value| value.ring_max_bytes.as_deref()),
        ),
        (
            ConfigKey::JournalSegmentMaxBytes,
            config
                .journal
                .as_ref()
                .and_then(|value| value.segment_max_bytes.as_deref()),
        ),
        (
            ConfigKey::JournalOutputPreviewCapBytes,
            config
                .journal
                .as_ref()
                .and_then(|value| value.output_preview_cap_bytes.as_deref()),
        ),
        (
            ConfigKey::JournalUndoMaxEntries,
            config
                .journal
                .as_ref()
                .and_then(|value| value.undo.as_ref())
                .and_then(|value| value.max_entries.as_deref()),
        ),
        (
            ConfigKey::JournalUndoMaxBytes,
            config
                .journal
                .as_ref()
                .and_then(|value| value.undo.as_ref())
                .and_then(|value| value.max_bytes.as_deref()),
        ),
        (
            ConfigKey::JournalUndoMinEntries,
            config
                .journal
                .as_ref()
                .and_then(|value| value.undo.as_ref())
                .and_then(|value| value.min_entries.as_deref()),
        ),
        (
            ConfigKey::LifecycleHooksEnabled,
            config
                .lifecycle_hooks
                .as_ref()
                .and_then(|value| value.enabled.as_deref()),
        ),
        (
            ConfigKey::DoctorIndexLockStaleHours,
            config
                .doctor
                .as_ref()
                .and_then(|value| value.index_lock_stale_hours.as_deref()),
        ),
        (
            ConfigKey::RemoteTraceEnabled,
            config
                .remote
                .as_ref()
                .and_then(|value| value.trace.as_ref())
                .and_then(|value| value.enabled.as_deref()),
        ),
        (
            ConfigKey::RemoteTracePath,
            config
                .remote
                .as_ref()
                .and_then(|value| value.trace.as_ref())
                .and_then(|value| value.path.as_deref()),
        ),
        (
            ConfigKey::UpdateSourceRoot,
            config
                .update
                .as_ref()
                .and_then(|value| value.source_root.as_deref()),
        ),
    ];
    for (key, value) in fields {
        if let Some(value) = value {
            key.validate_mode(value)
                .map_err(|message| ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: key.as_str(),
                    message,
                })?;
            if key == ConfigKey::DoctorIndexLockStaleHours {
                parse_index_lock_stale_age(value).map_err(|message| ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: key.as_str(),
                    message,
                })?;
            }
            if value.trim().is_empty() {
                return Err(ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: key.as_str(),
                    message: "must not be empty.",
                });
            }
            if matches!(
                key,
                ConfigKey::RemoteTracePath | ConfigKey::UpdateSourceRoot
            ) && value.contains('\0')
            {
                return Err(ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: key.as_str(),
                    message: "must not contain NUL bytes.",
                });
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
                return Err(ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: key.as_str(),
                    message: "must be true or false.",
                });
            }
        }
    }
    if let Some(repo_defaults) = config.repo_defaults.as_ref() {
        for entry in repo_defaults {
            if entry.match_pattern.trim().is_empty() {
                return Err(ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: "repoDefaults.match",
                    message: "must not be empty.",
                });
            }
            if entry.values.sidequest_root.is_none()
                && entry.values.sidequest_setup.is_none()
                && entry.values.sidequest_sparse.is_none()
            {
                return Err(ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: "repoDefaults.values",
                    message: "must contain at least one value.",
                });
            }
            for value in [
                entry.values.sidequest_root.as_deref(),
                entry.values.sidequest_setup.as_deref(),
                entry.values.sidequest_sparse.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                if value.trim().is_empty() {
                    return Err(ConfigError::InvalidField {
                        path: path.to_owned(),
                        key: "repoDefaults.values",
                        message: "must not contain empty values.",
                    });
                }
            }
        }
    }
    Ok(())
}
