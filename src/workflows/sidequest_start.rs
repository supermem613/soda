use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::{ConfigKey, ConfigResolver};
use crate::git_engine::GitRepository;
use crate::path_policy::resolve_repo_worktree_path;
use crate::sidequest_registry::{
    mutate_global_sidequests, sidequests_root, try_mutate_global_sidequests, SidequestEntry,
    SidequestMutateError,
};
use crate::stream::{
    register_sidequest_stream_with_context, register_sidequest_worktree_with_context,
    DEFAULT_STREAM,
};
use crate::workspace::validate_changelist_name;
use crate::workspace_init::{cli_workspace_from_repository, ensure_repo_identity_for_repository};

#[derive(Debug)]
pub enum SidequestStartError {
    Disabled,
    Invalid(String),
    Io { path: PathBuf, detail: String },
    Registry(String),
    Repository(String),
    Stream(String),
    Clock(String),
}

impl fmt::Display for SidequestStartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => formatter.write_str(crate::config::SIDEQUEST_DISABLED_MESSAGE),
            Self::Invalid(message)
            | Self::Registry(message)
            | Self::Repository(message)
            | Self::Stream(message)
            | Self::Clock(message) => formatter.write_str(message),
            Self::Io { path, detail } => write!(formatter, "{detail}: {}", path.display()),
        }
    }
}

impl std::error::Error for SidequestStartError {}

#[derive(Debug, Default, Deserialize)]
struct StreamStateView {
    #[serde(default)]
    streams: BTreeMap<String, Value>,
    #[serde(default)]
    current: BTreeMap<String, String>,
}

