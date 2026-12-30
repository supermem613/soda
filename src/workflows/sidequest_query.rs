use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::git_engine::GitRepository;
use crate::sidequest_registry::{
    read_global_sidequests, try_mutate_global_sidequests, SidequestEntry, SidequestMutateError,
    SidequestRegistry, SidequestStoreError,
};

#[derive(Debug)]
pub enum SidequestQueryError {
    Invalid(String),
    /// The arguments are correct, but the stored metadata does not match an `-i` pair.
    Conflict(String),
    Registry(SidequestStoreError),
}

impl fmt::Display for SidequestQueryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Invalid(message) | Self::Conflict(message) => message.clone(),
            Self::Registry(error) => error.to_string(),
        };
        formatter.write_str(message.strip_prefix("soda: ").unwrap_or(&message))
    }
}

impl std::error::Error for SidequestQueryError {}

impl From<SidequestStoreError> for SidequestQueryError {
    fn from(error: SidequestStoreError) -> Self {
        Self::Registry(error)
    }
}

pub fn run(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestQueryError> {
    run_with_context(args, repo_root, home_dir, None, None)
}

pub(crate) fn run_with_context(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    repository: Option<&GitRepository>,
    registry: Option<&SidequestRegistry>,
) -> Result<Value, SidequestQueryError> {
    let Some((verb, rest)) = args.split_first() else {
        return Err(SidequestQueryError::Invalid(
            "missing sidequest query verb".to_owned(),
        ));
    };

    match verb.as_str() {
        "list" => list_sidequests(rest, repo_root, home_dir, repository, registry),
        "path" => path_sidequest(rest, home_dir, registry),
        "metadata" => update_sidequest_metadata(rest, home_dir),
        "status" => status_sidequests(rest, repo_root, home_dir, repository, registry),
        "diagnose" => diagnose_sidequests(rest, repo_root, home_dir, repository, registry),
        "history" => history_sidequests(rest, repo_root, home_dir, repository, registry),
        "inspect" => inspect_sidequest(rest, repo_root, home_dir, repository, registry),
        "review" => review_sidequest(rest, repo_root, home_dir, repository, registry),
        other => Err(SidequestQueryError::Invalid(format!(
            "unknown sidequest query verb {other}"
        ))),
    }
}

fn load_or_reuse_registry<'a>(
    home_dir: &Path,
    preloaded: Option<&'a SidequestRegistry>,
) -> Result<std::borrow::Cow<'a, SidequestRegistry>, SidequestQueryError> {
    let _sample = crate::perf::sample("sidequest:load-registry");
    match preloaded {
        Some(registry) => Ok(std::borrow::Cow::Borrowed(registry)),
        None => Ok(std::borrow::Cow::Owned(read_global_sidequests(home_dir)?)),
    }
}

fn list_sidequests(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    repository: Option<&GitRepository>,
    preloaded_registry: Option<&SidequestRegistry>,
) -> Result<Value, SidequestQueryError> {
    let ListOptions { all, owner } = parse_list_options(args)?;
    let registry = load_or_reuse_registry(home_dir, preloaded_registry)?;
    let scope = caller_scope_with_repository(repo_root, repository)?;
    let mut progress = ProgressReader::default();
    let records = registry
        .sidequests
        .values()
        .filter(|entry| all || entry_in_scope(entry, &scope))
        .filter(|entry| {
            owner
                .as_deref()
                .is_none_or(|owner| entry.owner.as_deref() == Some(owner))
        })
        .map(|entry| list_record(entry, &scope, &progress.read(entry)))
        .collect();
    Ok(Value::Array(records))
}

pub(crate) fn list_for_repository(
    repository: &crate::git_engine::GitRepository,
    home_dir: &Path,
) -> Result<Vec<Value>, SidequestQueryError> {
    let _sample = crate::perf::sample("sidequest:list");
    let registry = read_global_sidequests(home_dir)?;
    if registry.sidequests.is_empty() {
        return Ok(Vec::new());
    }
    let scope = caller_scope_for_repository(repository)?;
    Ok(registry
        .sidequests
        .values()
        .filter(|entry| entry_in_scope(entry, &scope))
        .map(|entry| {
            json!({
                "name": entry.name,
                "state": entry.state,
                "path": entry.path,
            })
        })
        .collect())
}

fn path_sidequest(
    args: &[String],
    home_dir: &Path,
    preloaded_registry: Option<&SidequestRegistry>,
) -> Result<Value, SidequestQueryError> {
    let name = required_name(args, "path")?;
    let registry = load_or_reuse_registry(home_dir, preloaded_registry)?;
    let entry = find_entry(&registry.sidequests, name)?;
    Ok(json!({
        "name": entry.name,
        "path": entry.path,
        "state": entry.state,
    }))
}

