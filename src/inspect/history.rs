use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use git2::Oid;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::remote_sync::{resolve_remote_tip_with_context, ResolvedRemoteTip, TipSource};

const DEFAULT_STREAM: &str = "default";

#[derive(Debug, Default, Deserialize)]
struct StreamsState {
    #[serde(default)]
    streams: BTreeMap<String, StreamState>,
    #[serde(default)]
    current: BTreeMap<String, String>,
    #[serde(rename = "defaultBranch")]
    default_branch: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct StreamState {
    tip: Option<String>,
    #[serde(rename = "baseSha")]
    base_sha: Option<String>,
    #[serde(rename = "attachedRef")]
    attached_ref: Option<String>,
    branch: Option<String>,
    remote: Option<String>,
    #[serde(rename = "remoteBranch")]
    remote_branch: Option<String>,
    #[serde(rename = "lastPushedTip")]
    last_pushed_tip: Option<String>,
    pr: Option<Value>,
}

#[derive(Debug)]
pub enum HistoryError {
    Invalid(String),
    Failed(String),
    Publication(crate::remote_sync::RemoteSyncError),
}

impl fmt::Display for HistoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
            Self::Publication(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for HistoryError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, HistoryError> {
    let parsed = parse_history_args(args)?;
    if parsed.outgoing {
        return run_outgoing(parsed, requested_root);
    }

    run_legacy(args, requested_root)
}

fn run_legacy(args: &[String], requested_root: &Path) -> Result<Value, HistoryError> {
    let limit = parse_args(args)?;

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| HistoryError::Failed(error.to_string()))?;
    let commit_count = repository
        .count_commits(None)
        .map_err(|error| HistoryError::Failed(error.to_string()))?;
    // The public default is 25, qualified by a 26-commit reference fixture.
    let limit = limit.unwrap_or(25).min(commit_count);
    let commits = repository
        .list_commits(None, limit)
        .map_err(|error| HistoryError::Failed(error.to_string()))?;

    let submitted = commits
        .into_iter()
        .map(|commit| {
            let date = crate::filelog::author_date(&commit.author).ok_or_else(|| {
                HistoryError::Failed(format!("cannot format author date for {}", commit.oid))
            })?;
            Ok(json!({
                "cl": commit.oid.to_string(),
                "date": date,
                "user": commit.author.name,
                "description": commit.summary,
            }))
        })
        .collect::<Result<Vec<_>, HistoryError>>()?;

    let streams = stream_history(&repository, &read_streams_state(&repository)?)?;

    Ok(json!({
        "streams": streams,
        "submitted": submitted,
    }))
}

fn read_streams_state(repository: &GitRepository) -> Result<StreamsState, HistoryError> {
    let path = streams_path(repository)?;
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StreamsState {
                streams: BTreeMap::from([(DEFAULT_STREAM.to_owned(), StreamState::default())]),
                current: BTreeMap::new(),
                default_branch: None,
            });
        }
        Err(error) => {
            return Err(HistoryError::Failed(format!(
                "could not read stream state {}: {error}",
                path.display()
            )));
        }
    };

    serde_json::from_str(&contents).map_err(|error| {
        HistoryError::Failed(format!(
            "could not parse stream state {}: {error}",
            path.display()
        ))
    })
}

fn streams_path(repository: &GitRepository) -> Result<PathBuf, HistoryError> {
    let root = repository.info().common_git_dir.parent().ok_or_else(|| {
        HistoryError::Failed("repository common Git directory has no parent".to_owned())
    })?;
    Ok(root.join(".sd").join("streams.json"))
}