pub fn run(
    args: &[String],
    repo_root: &Path,
    home_dir: &Path,
) -> Result<Value, SidequestStartError> {
    if !crate::config::sidequests_enabled_for_repo(Some(repo_root), home_dir)
        .map_err(|error| SidequestStartError::Repository(error.to_string()))?
    {
        return Err(SidequestStartError::Disabled);
    }
    let options = parse_args(args)?;
    let name = &options.name;
    validate_changelist_name(name)
        .map_err(|error| SidequestStartError::Invalid(error.to_string()))?;
    if name == DEFAULT_STREAM {
        return Err(SidequestStartError::Invalid(
            "'default' is reserved; choose another sidequest name".to_owned(),
        ));
    }

    let timestamp = timestamp_now()?;
    let repository = GitRepository::discover(repo_root)
        .map_err(|error| SidequestStartError::Repository(error.to_string()))?;
    let repo_root = repository.info().worktree.clone().ok_or_else(|| {
        SidequestStartError::Repository("sidequest start requires a worktree".to_owned())
    })?;
    let repo_root = repo_root.as_path();
    let origin_worktree = worktree_name(&repository)?;
    let streams = read_streams(&repository)?;
    let origin_stream = streams
        .current
        .get(&origin_worktree)
        .cloned()
        .unwrap_or_else(|| DEFAULT_STREAM.to_owned());

    if options.from_stream.is_none() && streams.streams.contains_key(name) {
        return Err(SidequestStartError::Invalid(format!(
            "stream {name} already exists"
        )));
    }
    validate_sparse_paths(repo_root, &options.sparse_paths)?;

    let (integration_mode, finish_mode) = if options.from_stream.is_none() {
        let resolver =
            ConfigResolver::new(home_dir, Some(repo_root.to_path_buf()), BTreeMap::new());
        let resolve = |key| {
            resolver
                .resolve(key)
                .map_err(|error| SidequestStartError::Invalid(error.to_string()))?
                .ok_or_else(|| SidequestStartError::Invalid(format!("missing {key}")))
        };
        let integration = match options.integration_mode {
            Some(mode) => mode,
            None => crate::config::IntegrationMode::parse(
                &resolve(ConfigKey::SidequestIntegrationMode)?.value,
            )
            .map_err(|message| {
                SidequestStartError::Invalid(format!("sidequest.integrationMode {message}"))
            })?,
        };
        let finish = if integration == crate::config::IntegrationMode::Rebase {
            let value = resolve(ConfigKey::SidequestFinishMode)?.value;
            let mode = crate::config::FinishMode::parse(&value).map_err(|message| {
                SidequestStartError::Invalid(format!("sidequest.finishMode {message}"))
            })?;
            Some(mode)
        } else {
            None
        };
        (Some(integration), finish)
    } else {
        (None, None)
    };

    let configured_root = if options.root.as_deref().is_some_and(|root| !root.is_empty()) {
        None
    } else {
        ConfigResolver::new(home_dir, Some(repo_root.to_path_buf()), BTreeMap::new())
            .resolve(ConfigKey::SidequestRoot)
            .map_err(|error| SidequestStartError::Invalid(error.to_string()))?
            .filter(|resolved| resolved.source != crate::config::ConfigSource::Default)
            .map(|resolved| resolved.value)
            .filter(|root| !root.is_empty())
    };
    let chosen_root = options
        .root
        .as_deref()
        .filter(|root| !root.is_empty())
        .or(configured_root.as_deref())
        .map(|root| resolve_repo_worktree_path(repo_root, Path::new(root)))
        .unwrap_or_else(|| sidequests_root(home_dir));
    match fs::metadata(&chosen_root) {
        Ok(metadata) if !metadata.is_dir() => {
            return Err(SidequestStartError::Invalid(format!(
                "sidequest root is not a directory: {}",
                chosen_root.display()
            )))
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(SidequestStartError::Io {
                path: chosen_root.clone(),
                detail: error.to_string(),
            })
        }
    }
    let worktree_path = chosen_root.join(name);
    match fs::symlink_metadata(&worktree_path) {
        Ok(_) => {
            return Err(SidequestStartError::Invalid(format!(
                "sidequest path already exists: {}",
                worktree_path.display()
            )))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(SidequestStartError::Io {
                path: worktree_path.clone(),
                detail: error.to_string(),
            })
        }
    }

    let repo_identity = ensure_repo_identity_for_repository(&repository)
        .map_err(|error| SidequestStartError::Repository(error.to_string()))?
        .into_inner();
    let entry_id = uuid::Uuid::new_v4().to_string();
    let reservation = SidequestEntry {
        entry_id: Some(entry_id.clone()),
        integration_mode,
        finish_mode,
        landing: None,
        name: name.to_owned(),
        path: worktree_path.to_string_lossy().into_owned(),
        wt_name: name.to_owned(),
        origin_wt_name: origin_worktree.clone(),
        repo_root: repo_root.to_string_lossy().into_owned(),
        repo_identity: Some(repo_identity.clone()),
        stream: options
            .from_stream
            .clone()
            .unwrap_or_else(|| name.to_owned()),
        origin_stream: origin_stream.clone(),
        origin_ref: String::new(),
        base_sha: String::new(),
        owner: options.owner.clone(),
        state: "starting".to_owned(),
        created_at: timestamp.clone(),
        merged_commit: None,
        setup: None,
        cow: None,
        metadata: None,
    };
    reserve_sidequest_start(home_dir, name, &worktree_path, reservation)?;

    let start_result = (|| -> Result<Value, SidequestStartError> {
        fs::create_dir_all(&chosen_root).map_err(|error| SidequestStartError::Io {
            path: chosen_root,
            detail: error.to_string(),
        })?;

        let mut created_stream_ref = false;
        let (context, base_sha, stream, origin_stream, origin_ref, state, metadata) =
            if let Some(from_stream) = options.from_stream.as_deref() {
                let inherited = streams.streams.get(from_stream).ok_or_else(|| {
                    SidequestStartError::Invalid(format!("no such stream {from_stream}"))
                })?;
                let remote_branch = inherited
                    .get("remoteBranch")
                    .and_then(Value::as_str)
                    .filter(|branch| !branch.is_empty());
                if remote_branch.is_none() {
                    return Err(SidequestStartError::Invalid(format!(
                        "stream {from_stream} is not PR-backed"
                    )));
                }
                let source_ref = match stream_source_ref(inherited) {
                    Some(source_ref) => source_ref,
                    None => {
                        return Err(SidequestStartError::Invalid(format!(
                            "stream {from_stream} is not PR-backed"
                        )))
                    }
                };
                let reference = repository
                    .resolve_reference(&format!("refs/sd/streams/{from_stream}"))
                    .map_err(|error| SidequestStartError::Stream(error.to_string()))?;
                let target = reference.target.ok_or_else(|| {
                    SidequestStartError::Stream(format!(
                        "stream {from_stream} does not point directly to a commit"
                    ))
                })?;
                let context = cli_workspace_from_repository(repository, timestamp.clone())
                    .map_err(|error| SidequestStartError::Stream(error.to_string()))?;
                let mut inherited_metadata = options.metadata.clone();
                inherited_metadata.insert("pr.sourceRef".to_owned(), source_ref);
                (
                    context,
                    target.to_string(),
                    from_stream.to_owned(),
                    from_stream.to_owned(),
                    format!("refs/sd/streams/{from_stream}"),
                    "published".to_owned(),
                    if inherited_metadata.is_empty() {
                        None
                    } else {
                        Some(inherited_metadata)
                    },
                )
            } else {
                let context = cli_workspace_from_repository(repository, timestamp.clone())
                    .map_err(|error| SidequestStartError::Stream(error.to_string()))?;
                let base_sha = register_sidequest_stream_with_context(&context, name, &timestamp)
                    .map_err(|error| SidequestStartError::Stream(error.to_string()))?;
                created_stream_ref = true;
                let resolved_origin_ref = origin_ref(&context.repository, &origin_stream);
                (
                    context,
                    base_sha,
                    name.to_owned(),
                    origin_stream.clone(),
                    resolved_origin_ref,
                    "active".to_owned(),
                    if options.metadata.is_empty() {
                        None
                    } else {
                        Some(options.metadata.clone())
                    },
                )
            };
        let target = Oid::from_str(&base_sha).map_err(|error| {
            SidequestStartError::Stream(format!(
                "stream {stream} returned an invalid tip {base_sha}: {error}"
            ))
        })?;
        let sparse_path_refs: Vec<&str> = options.sparse_paths.iter().map(String::as_str).collect();
        let sparse_arg = (!sparse_path_refs.is_empty()).then_some(sparse_path_refs.as_slice());
        let (cow_report, child_repository) = match context
            .repository
            .worktree_add_detached_cow_with_repository(&worktree_path, target, sparse_arg)
        {
            Ok(result) => result,
            Err(error) => {
                let start_error = SidequestStartError::Repository(error.to_string());
                let stream_cleanup = if created_stream_ref {
                    context
                        .repository
                        .delete_reference(&format!("refs/sd/streams/{stream}"), Some(target))
                } else {
                    Ok(())
                };
                return match stream_cleanup {
                    Ok(()) => Err(start_error),
                    Err(stream_error) => Err(SidequestStartError::Repository(format!(
                        "{start_error}; could not delete failed stream reference: {stream_error}"
                    ))),
                };
            }
        };

        {
            let preparation = register_sidequest_worktree_with_context(
                &context,
                &child_repository,
                &stream,
                &timestamp,
            )
            .map_err(|error| SidequestStartError::Stream(error.to_string()));
            if let Err(error) = preparation {
                drop(child_repository);
                return Err(cleanup_failed_start_artifacts(
                    &context.repository,
                    &worktree_path,
                    created_stream_ref.then_some((stream.as_str(), target)),
                    error,
                ));
            }
        }
        drop(child_repository);

        let skip_setup_inline = options.setup_mode.as_deref() == Some("off");
        let mut entry = SidequestEntry {
            entry_id: Some(entry_id.clone()),
            integration_mode,
            finish_mode,
            landing: None,
            name: name.to_owned(),
            path: worktree_path.to_string_lossy().into_owned(),
            wt_name: name.to_owned(),
            origin_wt_name: origin_worktree,
            repo_root: repo_root.to_string_lossy().into_owned(),
            repo_identity: Some(repo_identity),
            stream: stream.clone(),
            origin_stream: origin_stream.clone(),
            origin_ref,
            base_sha: base_sha.clone(),
            owner: options.owner.clone(),
            state,
            created_at: timestamp,
            merged_commit: None,
            setup: None,
            cow: Some(cow_report.clone()),
            metadata,
        };
        let result_stream = entry.stream.clone();
        let result_origin_stream = entry.origin_stream.clone();
        let setup = if skip_setup_inline {
            // When setup is explicitly off, run_setup performs no I/O and cannot fail, so
            // recording its skipped outcome in the initial registry write avoids a second fsync.
            let setup = crate::sidequest_process::run_setup(
                &worktree_path,
                options.setup_mode.as_deref(),
                &options.sparse_paths,
            );
            entry.record_setup_outcome(setup.status(), setup.reason());
            if let Err(error) = finalize_sidequest_start(home_dir, name, &entry_id, entry) {
                return Err(cleanup_failed_start_artifacts(
                    &context.repository,
                    &worktree_path,
                    created_stream_ref.then_some((stream.as_str(), target)),
                    error,
                ));
            }
            setup
        } else {
            if let Err(error) = finalize_sidequest_start(home_dir, name, &entry_id, entry) {
                return Err(cleanup_failed_start_artifacts(
                    &context.repository,
                    &worktree_path,
                    created_stream_ref.then_some((stream.as_str(), target)),
                    error,
                ));
            }

            // Setup runs only after the registry write. A skipped or failed bootstrap
            // must not delete the worktree or the registry entry.
            let preserved_hooks_path =
                crate::interlock::capture_managed_hooks_path_for_setup(repo_root);
            let setup = crate::sidequest_process::run_setup(
                &worktree_path,
                options.setup_mode.as_deref(),
                &options.sparse_paths,
            );
            if let Some(expected_hooks_path) = preserved_hooks_path.as_deref() {
                crate::interlock::restore_managed_hooks_path_after_setup(
                    repo_root,
                    expected_hooks_path,
                )
                .map_err(|error| {
                    SidequestStartError::Repository(format!(
                        "could not restore managed git hooks after sidequest setup: {error}"
                    ))
                })?;
            }
            let setup_status = setup.status().to_owned();
            let setup_reason = setup.reason().to_owned();
            mutate_global_sidequests(home_dir, |registry| {
                if let Some(entry) = registry.sidequests.get_mut(name) {
                    if entry.entry_id.as_deref() == Some(entry_id.as_str()) {
                        entry.record_setup_outcome(&setup_status, &setup_reason);
                    }
                }
            })
            .map_err(|error| SidequestStartError::Registry(error.to_string()))?;
            setup
        };

        let mut response = json!({
            "name": name,
            "path": worktree_path.to_string_lossy(),
            "stream": result_stream,
            "originStream": result_origin_stream,
            "owner": options.owner,
            "base": base_sha,
            "status": "started",
            "cow": cow_report,
        });
        if let Value::Object(fields) = &mut response {
            if let Some(mode) = integration_mode {
                fields.insert("integrationMode".to_owned(), json!(mode));
            }
            if let Some(mode) = finish_mode {
                fields.insert("finishMode".to_owned(), json!(mode));
            }
            fields.extend(setup.response_fields());
        }
        Ok(Value::Array(vec![response]))
    })();

    if let Err(error) = start_result {
        if let Err(rollback_error) = release_sidequest_reservation(home_dir, name, &entry_id) {
            return Err(SidequestStartError::Registry(format!(
                "{error}; could not release failed sidequest reservation: {rollback_error}"
            )));
        }
        return Err(error);
    }
    start_result
}