fn update_sidequest_metadata(
    args: &[String],
    home_dir: &Path,
) -> Result<Value, SidequestQueryError> {
    let name = args
        .first()
        .filter(|name| !name.is_empty() && !name.starts_with('-'))
        .map(String::as_str)
        .ok_or_else(|| {
            SidequestQueryError::Invalid(
                "'sd sidequest metadata' needs a sidequest name".to_owned(),
            )
        })?;
    let mut set = Vec::new();
    let mut unset = Vec::new();
    let mut expected = Vec::new();
    let mut clear = false;
    let mut index = 1;

    while index < args.len() {
        match args[index].as_str() {
            "-p" => {
                let value = next_flag_value(args, &mut index, "-p")?;
                set.push(parse_assignment(value)?);
            }
            "-u" => {
                let key = next_flag_value(args, &mut index, "-u")?;
                if key.is_empty() {
                    return Err(SidequestQueryError::Invalid(
                        "metadata key for -u must not be empty".to_owned(),
                    ));
                }
                unset.push(key.to_owned());
            }
            "-i" => {
                let value = next_flag_value(args, &mut index, "-i")?;
                expected.push(parse_assignment(value)?);
            }
            "-x" => clear = true,
            flag => {
                return Err(SidequestQueryError::Invalid(format!(
                    "unknown metadata flag {flag}"
                )))
            }
        }
        index += 1;
    }

    if set.is_empty() && unset.is_empty() && !clear {
        return Err(SidequestQueryError::Invalid(
            "metadata needs -p, -u, and/or -x".to_owned(),
        ));
    }

    // INVARIANT: The check and the write use one registry lock, so no other writer can come between.
    let next_metadata = try_mutate_global_sidequests(home_dir, |registry| {
        let entry = registry
            .sidequests
            .get_mut(name)
            .ok_or_else(|| no_such_sidequest(name))?;
        for (key, wanted) in &expected {
            let current = entry.metadata.as_ref().and_then(|pairs| pairs.get(key));
            if current != Some(wanted) {
                let current = current.map_or("not set".to_owned(), |value| format!("\"{value}\""));
                return Err(SidequestQueryError::Conflict(format!(
                    "metadata {key} is {current}, not \"{wanted}\". Nothing was changed. Read the current value with sd sidequest list."
                )));
            }
        }
        let mut metadata = entry.metadata.take().unwrap_or_default();
        if clear {
            metadata.clear();
        }
        for (key, value) in &set {
            metadata.insert(key.clone(), value.clone());
        }
        for key in &unset {
            metadata.remove(key);
        }
        let next_metadata = metadata_value(&metadata);
        entry.metadata = if metadata.is_empty() {
            None
        } else {
            Some(metadata)
        };
        Ok(next_metadata)
    })
    .map_err(|error| match error {
        SidequestMutateError::Store(store) => SidequestQueryError::Registry(store),
        SidequestMutateError::Rejected(rejected) => rejected,
    })?;

    Ok(json!({
        "name": name,
        "status": "updated",
        "metadata": next_metadata.unwrap_or(Value::Null),
    }))
}

fn status_sidequests(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    repository: Option<&GitRepository>,
    preloaded_registry: Option<&SidequestRegistry>,
) -> Result<Value, SidequestQueryError> {
    let registry = load_or_reuse_registry(home_dir, preloaded_registry)?;
    let entries = selected_entries(args, repo_root, repository, &registry.sidequests, "status")?;
    Ok(Value::Array(
        entries.into_iter().map(status_record).collect(),
    ))
}

fn diagnose_sidequests(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    repository: Option<&GitRepository>,
    preloaded_registry: Option<&SidequestRegistry>,
) -> Result<Value, SidequestQueryError> {
    let registry = load_or_reuse_registry(home_dir, preloaded_registry)?;
    let entries = selected_entries(
        args,
        repo_root,
        repository,
        &registry.sidequests,
        "diagnose",
    )?;
    Ok(Value::Array(
        entries
            .into_iter()
            .map(|entry| diagnose_record(entry, repository))
            .collect(),
    ))
}

fn history_sidequests(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    repository: Option<&GitRepository>,
    preloaded_registry: Option<&SidequestRegistry>,
) -> Result<Value, SidequestQueryError> {
    if !args.is_empty() {
        return Err(SidequestQueryError::Invalid(
            "history does not accept positional arguments".to_owned(),
        ));
    }
    let registry = load_or_reuse_registry(home_dir, preloaded_registry)?;
    let scope = caller_scope_with_repository(repo_root, repository)?;
    let records = registry
        .sidequests
        .values()
        .filter(|entry| entry_in_scope(entry, &scope))
        .filter(|entry| entry.merged_commit.is_some() || entry.state == "finished" || landed(entry))
        .map(history_record)
        .collect();
    Ok(Value::Array(records))
}