fn stream_history(
    repository: &GitRepository,
    state: &StreamsState,
) -> Result<Vec<Value>, HistoryError> {
    let worktree = crate::workspace_init::worktree_name(repository)
        .map_err(|error| HistoryError::Failed(error.to_string()))?;
    let (default_branch, default_tip) = default_stream_tip(repository, state)?;
    let current = state
        .current
        .get(&worktree)
        .map(String::as_str)
        .unwrap_or(DEFAULT_STREAM);
    let mut names = state.streams.keys().cloned().collect::<Vec<_>>();
    if !names.iter().any(|name| name == DEFAULT_STREAM) {
        names.push(DEFAULT_STREAM.to_owned());
    }
    names.sort_by(|left, right| {
        if left == current {
            std::cmp::Ordering::Less
        } else if right == current {
            std::cmp::Ordering::Greater
        } else {
            left.cmp(right)
        }
    });

    names
        .into_iter()
        .map(|name| {
            let binding = state.streams.get(&name);
            let tip = if name == DEFAULT_STREAM {
                default_tip
            } else if let Some(tip) = binding.and_then(|stream| stream.tip.as_deref()) {
                Some(parse_oid(&name, "tip", tip)?)
            } else {
                match binding.and_then(|stream| stream.tip.as_deref()) {
                    Some(tip) => Some(parse_oid(&name, "tip", tip)?),
                    None => optional_reference(repository, &format!("refs/sd/streams/{name}"))?,
                }
            };
            let base = if name == DEFAULT_STREAM {
                default_stream_base(repository, state, default_branch)?
            } else {
                match binding.and_then(|stream| stream.base_sha.as_deref()) {
                    Some(base) => Some(parse_oid(&name, "baseSha", base)?),
                    None => {
                        let remote_base = match binding {
                            Some(stream) => tracking_tip(repository, stream)?,
                            None => None,
                        };
                        let remote_base = match remote_base {
                            Some(base) => Some(base),
                            None => binding
                                .and_then(|stream| stream.last_pushed_tip.as_deref())
                                .map(|oid| parse_oid(&name, "lastPushedTip", oid))
                                .transpose()?,
                        };
                        match (remote_base, default_tip, tip) {
                            (Some(base), _, _) => Some(base),
                            (None, Some(default_tip), Some(tip)) => Some(
                                repository
                                    .merge_base(default_tip, tip)
                                    .map_err(|error| HistoryError::Failed(error.to_string()))?,
                            ),
                            _ => None,
                        }
                    }
                }
            };
            let commits = match (base, tip) {
                (Some(base), Some(tip)) => repository
                    .list_commits_between(base, tip)
                    .map_err(|error| HistoryError::Failed(error.to_string()))?
                    .into_iter()
                    .map(|commit| json!({ "sha": commit.oid.to_string(), "subject": commit.summary }))
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            };

            let mut value = json!({
                "name": name,
                "current": name == current,
                "ahead": commits.len(),
                "commits": commits,
            });
            if name != DEFAULT_STREAM {
                if let Some(stream) = binding.filter(|stream| stream.remote_branch.is_some()) {
                    value["remote"] = json!(stream.remote.as_deref().unwrap_or("origin"));
                    value["remoteBranch"] = json!(stream.remote_branch);
                    if let Some(pr) = &stream.pr {
                        let mut fields = serde_json::Map::new();
                        for field in ["sourceRef", "targetRef", "lastSeenRemoteTip"] {
                            if let Some(value) = pr.get(field) {
                                fields.insert(field.to_owned(), value.clone());
                            }
                        }
                        value["pr"] = Value::Object(fields);
                    }
                }
            }
            Ok(value)
        })
        .collect()
}