fn reserve_sidequest_start(
    home_dir: &Path,
    name: &str,
    worktree_path: &Path,
    reservation: SidequestEntry,
) -> Result<(), SidequestStartError> {
    let _sample = crate::perf::sample("sidequest:reserve");
    let normalized_worktree = crate::interlock::normalize_path(worktree_path);
    try_mutate_global_sidequests(home_dir, |registry| {
        if registry.sidequests.contains_key(name) {
            return Err(SidequestStartError::Invalid(format!(
                "a sidequest named {name} already exists"
            )));
        }
        if let Some(existing) = registry.sidequests.values().find(|entry| {
            crate::interlock::paths_equal(
                &crate::interlock::normalize_path(Path::new(&entry.path)),
                &normalized_worktree,
            )
        }) {
            return Err(SidequestStartError::Invalid(format!(
                "sidequest path is already reserved by {}: {}",
                existing.name,
                worktree_path.display()
            )));
        }
        registry.sidequests.insert(name.to_owned(), reservation);
        Ok(())
    })
    .map_err(|error| match error {
        SidequestMutateError::Store(store) => SidequestStartError::Registry(store.to_string()),
        SidequestMutateError::Rejected(rejected) => rejected,
    })
}

fn finalize_sidequest_start(
    home_dir: &Path,
    name: &str,
    entry_id: &str,
    entry: SidequestEntry,
) -> Result<(), SidequestStartError> {
    let _sample = crate::perf::sample("sidequest:save-registry");
    try_mutate_global_sidequests(home_dir, |registry| {
        let matches = registry
            .sidequests
            .get(name)
            .is_some_and(|current| current.entry_id.as_deref() == Some(entry_id));
        if !matches {
            return Err(SidequestStartError::Registry(format!(
                "sidequest reservation for {name} was replaced concurrently"
            )));
        }
        registry.sidequests.insert(name.to_owned(), entry);
        Ok(())
    })
    .map_err(|error| match error {
        SidequestMutateError::Store(store) => SidequestStartError::Registry(store.to_string()),
        SidequestMutateError::Rejected(rejected) => rejected,
    })
}

fn release_sidequest_reservation(
    home_dir: &Path,
    name: &str,
    entry_id: &str,
) -> Result<(), String> {
    mutate_global_sidequests(home_dir, |registry| {
        if registry.sidequests.get(name).is_some_and(|entry| {
            entry.entry_id.as_deref() == Some(entry_id) && entry.state == "starting"
        }) {
            registry.sidequests.remove(name);
        }
    })
    .map(|_| ())
    .map_err(|error| error.to_string())
}