fn inspect_sidequest(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    repository: Option<&GitRepository>,
    preloaded_registry: Option<&SidequestRegistry>,
) -> Result<Value, SidequestQueryError> {
    let target = required_name(args, "inspect")?;
    let registry = load_or_reuse_registry(home_dir, preloaded_registry)?;
    let scope = caller_scope_with_repository(repo_root, repository)?;
    let entry = registry
        .sidequests
        .values()
        .find(|entry| {
            (entry.name == target || entry.merged_commit.as_deref() == Some(target))
                && entry_in_scope(entry, &scope)
        })
        .ok_or_else(|| no_such_sidequest(target))?;
    Ok(history_record(entry))
}

fn review_sidequest(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    repository: Option<&GitRepository>,
    preloaded_registry: Option<&SidequestRegistry>,
) -> Result<Value, SidequestQueryError> {
    if args.len() > 1 {
        return Err(SidequestQueryError::Invalid(
            "'sd sidequest review' accepts at most one sidequest name or merge commit".to_owned(),
        ));
    }
    let registry = load_or_reuse_registry(home_dir, preloaded_registry)?;
    let scope = caller_scope_with_repository(repo_root, repository)?;
    let entry = if let Some(target) = args.first() {
        if target.is_empty() {
            return Err(SidequestQueryError::Invalid(
                "'sd sidequest review' target cannot be empty".to_owned(),
            ));
        }
        registry
            .sidequests
            .values()
            .find(|entry| {
                (entry.name == *target || entry.merged_commit.as_deref() == Some(target.as_str()))
                    && entry_in_scope(entry, &scope)
            })
            .ok_or_else(|| no_such_sidequest(target))?
    } else {
        let active: Vec<&SidequestEntry> = registry
            .sidequests
            .values()
            .filter(|entry| {
                entry_in_scope(entry, &scope)
                    && matches!(entry.state.as_str(), "active" | "published")
            })
            .collect();
        match active.as_slice() {
            [single] => *single,
            [] => {
                return Err(SidequestQueryError::Invalid(
                    "no active sidequests to review; pass a sidequest name or merge commit"
                        .to_owned(),
                ))
            }
            _ => {
                return Err(SidequestQueryError::Invalid(
                    "multiple active sidequests exist; pass a sidequest name to review".to_owned(),
                ))
            }
        }
    };
    let record = if landed(entry) {
        history_record(entry)
    } else if entry.state == "finished" {
        let merge_commit = entry.merged_commit.as_deref().unwrap_or("");
        json!({
            "status": "finished",
            "mergeCommit": entry.merged_commit,
            "name": entry.name,
            "reviewCommands": [
                format!("sd diff -c {merge_commit}"),
                format!("sd vdiff -c {merge_commit}"),
                format!("sd sidequest inspect {merge_commit}"),
            ],
        })
    } else {
        json!({
            "status": entry.state,
            "name": entry.name,
            "reviewCommands": [
                format!("sd diff -s {}", entry.name),
                format!("sd vdiff -s {}", entry.name),
                format!("sd tdiff -s {}", entry.name),
            ],
        })
    };
    Ok(json!([record]))
}

fn selected_entries<'a>(
    args: &[String],
    repo_root: Option<&Path>,
    repository: Option<&GitRepository>,
    entries: &'a BTreeMap<String, SidequestEntry>,
    verb: &str,
) -> Result<Vec<&'a SidequestEntry>, SidequestQueryError> {
    if args.len() > 1 {
        return Err(SidequestQueryError::Invalid(format!(
            "{verb} accepts at most one sidequest name"
        )));
    }
    let scope = caller_scope_with_repository(repo_root, repository)?;
    let visible = |entry: &&SidequestEntry| entry_in_scope(entry, &scope);
    if let Some(name) = args.first() {
        return entries
            .get(name)
            .filter(|entry| entry_in_scope(entry, &scope))
            .map(|entry| vec![entry])
            .ok_or_else(|| no_such_sidequest(name));
    }
    Ok(entries.values().filter(visible).collect())
}

enum CallerScope {
    Global,
    Repo { identity: String },
    Hidden,
}

fn caller_scope_with_repository(
    repo_root: Option<&Path>,
    repository: Option<&GitRepository>,
) -> Result<CallerScope, SidequestQueryError> {
    if let Some(repository) = repository {
        return caller_scope_for_repository(repository);
    }
    caller_scope(repo_root)
}

fn caller_scope(repo_root: Option<&Path>) -> Result<CallerScope, SidequestQueryError> {
    let Some(root) = repo_root else {
        return Ok(CallerScope::Global);
    };
    match crate::workspace_init::try_repo_identity(root) {
        Ok(Some(identity)) => Ok(CallerScope::Repo {
            identity: identity.into_inner(),
        }),
        Ok(None) => Ok(CallerScope::Hidden),
        Err(crate::workspace_init::WorkspaceInitError::Discovery(_)) => Ok(CallerScope::Hidden),
        Err(error) => Err(SidequestQueryError::Invalid(error.to_string())),
    }
}