fn default_stream_tip<'a>(
    repository: &'a GitRepository,
    state: &'a StreamsState,
) -> Result<(&'a str, Option<Oid>), HistoryError> {
    let default = state.streams.get(DEFAULT_STREAM);
    let attached = default
        .and_then(|stream| stream.attached_ref.as_deref().or(stream.branch.as_deref()))
        .or_else(|| {
            repository
                .info()
                .head_name
                .as_deref()
                .and_then(|name| name.strip_prefix("refs/heads/"))
        })
        .map(|name| name.strip_prefix("refs/heads/").unwrap_or(name));
    let default_branch = state
        .default_branch
        .as_deref()
        .or(attached)
        .unwrap_or("main");
    let default_ref = attached.unwrap_or(default_branch);
    let default_ref = if default_ref.starts_with("refs/") {
        default_ref.to_owned()
    } else {
        format!("refs/heads/{default_ref}")
    };
    Ok((
        default_branch,
        optional_reference(repository, &default_ref)?,
    ))
}

fn default_stream_base(
    repository: &GitRepository,
    state: &StreamsState,
    default_branch: &str,
) -> Result<Option<Oid>, HistoryError> {
    let bound = match state
        .streams
        .get(DEFAULT_STREAM)
        .filter(|stream| stream.remote_branch.is_some())
    {
        Some(stream) => match tracking_tip(repository, stream)? {
            Some(tip) => Some(tip),
            None => {
                let fallback = stream
                    .pr
                    .as_ref()
                    .and_then(|pr| pr.get("lastSeenRemoteTip"))
                    .and_then(Value::as_str)
                    .or(stream.last_pushed_tip.as_deref());
                fallback
                    .map(|oid| parse_oid(DEFAULT_STREAM, "remote tip", oid))
                    .transpose()?
            }
        },
        None => None,
    };
    match bound {
        Some(base) => Ok(Some(base)),
        None => optional_reference(repository, &format!("{default_branch}@{{upstream}}")),
    }
}

pub(crate) struct StreamRange {
    pub(crate) name: String,
    pub(crate) base: Oid,
    pub(crate) tip: Oid,
}

/// Finds the committed range that holds all the work of one stream.
///
/// The smartlog base moves to the published tip after a push. This base does not, so a review of
/// a published stream still shows the full change.
pub(crate) fn stream_range(
    repository: &GitRepository,
    home_dir: &Path,
    requested: &str,
) -> Result<StreamRange, HistoryError> {
    let state = read_streams_state(repository)?;
    let name = if requested == "." {
        let worktree = crate::workspace_init::worktree_name(repository)
            .map_err(|error| HistoryError::Failed(error.to_string()))?;
        state
            .current
            .get(&worktree)
            .map_or(DEFAULT_STREAM, String::as_str)
    } else {
        requested
    };
    let failure = |error: GitRepositoryError| HistoryError::Failed(error.to_string());
    let (default_branch, default_tip) = default_stream_tip(repository, &state)?;
    let (base, tip) = if name == DEFAULT_STREAM {
        let base = default_stream_base(repository, &state, default_branch)?;
        let base = match (base, default_tip) {
            (Some(base), Some(tip)) => Some(repository.merge_base(base, tip).map_err(failure)?),
            _ => None,
        };
        (base, default_tip)
    } else {
        let binding = state.streams.get(name);
        let recorded = |field, value: Option<&String>| {
            value.map(|oid| parse_oid(name, field, oid)).transpose()
        };
        let tip = match optional_reference(repository, &format!("refs/sd/streams/{name}"))? {
            Some(tip) => tip,
            None => recorded("tip", binding.and_then(|stream| stream.tip.as_ref()))?
                .ok_or_else(|| HistoryError::Invalid(format!("unknown stream {name}")))?,
        };
        let base = match sidequest_stream_base(repository, home_dir, name, tip)? {
            Some(base) => Some(base),
            None => match recorded(
                "baseSha",
                binding.and_then(|stream| stream.base_sha.as_ref()),
            )? {
                Some(base) => Some(base),
                None => default_tip
                    .map(|default_tip| repository.merge_base(default_tip, tip).map_err(failure))
                    .transpose()?,
            },
        };
        (base, Some(tip))
    };
    match (base, tip) {
        (Some(base), Some(tip)) => Ok(StreamRange {
            name: name.to_owned(),
            base,
            tip,
        }),
        _ => Err(HistoryError::Invalid(format!(
            "stream {name} has no base to compare with; use sd diff -r <rev>"
        ))),
    }
}