fn cleanup_failed_start_artifacts(
    repository: &GitRepository,
    worktree_path: &Path,
    created_stream: Option<(&str, Oid)>,
    error: SidequestStartError,
) -> SidequestStartError {
    let worktree_cleanup = repository.worktree_remove_force(worktree_path);
    let stream_cleanup = if let Some((stream, target)) = created_stream {
        repository.delete_reference(&format!("refs/sd/streams/{stream}"), Some(target))
    } else {
        Ok(())
    };
    match (worktree_cleanup, stream_cleanup) {
        (Ok(()), Ok(())) => error,
        (Err(worktree_error), Ok(())) => SidequestStartError::Repository(format!(
            "{error}; could not remove failed sidequest worktree: {worktree_error}"
        )),
        (Ok(()), Err(stream_error)) => SidequestStartError::Repository(format!(
            "{error}; could not delete failed stream reference: {stream_error}"
        )),
        (Err(worktree_error), Err(stream_error)) => SidequestStartError::Repository(format!(
            "{error}; could not remove failed sidequest worktree: {worktree_error}; \
             could not delete failed stream reference: {stream_error}"
        )),
    }
}

struct StartOptions {
    name: String,
    metadata: BTreeMap<String, String>,
    sparse_paths: Vec<String>,
    from_stream: Option<String>,
    setup_mode: Option<String>,
    integration_mode: Option<crate::config::IntegrationMode>,
    owner: Option<String>,
    root: Option<String>,
}

fn parse_args(args: &[String]) -> Result<StartOptions, SidequestStartError> {
    if args.len() < 2 || args[0] != "start" {
        return Err(SidequestStartError::Invalid(
            "usage: sidequest start <name>".to_owned(),
        ));
    }
    let name = args[1].clone();
    let mut metadata = BTreeMap::new();
    let mut sparse_paths = Vec::new();
    let mut from_stream = None;
    let mut setup_mode = None;
    let mut integration_mode = None;
    let mut owner = None;
    let mut root = None;
    let mut index = 2;
    while index < args.len() {
        let option = &args[index];
        let value = args
            .get(index + 1)
            .ok_or_else(|| SidequestStartError::Invalid(format!("{option} requires a value")))?;
        match option.as_str() {
            "-p" => {
                let (key, value) = value.split_once('=').ok_or_else(|| {
                    SidequestStartError::Invalid("metadata must use key=value".to_owned())
                })?;
                if key.is_empty() {
                    return Err(SidequestStartError::Invalid(
                        "metadata key must not be empty".to_owned(),
                    ));
                }
                metadata.insert(key.to_owned(), value.to_owned());
            }
            "-w" => {
                if value.is_empty() {
                    return Err(SidequestStartError::Invalid(
                        "sparse path must not contain an empty segment".to_owned(),
                    ));
                }
                sparse_paths.push(value.to_owned());
            }
            "-O" => {
                if value.is_empty() {
                    return Err(SidequestStartError::Invalid(
                        "owner must not be empty".to_owned(),
                    ));
                }
                if owner.replace(value.to_owned()).is_some() {
                    return Err(SidequestStartError::Invalid(
                        "-O may be specified only once".to_owned(),
                    ));
                }
            }
            "-l" => {
                root = Some(value.to_owned());
            }
            "-s" => {
                if setup_mode.replace(value.to_owned()).is_some() {
                    return Err(SidequestStartError::Invalid(
                        "-s may be specified only once".to_owned(),
                    ));
                }
                if !matches!(value.as_str(), "auto" | "install" | "off") {
                    return Err(SidequestStartError::Invalid(
                        "setup mode must be auto, install, or off".to_owned(),
                    ));
                }
            }
            "-M" => {
                let mode = crate::config::IntegrationMode::parse(value)
                    .map_err(|message| SidequestStartError::Invalid(format!("-M {message}")))?;
                if integration_mode.replace(mode).is_some() {
                    return Err(SidequestStartError::Invalid(
                        "-M may be specified only once".to_owned(),
                    ));
                }
            }
            "-e" => {
                if from_stream.replace(value.to_owned()).is_some() {
                    return Err(SidequestStartError::Invalid(
                        "-e may be specified only once".to_owned(),
                    ));
                }
            }
            _ => {
                return Err(SidequestStartError::Invalid(format!(
                    "unknown start option {option}"
                )))
            }
        }
        index += 2;
    }
    if integration_mode.is_some() && from_stream.is_some() {
        return Err(SidequestStartError::Invalid(
            "-M cannot be used with -e; a PR-backed sidequest has no local integration mode"
                .to_owned(),
        ));
    }
    Ok(StartOptions {
        name,
        metadata,
        sparse_paths,
        from_stream,
        setup_mode,
        integration_mode,
        owner,
        root,
    })
}