fn caller_scope_for_repository(
    repository: &crate::git_engine::GitRepository,
) -> Result<CallerScope, SidequestQueryError> {
    match crate::workspace_init::try_repo_identity_for_repository(repository) {
        Ok(Some(identity)) => Ok(CallerScope::Repo {
            identity: identity.into_inner(),
        }),
        Ok(None) => Ok(CallerScope::Hidden),
        Err(crate::workspace_init::WorkspaceInitError::Discovery(_)) => Ok(CallerScope::Hidden),
        Err(error) => Err(SidequestQueryError::Invalid(error.to_string())),
    }
}

fn entry_in_scope(entry: &SidequestEntry, scope: &CallerScope) -> bool {
    match scope {
        CallerScope::Global => true,
        CallerScope::Hidden => false,
        CallerScope::Repo { identity } => entry
            .repo_identity
            .as_deref()
            .is_some_and(|stored| crate::workspace_init::same_repo_identity(stored, identity)),
    }
}

/// Both values are `None` when Git no longer has the commits, for example after a finish.
#[derive(Default)]
struct SidequestProgress {
    origin_ahead: Option<usize>,
    last_activity: Option<String>,
}

/// Opens each origin repository once, because one repository can own many sidequests.
#[derive(Default)]
struct ProgressReader {
    repositories: BTreeMap<String, Option<GitRepository>>,
}

impl ProgressReader {
    fn read(&mut self, entry: &SidequestEntry) -> SidequestProgress {
        let repository = self
            .repositories
            .entry(entry.repo_root.clone())
            .or_insert_with(|| GitRepository::discover(Path::new(&entry.repo_root)).ok());
        let Some(repository) = repository else {
            return SidequestProgress::default();
        };
        let origin_ahead = || {
            let base = git2::Oid::from_str(&entry.base_sha).ok()?;
            let origin_tip = repository.resolve_commitish(&entry.origin_ref).ok()?;
            repository.rev_list_count(base, origin_tip).ok()
        };
        let last_activity = || {
            let stream_ref = format!("refs/sd/streams/{}", entry.stream);
            let tip = repository.resolve_commitish(&stream_ref).ok()?;
            let seconds = repository.commit_time(tip).ok()?;
            crate::annotate::chrono_like_iso(seconds.checked_mul(1_000)?)
        };
        SidequestProgress {
            origin_ahead: origin_ahead(),
            last_activity: last_activity(),
        }
    }
}

fn list_record(entry: &SidequestEntry, scope: &CallerScope, progress: &SidequestProgress) -> Value {
    json!({
        "name": entry.name,
        "path": entry.path,
        "stream": entry.stream,
        "originStream": entry.origin_stream,
        "owner": entry.owner,
        "state": entry.state,
        "mergedCommit": entry.merged_commit,
        "originAhead": progress.origin_ahead,
        "lastActivity": progress.last_activity,
        "repoRoot": entry.repo_root,
        "scope": if matches!(scope, CallerScope::Repo { identity } if entry.repo_identity.as_deref().is_some_and(|stored| crate::workspace_init::same_repo_identity(stored, identity))) {
            "repo-local"
        } else {
            "global"
        },
        "metadata": metadata_value(entry.metadata.as_ref().unwrap_or(&BTreeMap::new())),
        "cow": entry.cow,
    })
}

fn status_record(entry: &SidequestEntry) -> Value {
    let mut record = json!({
        "name": entry.name,
        "state": entry.state,
        "stream": entry.stream,
        "path": entry.path,
        "prBacked": entry.state == "published",
        "localTip": Value::Null,
        "remoteTip": Value::Null,
        "drift": if entry.state == "published" { "unknown" } else { "local-only" },
        "pr": Value::Null,
    });
    if entry.state != "published" {
        record["integrationMode"] = json!(entry.mode());
        if entry.mode() == crate::config::IntegrationMode::Rebase {
            record["finishMode"] = json!(entry.landing.as_ref().map_or_else(
                || entry.finish_mode.unwrap_or_default(),
                |receipt| receipt.finish_mode
            ));
        }
    }
    record
}