/// Finds the fork point of a live sidequest stream from the global registry.
pub(crate) fn sidequest_stream_base(
    repository: &GitRepository,
    home_dir: &Path,
    stream_name: &str,
    tip: Oid,
) -> Result<Option<Oid>, HistoryError> {
    let registry = crate::sidequest_registry::read_global_sidequests(home_dir)
        .map_err(|error| HistoryError::Failed(error.to_string()))?;
    let Some(entry) = registry
        .sidequests
        .values()
        .find(|entry| entry.stream == stream_name && entry.state != "orphaned")
    else {
        return Ok(None);
    };
    if !entry.origin_ref.is_empty() {
        if let Ok(origin_tip) = repository.resolve_commitish(&entry.origin_ref) {
            if let Ok(base) = repository.merge_base(origin_tip, tip) {
                return Ok(Some(base));
            }
        }
    }
    if entry.base_sha.is_empty() {
        return Ok(None);
    }
    repository
        .resolve_commitish(&entry.base_sha)
        .map(Some)
        .map_err(|error| HistoryError::Failed(error.to_string()))
}

fn optional_reference(repository: &GitRepository, name: &str) -> Result<Option<Oid>, HistoryError> {
    match repository.resolve_commitish(name) {
        Ok(oid) => Ok(Some(oid)),
        Err(GitRepositoryError::Reference(details)) if details.code == "NotFound" => Ok(None),
        Err(error) => Err(HistoryError::Failed(error.to_string())),
    }
}

fn tracking_tip(
    repository: &GitRepository,
    stream: &StreamState,
) -> Result<Option<Oid>, HistoryError> {
    match stream.remote_branch.as_deref() {
        Some(branch) => optional_reference(
            repository,
            &format!(
                "refs/remotes/{}/{branch}",
                stream.remote.as_deref().unwrap_or("origin")
            ),
        ),
        None => Ok(None),
    }
}

fn parse_oid(name: &str, field: &str, value: &str) -> Result<Oid, HistoryError> {
    Oid::from_str(value).map_err(|error| {
        HistoryError::Failed(format!(
            "stream '{name}' has invalid {field}: {}",
            error.message()
        ))
    })
}

#[derive(Debug, Default)]
struct HistoryArgs {
    outgoing: bool,
    bound_only: bool,
    automatic: bool,
    new_branch: bool,
    maximum: Option<usize>,
    revision: Option<String>,
    local_only: bool,
    binding: Option<String>,
    path_source: Option<String>,
    nul_delimited: bool,
    paths: Vec<String>,
}