fn validate_sparse_paths(
    repo_root: &Path,
    sparse_paths: &[String],
) -> Result<(), SidequestStartError> {
    for sparse_path in sparse_paths {
        if sparse_path.is_empty()
            || sparse_path
                .split(['/', '\\'])
                .any(|segment| segment.is_empty())
        {
            return Err(SidequestStartError::Invalid(
                "sparse path must not contain an empty segment".to_owned(),
            ));
        }

        let mut candidate = repo_root.to_path_buf();
        for component in Path::new(sparse_path).components() {
            match component {
                std::path::Component::Prefix(_)
                | std::path::Component::RootDir
                | std::path::Component::ParentDir => {
                    if matches!(component, std::path::Component::ParentDir) {
                        if !candidate.pop() || !candidate.starts_with(repo_root) {
                            return Err(SidequestStartError::Invalid(format!(
                                "sparse path escapes the repository: {sparse_path}"
                            )));
                        }
                    } else {
                        return Err(SidequestStartError::Invalid(format!(
                            "sparse path must be relative to the repository: {sparse_path}"
                        )));
                    }
                }
                std::path::Component::CurDir => {}
                std::path::Component::Normal(segment) => {
                    candidate.push(segment);
                    match fs::symlink_metadata(&candidate) {
                        Ok(metadata) if metadata.file_type().is_symlink() => {
                            return Err(SidequestStartError::Invalid(format!(
                                "sparse path must not use a symlink: {sparse_path}"
                            )));
                        }
                        Ok(_) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(SidequestStartError::Io {
                                path: candidate,
                                detail: error.to_string(),
                            })
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn stream_source_ref(stream: &Value) -> Option<String> {
    stream
        .get("pr")
        .and_then(Value::as_object)
        .and_then(|pr| pr.get("sourceRef"))
        .and_then(Value::as_str)
        .filter(|source_ref| !source_ref.is_empty())
        .map(str::to_owned)
}

fn read_streams(repository: &GitRepository) -> Result<StreamStateView, SidequestStartError> {
    let path = crate::workspace_paths::WorkspacePaths::from_common_git_dir(
        &repository.info().common_git_dir,
    )
    .ok_or_else(|| {
        SidequestStartError::Repository("repository common git directory has no parent".to_owned())
    })?
    .streams_path();
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StreamStateView::default())
        }
        Err(error) => {
            return Err(SidequestStartError::Io {
                path,
                detail: error.to_string(),
            })
        }
    };
    serde_json::from_str(&contents).map_err(|error| {
        SidequestStartError::Invalid(format!(
            "could not parse stream state {}: {error}",
            path.display()
        ))
    })
}

fn worktree_name(repository: &GitRepository) -> Result<String, SidequestStartError> {
    let info = repository.info();
    if info.git_dir == info.common_git_dir {
        return Ok("main".to_owned());
    }
    info.git_dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            SidequestStartError::Repository("could not derive the current worktree name".to_owned())
        })
}

fn origin_ref(repository: &GitRepository, origin_stream: &str) -> String {
    if origin_stream != DEFAULT_STREAM {
        return format!("refs/sd/streams/{origin_stream}");
    }
    repository
        .info()
        .head_name
        .clone()
        .unwrap_or_else(|| format!("refs/sd/streams/{DEFAULT_STREAM}"))
}

fn timestamp_now() -> Result<String, SidequestStartError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SidequestStartError::Clock("system clock is before Unix epoch".to_owned()))?;
    let days = (elapsed.as_secs() / 86_400) as i64;
    let seconds = elapsed.as_secs() % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 {
        z / 146_097
    } else {
        (z - 146_096) / 146_097
    };
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = month_part + if month_part < 10 { 3 } else { -9 };
    let year = year + if month <= 2 { 1 } else { 0 };
    let hour = seconds / 3_600;
    let minute = (seconds % 3_600) / 60;
    let second = seconds % 60;
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidequest_registry::read_global_sidequests;
    use crate::workspace_init::ensure_repo_identity;
    use git2::{IndexAddOption, Repository, Signature};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        repo: PathBuf,
        home: PathBuf,
        head: String,
    }

    impl Fixture {
        fn new(label: &str) -> Result<Self, Box<dyn std::error::Error>> {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("soda-sidequest-start-{label}-{id}"));
            let repo = root.join("repo");
            let home = root.join("home");
            let mut fixture = Self {
                repo,
                home,
                head: String::new(),
            };
            fs::create_dir_all(&fixture.repo)?;
            fs::create_dir_all(&fixture.home)?;
            let repository = Repository::init(&fixture.repo)?;
            fs::write(fixture.repo.join("README.md"), "initial\n")?;
            let mut index = repository.index()?;
            index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)?;
            let tree_id = index.write_tree()?;
            let tree = repository.find_tree(tree_id)?;
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")?;
            let commit =
                repository.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])?;
            fixture.head = commit.to_string();
            Ok(fixture)
        }

        fn commit_files(&self, files: &[(&str, &str)]) -> Result<(), Box<dyn std::error::Error>> {
            let repository = Repository::open(&self.repo)?;
            for (path, contents) in files {
                let file_path = self.repo.join(path);
                if let Some(parent) = file_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(file_path, contents)?;
            }
            let mut index = repository.index()?;
            index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)?;
            let tree_id = index.write_tree()?;
            let tree = repository.find_tree(tree_id)?;
            let parent = repository.head()?.peel_to_commit()?;
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")?;
            repository.commit(
                Some("HEAD"),
                &signature,
                &signature,
                "add files",
                &tree,
                &[&parent],
            )?;
            Ok(())
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let Some(root) = self.repo.parent() else {
                panic!("could not clean up sidequest test fixture: repository has no parent");
            };
            match fs::remove_dir_all(root) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!(
                    "could not clean up sidequest test fixture {}: {error}",
                    root.display()
                ),
            }
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    struct StartSnapshot {
        head: Vec<u8>,
        refs: BTreeMap<String, Option<String>>,
        index: Option<Vec<u8>>,
        worktree: BTreeMap<PathBuf, Vec<u8>>,
        streams: Option<Vec<u8>>,
        registry: Option<Vec<u8>>,
    }

    fn optional_bytes(path: &Path) -> Option<Vec<u8>> {
        match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("read snapshot path {}: {error}", path.display()),
        }
    }

    fn collect_worktree_bytes(
        root: &Path,
        current: &Path,
        files: &mut BTreeMap<PathBuf, Vec<u8>>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        for entry in fs::read_dir(current)? {
            let entry = entry?;
            let path = entry.path();
            let relative = path.strip_prefix(root)?;
            if relative.components().next()
                == Some(std::path::Component::Normal(std::ffi::OsStr::new(".git")))
            {
                continue;
            }
            let file_type = fs::symlink_metadata(&path)?.file_type();
            if file_type.is_dir() {
                collect_worktree_bytes(root, &path, files)?;
            } else if file_type.is_file() {
                files.insert(relative.to_path_buf(), fs::read(&path)?);
            } else if file_type.is_symlink() {
                files.insert(
                    relative.to_path_buf(),
                    fs::read_link(&path)?
                        .to_str()
                        .ok_or("fixture symlink target is not UTF-8")?
                        .as_bytes()
                        .to_vec(),
                );
            }
        }
        Ok(())
    }

    fn start_snapshot(fixture: &Fixture) -> Result<StartSnapshot, Box<dyn std::error::Error>> {
        let repository = Repository::open(&fixture.repo)?;
        let mut refs = BTreeMap::new();
        for reference in repository.references()? {
            let reference = reference?;
            if let Ok(name) = reference.name() {
                refs.insert(
                    name.to_owned(),
                    reference.target().map(|target| target.to_string()),
                );
            }
        }
        let mut worktree = BTreeMap::new();
        collect_worktree_bytes(&fixture.repo, &fixture.repo, &mut worktree)?;
        let head = fs::read(repository.path().join("HEAD"))?;
        Ok(StartSnapshot {
            head,
            refs,
            index: optional_bytes(&repository.path().join("index")),
            worktree,
            streams: optional_bytes(&fixture.repo.join(".sd").join("streams.json")),
            registry: optional_bytes(&fixture.home.join(".sd").join("sidequests.json")),
        })
    }

    fn assert_started_at_root(
        fixture: &Fixture,
        name: &str,
        result: &Value,
        expected_root: &Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let expected_path = expected_root.join(name);
        let observed_path = PathBuf::from(
            result[0]["path"]
                .as_str()
                .ok_or("start response path is not a string")?,
        );
        assert!(
            crate::interlock::paths_equal(&observed_path, &expected_path),
            "start response path mismatch: observed={}, expected={}",
            observed_path.display(),
            expected_path.display()
        );
        let keys = result[0]
            .as_object()
            .ok_or("start response record is not an object")?
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            keys,
            [
                "base",
                "bootstrapReason",
                "bootstrapStatus",
                "cow",
                "finishMode",
                "integrationMode",
                "name",
                "originStream",
                "owner",
                "path",
                "status",
                "stream",
            ]
            .into_iter()
            .collect()
        );
        assert_eq!(result[0]["originStream"], DEFAULT_STREAM);
        assert_eq!(result[0]["base"], fixture.head);
        assert_eq!(result[0]["status"], "started");
        assert_eq!(result[0]["owner"], Value::Null);
        assert!(expected_path.is_dir());
        let registry = read_global_sidequests(&fixture.home)?;
        let entry = &registry.sidequests[name];
        assert!(
            crate::interlock::paths_equal(Path::new(&entry.path), &expected_path),
            "registry sidequest path mismatch: observed={}, expected={}",
            entry.path,
            expected_path.display()
        );
        assert_eq!(entry.origin_stream, DEFAULT_STREAM);
        assert_eq!(entry.base_sha, fixture.head);
        assert_eq!(entry.state, "active");
        Ok(())
    }

    fn args(name: &str) -> Vec<String> {
        vec!["start".to_owned(), name.to_owned()]
    }

    fn sample_entry(name: &str) -> SidequestEntry {
        SidequestEntry {
            entry_id: None,
            integration_mode: None,
            finish_mode: None,
            landing: None,
            name: name.to_owned(),
            path: format!(r"C:\sidequests\{name}"),
            wt_name: name.to_owned(),
            origin_wt_name: "main".to_owned(),
            repo_root: r"C:\repo".to_owned(),
            repo_identity: None,
            stream: name.to_owned(),
            origin_stream: DEFAULT_STREAM.to_owned(),
            origin_ref: "refs/heads/main".to_owned(),
            base_sha: "abc".to_owned(),
            owner: None,
            state: "active".to_owned(),
            created_at: "2026-09-27T00:00:00Z".to_owned(),
            merged_commit: None,
            setup: None,
            cow: None,
            metadata: None,
        }
    }

    #[test]
    fn start_explicit_root_preserves_default_and_relative_semantics(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let absolute_fixture = Fixture::new("absolute-root")?;
        let absolute_root = absolute_fixture
            .repo
            .parent()
            .ok_or("absolute fixture repository has no parent")?
            .join("external-sidequests");
        let mut absolute_args = args("absolute");
        absolute_args.extend([
            "-l".to_owned(),
            absolute_root.to_string_lossy().into_owned(),
        ]);
        let absolute_result = run(
            &absolute_args,
            &absolute_fixture.repo,
            &absolute_fixture.home,
        )?;
        assert_started_at_root(
            &absolute_fixture,
            "absolute",
            &absolute_result,
            &absolute_root,
        )?;
        assert_eq!(
            GitRepository::discover(&absolute_fixture.repo)?.info().head,
            Some(absolute_fixture.head.clone())
        );

        let relative_fixture = Fixture::new("relative-root")?;
        let relative_path = Path::new("..").join("owned-root");
        let relative_value = relative_path
            .to_str()
            .ok_or("relative root path is not UTF-8")?;
        let relative_root =
            resolve_repo_worktree_path(&relative_fixture.repo, Path::new(relative_value));
        let mut relative_args = args("relative");
        relative_args.extend(["-l".to_owned(), relative_value.to_owned()]);
        let relative_result = run(
            &relative_args,
            &relative_fixture.repo,
            &relative_fixture.home,
        )?;
        assert_started_at_root(
            &relative_fixture,
            "relative",
            &relative_result,
            &relative_root,
        )?;
        assert_eq!(
            GitRepository::discover(&relative_fixture.repo)?.info().head,
            Some(relative_fixture.head.clone())
        );

        let default_fixture = Fixture::new("default-root")?;
        let default_root = sidequests_root(&default_fixture.home);
        let omitted_result = run(
            &args("omitted-root"),
            &default_fixture.repo,
            &default_fixture.home,
        )?;
        assert_started_at_root(
            &default_fixture,
            "omitted-root",
            &omitted_result,
            &default_root,
        )?;

        let mut empty_args = args("empty-root");
        empty_args.extend(["-l".to_owned(), String::new()]);
        let empty_result = run(&empty_args, &default_fixture.repo, &default_fixture.home)?;
        assert_started_at_root(&default_fixture, "empty-root", &empty_result, &default_root)?;

        let first_root = default_fixture
            .repo
            .parent()
            .ok_or("default fixture repository has no parent")?
            .join("ignored-root");
        let last_root = default_fixture
            .repo
            .parent()
            .ok_or("default fixture repository has no parent")?
            .join("last-root");
        let mut duplicate_args = args("duplicate-root");
        duplicate_args.extend([
            "-l".to_owned(),
            first_root.to_string_lossy().into_owned(),
            "-l".to_owned(),
            last_root.to_string_lossy().into_owned(),
        ]);
        let duplicate_result = run(
            &duplicate_args,
            &default_fixture.repo,
            &default_fixture.home,
        )?;
        assert_started_at_root(
            &default_fixture,
            "duplicate-root",
            &duplicate_result,
            &last_root,
        )?;
        Ok(())
    }

    #[test]
    fn start_root_refusal_preserves_origin_and_registry() -> Result<(), Box<dyn std::error::Error>>
    {
        let file_fixture = Fixture::new("file-root-refusal")?;
        let file_root = file_fixture
            .repo
            .parent()
            .ok_or("file-root fixture repository has no parent")?
            .join("not-a-directory");
        let file_bytes = b"preserve root file\n";
        fs::write(&file_root, file_bytes)?;
        let before_file = start_snapshot(&file_fixture)?;
        let mut file_args = args("file-root-child");
        file_args.extend(["-l".to_owned(), file_root.to_string_lossy().into_owned()]);
        let file_error = run(&file_args, &file_fixture.repo, &file_fixture.home)
            .expect_err("refuse regular-file root");
        assert!(matches!(file_error, SidequestStartError::Invalid(_)));
        assert!(file_error
            .to_string()
            .contains("sidequest root is not a directory"));
        assert_eq!(start_snapshot(&file_fixture)?, before_file);
        assert_eq!(fs::read(&file_root)?, file_bytes);

        let occupied_fixture = Fixture::new("occupied-root-refusal")?;
        let occupied_root = occupied_fixture
            .repo
            .parent()
            .ok_or("occupied-root fixture repository has no parent")?
            .join("occupied-root");
        let occupied_child = occupied_root.join("occupied-child");
        fs::create_dir_all(&occupied_child)?;
        let marker = occupied_child.join("marker");
        let marker_bytes = b"preserve occupied child\n";
        fs::write(&marker, marker_bytes)?;
        let before_occupied = start_snapshot(&occupied_fixture)?;
        let mut occupied_args = args("occupied-child");
        occupied_args.extend([
            "-l".to_owned(),
            occupied_root.to_string_lossy().into_owned(),
        ]);
        let occupied_error = run(
            &occupied_args,
            &occupied_fixture.repo,
            &occupied_fixture.home,
        )
        .expect_err("refuse occupied child path");
        assert!(matches!(occupied_error, SidequestStartError::Invalid(_)));
        assert!(occupied_error
            .to_string()
            .contains("sidequest path already exists"));
        assert_eq!(start_snapshot(&occupied_fixture)?, before_occupied);
        assert_eq!(fs::read(&marker)?, marker_bytes);
        Ok(())
    }

    #[test]
    fn start_creates_detached_worktree_registry_entry_and_preserves_head(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("success")?;
        let before = GitRepository::discover(&fixture.repo)?.info().head.clone();
        let result = run(&args("alpha"), &fixture.repo, &fixture.home)?;
        let after = GitRepository::discover(&fixture.repo)?.info().head.clone();

        assert_eq!(before, after);
        assert_eq!(result[0]["name"], "alpha");
        assert_eq!(result[0]["stream"], "alpha");
        assert_eq!(result[0]["status"], "started");
        assert_eq!(result[0]["base"], fixture.head);
        assert!(fixture
            .home
            .join(".sd")
            .join("sidequests")
            .join("alpha")
            .is_dir());
        let registry = read_global_sidequests(&fixture.home)?;
        let entry = &registry.sidequests["alpha"];
        assert_eq!(entry.base_sha, fixture.head);
        assert_eq!(entry.origin_stream, DEFAULT_STREAM);
        assert_eq!(entry.state, "active");
        assert!(entry.created_at.ends_with('Z'));
        Ok(())
    }

    #[test]
    fn start_rejects_an_existing_global_sidequest_name() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("duplicate")?;
        mutate_global_sidequests(&fixture.home, |registry| {
            registry
                .sidequests
                .insert("alpha".to_owned(), sample_entry("alpha"));
        })?;

        let error = run(&args("alpha"), &fixture.repo, &fixture.home).expect_err("duplicate");
        assert!(error
            .to_string()
            .contains("sidequest named alpha already exists"));
        assert!(!error.to_string().starts_with("soda:"));
        assert!(!fixture
            .home
            .join(".sd")
            .join("sidequests")
            .join("alpha")
            .exists());
        Ok(())
    }

    #[test]
    fn start_rejects_default_and_missing_names() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("invalid")?;
        let default_error =
            run(&args(DEFAULT_STREAM), &fixture.repo, &fixture.home).expect_err("default");
        assert!(default_error.to_string().contains("'default' is reserved"));

        let missing_error =
            run(&["start".to_owned()], &fixture.repo, &fixture.home).expect_err("missing");
        assert!(missing_error
            .to_string()
            .contains("usage: sidequest start <name>"));
        Ok(())
    }

    #[test]
    fn start_records_repeatable_metadata_and_rejects_empty_metadata_keys(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("metadata")?;
        let mut start_args = args("metadata");
        start_args.extend([
            "-p".to_owned(),
            "run.host=claude".to_owned(),
            "-p".to_owned(),
            "run.sessionRef=abc".to_owned(),
        ]);
        run(&start_args, &fixture.repo, &fixture.home)?;

        let registry = read_global_sidequests(&fixture.home)?;
        let metadata = registry.sidequests["metadata"]
            .metadata
            .as_ref()
            .ok_or("metadata missing")?;
        assert_eq!(metadata["run.host"], "claude");
        assert_eq!(metadata["run.sessionRef"], "abc");

        let mut invalid_args = args("invalid-metadata");
        invalid_args.extend(["-p".to_owned(), "=value".to_owned()]);
        let error = run(&invalid_args, &fixture.repo, &fixture.home).expect_err("empty key");
        assert!(error.to_string().contains("metadata key must not be empty"));
        Ok(())
    }

    #[test]
    fn start_creates_a_sparse_worktree_for_each_requested_path(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("sparse")?;
        fixture.commit_files(&[
            ("src/main.rs", "fn main() {}\n"),
            ("docs/guide.md", "guide\n"),
        ])?;
        let mut start_args = args("sparse");
        start_args.extend(["-w".to_owned(), "src".to_owned()]);

        run(&start_args, &fixture.repo, &fixture.home)?;

        let worktree = fixture.home.join(".sd").join("sidequests").join("sparse");
        let checked_out =
            fs::read_to_string(worktree.join("src").join("main.rs"))?.replace("\r\n", "\n");
        assert_eq!(checked_out, "fn main() {}\n");
        assert!(!worktree.join("docs").join("guide.md").exists());
        Ok(())
    }

    #[test]
    fn start_rejects_sparse_symlinks_before_registering_the_sidequest(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("symlink")?;
        let target = fixture
            .repo
            .parent()
            .ok_or("fixture root has no parent")?
            .join("outside");
        fs::create_dir_all(&target)?;
        let link = fixture.repo.join("linked");
        #[cfg(unix)]
        let created = std::os::unix::fs::symlink(&target, &link);
        #[cfg(windows)]
        let created = std::os::windows::fs::symlink_dir(&target, &link);
        match created {
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(1314) => return Ok(()),
            Err(error) => return Err(Box::new(error)),
        }

        let mut start_args = args("symlink");
        start_args.extend(["-w".to_owned(), "linked".to_owned()]);
        let error = run(&start_args, &fixture.repo, &fixture.home).expect_err("symlink");
        assert!(error.to_string().contains("symlink"));
        let registry = read_global_sidequests(&fixture.home)?;
        assert!(!registry.sidequests.contains_key("symlink"));
        Ok(())
    }

    #[test]
    fn start_from_stream_marks_the_sidequest_published_without_moving_head(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("from-stream")?;
        let repository = Repository::open(&fixture.repo)?;
        repository.reference(
            "refs/sd/streams/review",
            Oid::from_str(&fixture.head)?,
            true,
            "test review stream",
        )?;
        ensure_repo_identity(&fixture.repo)?;
        fs::write(
            fixture.repo.join(".sd").join("streams.json"),
            serde_json::to_vec_pretty(&json!({
                "schemaVersion": 4,
                "streams": {
                    "default": {
                        "name": "default",
                        "createdAt": "2026-09-27T00:00:00Z"
                    },
                    "review": {
                        "name": "review",
                        "createdAt": "2026-09-27T00:00:00Z",
                        "remoteBranch": "review",
                        "pr": {
                            "sourceRef": "refs/heads/review"
                        }
                    }
                },
                "current": {
                    "main": "default"
                }
            }))?,
        )?;
        let before = GitRepository::discover(&fixture.repo)?.info().head.clone();

        let mut start_args = args("published");
        start_args.extend([
            "-e".to_owned(),
            "review".to_owned(),
            "-p".to_owned(),
            "run.host=claude".to_owned(),
        ]);
        let result = run(&start_args, &fixture.repo, &fixture.home)?;
        let after = GitRepository::discover(&fixture.repo)?.info().head.clone();

        assert_eq!(before, after);
        assert_eq!(result[0]["stream"], "review");
        assert_eq!(result[0]["status"], "started");
        let registry = read_global_sidequests(&fixture.home)?;
        let entry = &registry.sidequests["published"];
        assert_eq!(entry.stream, "review");
        assert_eq!(entry.origin_stream, "review");
        assert_eq!(entry.origin_ref, "refs/sd/streams/review");
        let metadata = entry.metadata.as_ref().ok_or("metadata missing")?;
        assert_eq!(metadata["pr.sourceRef"], "refs/heads/review");
        Ok(())
    }

    #[test]
    fn failed_setup_keeps_the_registered_sidequest() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("setup")?;
        let mut start_args = args("setup");
        start_args.extend(["-s".to_owned(), "install".to_owned()]);

        let result = run(&start_args, &fixture.repo, &fixture.home)?;

        assert_eq!(result[0]["bootstrapStatus"], "failed");
        let registry = read_global_sidequests(&fixture.home)?;
        let entry = &registry.sidequests["setup"];
        assert_eq!(entry.setup.as_deref(), Some("failed"));
        assert!(fixture
            .home
            .join(".sd")
            .join("sidequests")
            .join("setup")
            .exists());
        Ok(())
    }

    #[test]
    fn start_records_the_requested_owner() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("owner")?;
        let mut start_args = args("owner");
        start_args.extend(["-O".to_owned(), "alice".to_owned()]);

        let result = run(&start_args, &fixture.repo, &fixture.home)?;

        assert_eq!(result[0]["owner"], "alice");
        let registry = read_global_sidequests(&fixture.home)?;
        let entry = &registry.sidequests["owner"];
        assert_eq!(entry.owner.as_deref(), Some("alice"));
        Ok(())
    }

    #[test]
    fn start_uses_configured_sidequest_root_and_cli_flag_overrides_it(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("config-root")?;
        let configured_root = fixture
            .repo
            .parent()
            .ok_or("fixture repository has no parent")?
            .join("configured-sidequests");
        let override_root = fixture
            .repo
            .parent()
            .ok_or("fixture repository has no parent")?
            .join("override-sidequests");
        let config_dir = fixture.home.join(".sd");
        fs::create_dir_all(&config_dir)?;
        fs::write(
            config_dir.join("config.json"),
            serde_json::to_string(&json!({
                "version": 1,
                "sidequest": {
                    "root": configured_root.to_string_lossy()
                }
            }))?,
        )?;

        let from_config = run(&args("from-config"), &fixture.repo, &fixture.home)?;
        assert_eq!(
            PathBuf::from(from_config[0]["path"].as_str().ok_or("path string")?),
            configured_root.join("from-config")
        );

        let mut override_args = args("from-flag");
        override_args.extend([
            "-l".to_owned(),
            override_root.to_string_lossy().into_owned(),
        ]);
        let from_flag = run(&override_args, &fixture.repo, &fixture.home)?;
        assert_eq!(
            PathBuf::from(from_flag[0]["path"].as_str().ok_or("path string")?),
            override_root.join("from-flag")
        );
        Ok(())
    }

    #[test]
    fn start_reports_and_persists_cow_status() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("cow-report")?;
        let result = run(&args("cow-check"), &fixture.repo, &fixture.home)?;
        let cow = result[0]["cow"]
            .as_object()
            .ok_or("start response cow field is not an object")?;
        assert!(cow["active"].is_boolean());
        assert!(cow["reason"].as_str().is_some_and(|r| !r.is_empty()));
        assert!(cow["clonedFiles"].is_u64());
        assert!(cow["residentFiles"].is_u64());
        assert!(cow["emptyFiles"].is_u64());
        assert!(cow["fallbackFiles"].is_u64());

        let registry = read_global_sidequests(&fixture.home)?;
        let stored_cow = registry.sidequests["cow-check"]
            .cow
            .as_ref()
            .ok_or("stored cow report missing")?;
        assert_eq!(serde_json::to_value(stored_cow)?, result[0]["cow"]);
        Ok(())
    }
}