fn diagnose_record(entry: &SidequestEntry, caller_repository: Option<&GitRepository>) -> Value {
    let worktree_exists = Path::new(&entry.path).is_dir();
    let mut record = json!({
        "name": entry.name,
        "stream": entry.stream,
        "state": entry.state,
        "path": entry.path,
        "worktreeExists": worktree_exists,
        "repoRoot": entry.repo_root,
        "originStream": entry.origin_stream,
        "originRef": entry.origin_ref,
        "baseSha": entry.base_sha,
        "streamTip": Value::Null,
        "originTip": Value::Null,
        "mergeBase": Value::Null,
        "staleBase": Value::Null,
        "originAhead": Value::Null,
        "evidenceStatus": "unavailable",
        "evidenceError": Value::Null,
        "lastPullEventId": Value::Null,
        "lastPullAt": Value::Null,
        "tipHistory": [],
        "cow": entry.cow,
        "recommendation": "Git evidence is unavailable. Inspect the repository and recorded refs before finish.",
    });
    match diagnose_git_evidence(entry, caller_repository) {
        Ok(evidence) => {
            record["streamTip"] = json!(evidence.stream_tip.to_string());
            record["originTip"] = json!(evidence.origin_tip.to_string());
            record["mergeBase"] = json!(evidence.merge_base.to_string());
            record["staleBase"] = json!(evidence.stale_base);
            record["originAhead"] = json!(evidence.origin_ahead);
            record["evidenceStatus"] = json!("available");
            record["recommendation"] = json!(if evidence.base_mismatch {
                format!("Recorded base differs from the merge base. Select a known-good commit, then run sd sidequest recover {} -t <sha>.", entry.name)
            } else if evidence.stale_base {
                format!("Origin changed after the recorded base. Run sd sidequest refresh {} before finish.", entry.name)
            } else if !worktree_exists {
                format!(
                    "The sidequest worktree is missing. Run sd sidequest recover {} -t {}.",
                    entry.name, evidence.stream_tip
                )
            } else {
                "No semantic sidequest corruption detected.".to_owned()
            });
        }
        Err(error) => record["evidenceError"] = json!(error),
    }
    record
}

struct DiagnoseGitEvidence {
    stream_tip: git2::Oid,
    origin_tip: git2::Oid,
    merge_base: git2::Oid,
    base_mismatch: bool,
    stale_base: bool,
    origin_ahead: bool,
}

fn query_same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn diagnose_git_evidence(
    entry: &SidequestEntry,
    caller_repository: Option<&GitRepository>,
) -> Result<DiagnoseGitEvidence, String> {
    let entry_repo_root = Path::new(&entry.repo_root);
    let owned_repository;
    let repository = match caller_repository.filter(|repo| {
        repo.info()
            .worktree
            .as_deref()
            .is_some_and(|worktree| query_same_path(worktree, entry_repo_root))
            || repo
                .info()
                .common_git_dir
                .parent()
                .is_some_and(|common_root| query_same_path(common_root, entry_repo_root))
    }) {
        Some(repo) => repo,
        None => {
            owned_repository = GitRepository::discover(entry_repo_root).map_err(|error| {
                format!("could not read repository {}: {error}", entry.repo_root)
            })?;
            &owned_repository
        }
    };
    let stream_ref = format!("refs/sd/streams/{}", entry.stream);
    let stream_tip = repository
        .resolve_commitish(&stream_ref)
        .map_err(|error| format!("could not read stream ref {stream_ref}: {error}"))?;
    let origin_tip = repository
        .resolve_commitish(&entry.origin_ref)
        .map_err(|error| format!("could not read origin ref {}: {error}", entry.origin_ref))?;
    let base = git2::Oid::from_str(&entry.base_sha)
        .map_err(|error| format!("invalid recorded base {}: {error}", entry.base_sha))?;
    let merge_base = repository
        .merge_base(stream_tip, origin_tip)
        .map_err(|error| format!("could not read stream/origin merge base: {error}"))?;
    let origin_ahead = repository
        .rev_list_count(base, origin_tip)
        .map_err(|error| format!("could not measure origin commits from recorded base: {error}"))?
        > 0;
    let base_mismatch = merge_base != base;
    Ok(DiagnoseGitEvidence {
        stream_tip,
        origin_tip,
        merge_base,
        base_mismatch,
        stale_base: origin_tip != base || base_mismatch,
        origin_ahead,
    })
}

fn landed(entry: &SidequestEntry) -> bool {
    entry
        .landing
        .as_ref()
        .is_some_and(|receipt| receipt.phase != crate::sidequest_registry::LandingPhase::Prepared)
}

fn history_record(entry: &SidequestEntry) -> Value {
    if let Some(receipt) = entry.landing.as_ref().filter(|_| landed(entry)) {
        let mut record = receipt.review();
        record["name"] = json!(entry.name);
        record["status"] = json!("finished");
        record["originRef"] = json!(entry.origin_ref);
        record["stream"] = json!(entry.stream);
        return record;
    }
    json!({
        "mergeCommit": entry.merged_commit,
        "name": entry.name,
        "base": entry.base_sha,
        "tip": Value::Null,
        "stream": entry.stream,
        "originStream": entry.origin_stream,
        "originRef": entry.origin_ref,
        "reviewCommands": [],
    })
}

fn required_name<'a>(args: &'a [String], verb: &str) -> Result<&'a str, SidequestQueryError> {
    match args {
        [name] if !name.is_empty() => Ok(name),
        [] => Err(SidequestQueryError::Invalid(format!(
            "'sd sidequest {verb}' needs a sidequest name"
        ))),
        _ => Err(SidequestQueryError::Invalid(format!(
            "'sd sidequest {verb}' accepts one sidequest name"
        ))),
    }
}