fn parse_history_args(args: &[String]) -> Result<HistoryArgs, HistoryError> {
    let mut parsed = HistoryArgs::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-m" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    HistoryError::Invalid("usage: history [-m <count>]".to_owned())
                })?;
                if !value.is_empty() {
                    parsed.maximum = Some(
                        crate::filelog::parse_maximum(value)
                            .map_err(|error| HistoryError::Invalid(error.to_string()))?,
                    );
                }
            }
            "-u" => parsed.outgoing = true,
            "-B" => parsed.bound_only = true,
            "-t" => parsed.automatic = true,
            "-x" => parsed.new_branch = true,
            "-r" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| HistoryError::Invalid("-r requires <rev|none>".to_owned()))?;
                if parsed.revision.replace(value.to_owned()).is_some() {
                    return Err(HistoryError::Invalid(
                        "history accepts at most one -r".to_owned(),
                    ));
                }
            }
            "-l" => parsed.local_only = true,
            "-b" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    HistoryError::Invalid("-b requires <branch> or <remote>/<branch>".to_owned())
                })?;
                if parsed.binding.replace(value.to_owned()).is_some() {
                    return Err(HistoryError::Invalid(
                        "history accepts at most one -b".to_owned(),
                    ));
                }
            }
            "-T" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| HistoryError::Invalid("-f requires <file|->".to_owned()))?;
                if parsed.path_source.replace(value.to_owned()).is_some() {
                    return Err(HistoryError::Invalid(
                        "history accepts at most one -T".to_owned(),
                    ));
                }
            }
            "-0" => parsed.nul_delimited = true,
            "--" => {
                parsed.paths.extend(args[index + 1..].iter().cloned());
                break;
            }
            value if value.starts_with('-') => {
                return Err(HistoryError::Invalid(
                    "usage: history [-m <count>]".to_owned(),
                ));
            }
            value => parsed.paths.push(value.to_owned()),
        }
        index += 1;
    }
    if parsed.bound_only && (!parsed.outgoing || parsed.local_only || parsed.revision.is_some()) {
        return Err(HistoryError::Invalid(
            "-B requires live -u without -l or -r".to_owned(),
        ));
    }
    if parsed.automatic
        && (!parsed.outgoing || parsed.new_branch || parsed.local_only || parsed.revision.is_some())
    {
        return Err(HistoryError::Invalid(
            "-t requires live -u without -x, -l or -r".to_owned(),
        ));
    }
    Ok(parsed)
}

fn run_outgoing(args: HistoryArgs, requested_root: &Path) -> Result<Value, HistoryError> {
    if args.new_branch && (args.local_only || args.revision.is_some()) {
        return Err(HistoryError::Invalid(
            "-x requires live outgoing history; omit -l and -r".to_owned(),
        ));
    }
    if args.local_only && args.revision.is_some() {
        return Err(HistoryError::Invalid(
            "-l cannot be used with -r".to_owned(),
        ));
    }
    if args.nul_delimited && args.path_source.is_none() {
        return Err(HistoryError::Invalid("-0 requires -T <file|->".to_owned()));
    }

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| HistoryError::Failed("system clock is before Unix epoch".to_owned()))?
        .as_millis()
        .to_string();
    let context = if args.bound_only {
        crate::workspace_init::readonly_workspace(requested_root)
    } else {
        let repository = GitRepository::discover(requested_root)
            .map_err(|error| HistoryError::Failed(error.to_string()))?;
        crate::workspace_init::cli_workspace_from_repository(repository, timestamp.clone())
    }
    .map_err(|error| HistoryError::Failed(error.to_string()))?;
    let repository = &context.repository;
    let source = if args.revision.is_some() {
        TipSource::Explicit
    } else if args.local_only {
        TipSource::Tracking
    } else if args.new_branch {
        TipSource::NewBranch
    } else if args.automatic {
        TipSource::Automatic
    } else {
        TipSource::Push
    };
    let resolved: ResolvedRemoteTip = resolve_remote_tip_with_context(
        &context,
        &timestamp,
        args.binding.as_deref(),
        source,
        args.bound_only,
    )
    .map_err(HistoryError::Publication)?;

    let base = match args.revision.as_deref() {
        None => resolved.tip,
        Some("none") => None,
        Some(revision) => Some(
            repository
                .resolve_commitish(revision)
                .map_err(|error| HistoryError::Failed(error.to_string()))?,
        ),
    };

    let repo_root = repository
        .info()
        .worktree
        .as_deref()
        .unwrap_or(requested_root);
    let mut filters = Vec::new();
    if let Some(source) = args.path_source.as_deref() {
        let raw_paths =
            crate::cli::path_list::read_path_list(source, args.nul_delimited, requested_root)
                .map_err(|error| match error {
                    crate::cli::path_list::PathListError::Invalid(message) => {
                        HistoryError::Invalid(message)
                    }
                    crate::cli::path_list::PathListError::Failed(message) => {
                        HistoryError::Failed(message)
                    }
                })?;
        let literal_paths = crate::cli::path_list::resolve_literal_repo_paths(
            &raw_paths,
            repo_root,
            requested_root,
        )
        .map_err(|error| match error {
            crate::cli::path_list::PathListError::Invalid(message) => {
                HistoryError::Invalid(message)
            }
            crate::cli::path_list::PathListError::Failed(message) => HistoryError::Failed(message),
        })?;
        filters.extend(
            literal_paths
                .into_iter()
                .map(crate::path_policy::OpenedSelector::Literal),
        );
    }
    for raw_path in &args.paths {
        let selector = crate::path_policy::resolve_opened_filter_selector(
            raw_path,
            repo_root,
            requested_root,
            |_| false,
        )
        .map_err(|error| match error {
            crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                HistoryError::Invalid(message)
            }
            crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                HistoryError::Failed(message)
            }
        })?;
        filters.push(selector);
    }

    let filter_fn = |path: &str| filters.iter().any(|filter| filter.matches(path));
    let commits = outgoing_commits(
        repository,
        &resolved,
        base,
        args.maximum,
        if filters.is_empty() {
            None
        } else {
            Some(&filter_fn)
        },
    )
    .map_err(|error| HistoryError::Failed(error.to_string()))?;
    let mut result = json!({
        "head": resolved.head.map(|oid| oid.to_string()),
        "base": base.map(|oid| oid.to_string()),
        "remote": resolved.remote,
        "remoteBranch": resolved.branch,
        "pushEndpoint": resolved.push_endpoint,
        "pushEndpointId": resolved.push_endpoint_id,
        "fullHistory": true,
        "commits": commits,
    });
    if args.automatic || args.bound_only {
        result["destinationExists"] = json!(resolved.tip.is_some());
    }
    if args.bound_only {
        result["headState"] = json!(if resolved.head.is_some() {
            "present"
        } else {
            "unborn"
        });
    }
    Ok(result)
}