fn next_flag_value<'a>(
    args: &'a [String],
    index: &mut usize,
    flag: &str,
) -> Result<&'a str, SidequestQueryError> {
    *index += 1;
    let Some(value) = args.get(*index) else {
        return Err(SidequestQueryError::Invalid(format!(
            "metadata flag {flag} needs a value"
        )));
    };
    if value.starts_with('-') {
        return Err(SidequestQueryError::Invalid(format!(
            "metadata flag {flag} needs a value"
        )));
    }
    Ok(value)
}

struct ListOptions {
    all: bool,
    owner: Option<String>,
}

fn parse_list_options(args: &[String]) -> Result<ListOptions, SidequestQueryError> {
    let mut all = false;
    let mut owner = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "-a" {
            if std::mem::replace(&mut all, true) {
                return Err(SidequestQueryError::Invalid(
                    "-a may be specified only once".to_owned(),
                ));
            }
            index += 1;
            continue;
        }
        if args[index] != "-O" {
            return Err(SidequestQueryError::Invalid(
                "list does not accept positional arguments".to_owned(),
            ));
        }
        let value = args
            .get(index + 1)
            .ok_or_else(|| SidequestQueryError::Invalid("-O requires a value".to_owned()))?;
        if value.is_empty() {
            return Err(SidequestQueryError::Invalid(
                "owner must not be empty".to_owned(),
            ));
        }
        if owner.replace(value.clone()).is_some() {
            return Err(SidequestQueryError::Invalid(
                "-O may be specified only once".to_owned(),
            ));
        }
        index += 2;
    }
    Ok(ListOptions { all, owner })
}

fn parse_assignment(raw: &str) -> Result<(String, String), SidequestQueryError> {
    let Some((key, value)) = raw.split_once('=') else {
        return Err(SidequestQueryError::Invalid(format!(
            "metadata assignment {raw} needs key=value"
        )));
    };
    if key.is_empty() {
        return Err(SidequestQueryError::Invalid(
            "metadata assignment needs a non-empty key".to_owned(),
        ));
    }
    Ok((key.to_owned(), value.to_owned()))
}

fn find_entry<'a>(
    entries: &'a BTreeMap<String, SidequestEntry>,
    name: &str,
) -> Result<&'a SidequestEntry, SidequestQueryError> {
    entries.get(name).ok_or_else(|| no_such_sidequest(name))
}

fn no_such_sidequest(name: &str) -> SidequestQueryError {
    SidequestQueryError::Invalid(format!("no such sidequest {name}"))
}