pub(crate) fn outgoing_commits(
    repository: &GitRepository,
    resolved: &ResolvedRemoteTip,
    base: Option<Oid>,
    maximum: Option<usize>,
    filter: Option<&dyn Fn(&str) -> bool>,
) -> Result<Vec<Value>, GitRepositoryError> {
    let Some(head) = resolved.head else {
        return Ok(Vec::new());
    };
    let commits = repository.list_outgoing_commits_full_history_filtered(
        base.into_iter()
            .chain(resolved.sibling_heads.iter().copied()),
        head,
        maximum,
        filter,
    )?;

    let commit_values = commits
        .into_iter()
        .map(|commit| {
            let files = commit
                .files
                .into_iter()
                .map(|file| {
                    let mut value = json!({
                        "path": file.path,
                        "status": file.status,
                        "blobOid": file.blob_oid.map(|oid| oid.to_string()),
                        "sha256": file.sha256,
                    });
                    if let Some(old_path) = file.old_path {
                        value["oldPath"] = json!(old_path);
                    }
                    if let Some(crlf_sha256) = file.crlf_sha256 {
                        value["crlfSha256"] = json!(crlf_sha256);
                    }
                    value
                })
                .collect::<Vec<_>>();
            json!({
                "commit": commit.oid.to_string(),
                "parents": commit.parents.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "subject": commit.subject,
                "files": files,
            })
        })
        .collect::<Vec<_>>();

    Ok(commit_values)
}

fn parse_args(args: &[String]) -> Result<Option<usize>, HistoryError> {
    match args {
        [] => Ok(None),
        [flag, value] if flag == "-m" && value.is_empty() => Ok(None),
        [flag, value] if flag == "-m" => crate::filelog::parse_maximum(value)
            .map(Some)
            .map_err(|error| HistoryError::Invalid(error.to_string())),
        _ => Err(HistoryError::Invalid(
            "usage: history [-m <count>]".to_owned(),
        )),
    }
}