fn metadata_value(metadata: &BTreeMap<String, String>) -> Option<Value> {
    if metadata.is_empty() {
        return None;
    }
    let object: Map<String, Value> = metadata
        .iter()
        .map(|(key, value)| (key.clone(), Value::String(value.clone())))
        .collect();
    Some(Value::Object(object))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidequest_registry::mutate_global_sidequests;
    use crate::test_support::Required;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_home(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("system clock")
            .as_nanos();
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("soda-sq-query-{label}-{stamp}-{id}"));
        fs::create_dir_all(&path).required("create temp home");
        path
    }

    fn sample(name: &str, repo_root: &str) -> SidequestEntry {
        SidequestEntry {
            entry_id: None,
            integration_mode: None,
            finish_mode: None,
            landing: None,
            name: name.to_owned(),
            path: format!("{repo_root}\\sidequest\\{name}"),
            wt_name: name.to_owned(),
            origin_wt_name: "main".to_owned(),
            repo_root: repo_root.to_owned(),
            repo_identity: None,
            stream: format!("sq/{name}"),
            origin_stream: "default".to_owned(),
            origin_ref: "refs/heads/main".to_owned(),
            base_sha: "base".to_owned(),
            owner: None,
            state: "active".to_owned(),
            created_at: "2026-09-27T00:00:00Z".to_owned(),
            merged_commit: None,
            setup: None,
            cow: None,
            metadata: None,
        }
    }

    fn write_sample(home: &Path) {
        mutate_global_sidequests(home, |registry| {
            registry
                .sidequests
                .insert("alpha".to_owned(), sample("alpha", "C:\\repo"));
            registry
                .sidequests
                .insert("other".to_owned(), sample("other", "C:\\other"));
        })
        .required("write registry");
    }

    #[test]
    fn diagnose_reports_unavailable_git_evidence() {
        let home = temp_home("diagnose-unavailable");
        let entry = sample(
            "unavailable",
            &home.join("missing-repository").to_string_lossy(),
        );
        let record = diagnose_record(&entry, None);
        fs::remove_dir_all(&home).required("remove diagnostic fixture");
        assert_eq!(record["evidenceStatus"], "unavailable");
        assert!(record["evidenceError"]
            .as_str()
            .is_some_and(|error| !error.is_empty()));
        assert!(record["recommendation"]
            .as_str()
            .is_some_and(|message| message.contains("Git evidence is unavailable")));
    }

    #[test]
    fn list_hides_entries_when_the_caller_has_no_repo_identity() {
        let home = temp_home("list");
        write_sample(&home);
        let output =
            run(&[String::from("list")], Some(Path::new("C:\\repo")), &home).required("list");
        assert!(output.as_array().required("array").is_empty());
    }

    #[test]
    fn list_scopes_by_stored_repo_identity_not_repo_root() {
        let home = temp_home("identity");
        let repo = home.join("repo");
        fs::create_dir_all(&repo).required("create repo");
        git2::Repository::init(&repo).required("initialize repo");
        let identity = crate::workspace_init::ensure_repo_identity(&repo)
            .required("identity")
            .into_inner();
        let mut matched = sample("alpha", "D:\\moved-root");
        matched.repo_identity = Some(identity);
        let mut other = sample("other", "D:\\moved-root");
        other.repo_identity = Some("repo:other".to_owned());
        mutate_global_sidequests(&home, |registry| {
            registry.sidequests.insert(matched.name.clone(), matched);
            registry.sidequests.insert(other.name.clone(), other);
        })
        .required("seed registry");

        let output = run(&[String::from("list")], Some(&repo), &home).required("list");
        let records = output.as_array().required("array");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["name"], "alpha");
        assert_eq!(records[0]["scope"], "repo-local");
        assert_eq!(records[0]["repoRoot"], "D:\\moved-root");

        let discovered =
            crate::git_engine::GitRepository::discover(&repo).required("discover repo");
        let status_records = list_for_repository(&discovered, &home).required("status list");
        assert_eq!(status_records.len(), 1);
        assert_eq!(
            status_records[0],
            json!({
                "name": "alpha",
                "state": "active",
                "path": records[0]["path"],
            })
        );
    }

    #[test]
    fn legacy_identity_scope_lists_raw_and_prefixed_entries(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("legacy-identity-scope");
        let result = (|| -> Result<Vec<String>, Box<dyn std::error::Error>> {
            let repo = home.join("repo");
            fs::create_dir_all(&repo)?;
            git2::Repository::init(&repo)?;
            let identity = crate::workspace_init::ensure_repo_identity(&repo)?.into_inner();
            let repo_root = repo.to_string_lossy().into_owned();

            let mut raw = sample("photon-transport-panel", &repo_root);
            raw.repo_identity = Some(identity.clone());
            let mut prefixed = sample("teams-feature-gate", &repo_root);
            prefixed.repo_identity = Some(format!("repo:{identity}"));
            let foreign_identity = loop {
                let candidate = uuid::Uuid::new_v4().to_string();
                if candidate != identity {
                    break candidate;
                }
            };
            let mut foreign = sample("foreign-sidequest", &repo_root);
            foreign.repo_identity = Some(foreign_identity);
            mutate_global_sidequests(&home, |registry| {
                registry.sidequests.insert(raw.name.clone(), raw);
                registry.sidequests.insert(prefixed.name.clone(), prefixed);
                registry.sidequests.insert(foreign.name.clone(), foreign);
            })?;

            let output = run(&[String::from("list")], Some(&repo), &home)?;
            let records = output.as_array().ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "expected JSON array")
            })?;
            let mut names = records
                .iter()
                .map(|record| {
                    record["name"].as_str().map(str::to_owned).ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "expected sidequest name",
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            names.sort();
            Ok(names)
        })();
        fs::remove_dir_all(&home)?;
        let names = result?;
        assert_eq!(
            names,
            vec![
                "photon-transport-panel".to_owned(),
                "teams-feature-gate".to_owned()
            ],
            "legacy identity forms must share repository scope"
        );
        Ok(())
    }

    #[test]
    fn list_filters_by_owner() {
        let home = temp_home("owner");
        write_sample(&home);
        mutate_global_sidequests(&home, |registry| {
            registry
                .sidequests
                .get_mut("alpha")
                .required("alpha sidequest")
                .owner = Some("alice".to_owned());
        })
        .required("set owner");

        let output = run(
            &[
                String::from("list"),
                String::from("-O"),
                String::from("alice"),
            ],
            None,
            &home,
        )
        .required("list");
        let records = output.as_array().required("array");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["owner"], "alice");
        assert_eq!(records[0]["scope"], "global");

        let empty = run(
            &[
                String::from("list"),
                String::from("-O"),
                String::from("bob"),
            ],
            None,
            &home,
        )
        .required("empty list");
        assert!(empty.as_array().required("array").is_empty());
    }

    #[test]
    fn metadata_updates_and_clear_omits_empty_metadata() {
        let home = temp_home("metadata");
        write_sample(&home);
        let updated = run(
            &[
                "metadata".to_owned(),
                "alpha".to_owned(),
                "-p".to_owned(),
                "run.host=claude".to_owned(),
            ],
            None,
            &home,
        )
        .required("metadata set");
        assert_eq!(updated["metadata"]["run.host"], "claude");

        run(
            &["metadata".to_owned(), "alpha".to_owned(), "-x".to_owned()],
            None,
            &home,
        )
        .required("metadata clear");
        assert!(
            read_global_sidequests(&home).required("read").sidequests["alpha"]
                .metadata
                .is_none()
        );
    }

    #[test]
    fn metadata_guard_writes_only_when_every_pair_matches() {
        let home = temp_home("metadata-guard");
        write_sample(&home);
        let metadata = |extra: &[&str]| {
            let args: Vec<_> = ["metadata", "alpha"]
                .iter()
                .chain(extra)
                .map(|value| (*value).to_owned())
                .collect();
            run(&args, None, &home)
        };
        let stored = || {
            read_global_sidequests(&home).required("read").sidequests["alpha"]
                .metadata
                .clone()
                .unwrap_or_default()
        };
        metadata(&["-p", "run.ref=old", "-p", "run.host=claude"]).required("seed");
        let seeded = stored();
        for guard in [
            &["-p", "run.ref=new", "-i", "run.ref=other"][..],
            &["-p", "run.ref=new", "-i", "run.missing=old"],
            &["-x", "-i", "run.ref=old", "-i", "run.host=codex"],
        ] {
            let error = metadata(guard).expect_err("a stale guard must refuse the write");
            assert!(
                matches!(error, SidequestQueryError::Conflict(_)),
                "{error:?}"
            );
            assert_eq!(stored(), seeded, "{guard:?}");
        }
        let updated = metadata(&["-p", "run.ref=new", "-i", "run.ref=old"]).required("match");
        assert_eq!(updated["metadata"]["run.ref"], "new");
        assert_eq!(stored()["run.ref"], "new");
    }

    #[test]
    fn metadata_requires_a_mutation_flag() {
        let home = temp_home("metadata-flags");
        write_sample(&home);
        let error = run(&["metadata".to_owned(), "alpha".to_owned()], None, &home)
            .expect_err("missing metadata flags");
        assert!(error.to_string().contains("needs -p, -u, and/or -x"));
        assert!(!error.to_string().starts_with("soda:"));
    }

    #[test]
    fn empty_registry_queries_return_json_arrays() {
        let home = temp_home("empty");
        for verb in ["status", "diagnose", "history"] {
            let output = run(&[verb.to_owned()], None, &home).required("empty query");
            assert_eq!(output, Value::Array(Vec::new()));
        }
    }

    #[test]
    fn path_and_inspect_report_unknown_names() {
        let home = temp_home("unknown");
        for args in [
            vec!["path".to_owned(), "missing".to_owned()],
            vec!["inspect".to_owned(), "missing".to_owned()],
        ] {
            let error = run(&args, None, &home).expect_err("unknown sidequest");
            assert!(error.to_string().contains("no such sidequest"));
        }
    }

    #[test]
    fn list_and_diagnose_expose_persisted_cow_report() {
        let home = temp_home("cow-query");
        let mut entry = sample("refs-sq", "D:\\repo");
        entry.cow = Some(crate::worktree_cow::WorktreeCowReport {
            active: true,
            reason: crate::worktree_cow::COW_REASON_REFS_BLOCK_CLONE.to_owned(),
            cloned_files: 12,
            resident_files: 3,
            empty_files: 1,
            fallback_files: 0,
            cluster_size_bytes: Some(65_536),
            cloned_bytes: 1_048_576,
            shared_bytes: 983_040,
            resident_bytes: 8_192,
            donor_path: Some("D:\\repo".to_owned()),
        });
        mutate_global_sidequests(&home, |registry| {
            registry.sidequests.insert("refs-sq".to_owned(), entry);
        })
        .required("write cow entry");

        let listed = run(&["list".to_owned()], None, &home).required("list");
        let list_cow = &listed.as_array().required("array")[0]["cow"];
        assert_eq!(list_cow["active"], true);
        assert_eq!(list_cow["reason"], "refs-block-clone");
        assert_eq!(list_cow["clonedFiles"], 12);
        assert_eq!(list_cow["residentFiles"], 3);
        assert_eq!(list_cow["emptyFiles"], 1);
        assert_eq!(list_cow["fallbackFiles"], 0);
        assert_eq!(list_cow["donorPath"], "D:\\repo");

        let diagnosed =
            run(&["diagnose".to_owned(), "refs-sq".to_owned()], None, &home).required("diagnose");
        let diag_cow = &diagnosed.as_array().required("array")[0]["cow"];
        assert_eq!(diag_cow, list_cow);
    }
}
