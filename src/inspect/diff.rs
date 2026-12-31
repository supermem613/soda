use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{DiffFormat, DiffOptions, Oid, Repository};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::chunks::ChunkView;
use crate::dpk_diff;
use crate::git_engine::{rel_repo_path, GitDiffEntry, GitRepository};
use crate::sidecar::{OpenedFile, PendingState};
use crate::workspace::{normalize_workspace_path, DEFAULT_CHANGELIST};
use crate::workspace_ops::chunks_for_file;

#[derive(Debug)]
pub enum DiffError {
    Invalid(String),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffProjection {
    Full,
    Patch,
    Stat,
}

struct CompactFileRecord<'a> {
    path: &'a str,
    action: &'a str,
    old_path: &'a str,
    new_path: &'a str,
    file_type: &'a str,
    additions: Option<u64>,
    deletions: Option<u64>,
    cl: Option<&'a str>,
}

struct PendingSelection<'a> {
    pending: &'a PendingState,
    opened_file: Option<&'a OpenedFile>,
    owner: &'a str,
    selected: &'a str,
    projection: DiffProjection,
}

impl fmt::Display for DiffError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for DiffError {}

fn extract_projection(args: &[String]) -> Result<(DiffProjection, Vec<String>), DiffError> {
    let mut projection = DiffProjection::Full;
    let mut projected = false;
    let mut cleaned = Vec::with_capacity(args.len());
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].as_str();
        if argument == "--" {
            cleaned.extend(args[index..].iter().cloned());
            break;
        }
        if matches!(argument, "-c" | "-s" | "-r" | "-t" | "-p") {
            cleaned.push(args[index].clone());
            if let Some(value) = args.get(index + 1) {
                cleaned.push(value.clone());
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if argument == "-v" {
            if projected {
                return Err(DiffError::Invalid(
                    "-v accepts only one projection".to_owned(),
                ));
            }
            let value = args
                .get(index + 1)
                .filter(|value| !value.is_empty() && !value.starts_with('-'))
                .ok_or_else(|| DiffError::Invalid("-v requires stat, patch, or full".to_owned()))?;
            projection = match value.as_str() {
                "stat" => DiffProjection::Stat,
                "patch" => DiffProjection::Patch,
                "full" => DiffProjection::Full,
                _ => {
                    return Err(DiffError::Invalid(
                        "invalid -v projection; expected stat, patch, or full".to_owned(),
                    ));
                }
            };
            projected = true;
            index += 2;
            continue;
        }
        cleaned.push(args[index].clone());
        index += 1;
    }
    Ok((projection, cleaned))
}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, DiffError> {
    let (projection, args) = extract_projection(args)?;
    let args = args.as_slice();
    if let Some(range) = parse_revision_range(args)? {
        return render_committed_range(&range, requested_root, projection);
    }
    if let Some((stream, selectors)) = parse_stream_selector(args)? {
        return render_stream_diff(stream, &selectors, requested_root, projection);
    }
    if let Some(path) = parse_dpk_path(args)? {
        let value = dpk_diff::render(&path, requested_root).map_err(|error| match error {
            dpk_diff::DpkDiffError::Invalid(message) => DiffError::Invalid(message),
            dpk_diff::DpkDiffError::Failed(message) => DiffError::Failed(message),
        })?;
        return Ok(if projection == DiffProjection::Full {
            value
        } else {
            project_dpk_records(&value, projection)
        });
    }
    if let Some((changelist, paths)) = parse_changelist_selector(args)? {
        return render_worktree_diff(requested_root, Some(changelist), &paths, projection);
    }
    let (arguments, terminated_paths) = args
        .iter()
        .position(|argument| argument == "--")
        .map_or((args, None), |index| {
            (&args[..index], Some(&args[index + 1..]))
        });
    let mut paths = Vec::new();
    for argument in arguments {
        if argument.starts_with('-') {
            return Err(DiffError::Invalid("usage: diff [<path>...]".to_owned()));
        }
        paths.push(argument.as_str());
    }
    if let Some(terminated) = terminated_paths {
        paths.extend(terminated.iter().map(String::as_str));
    }
    if paths.len() == 1 && crate::path_policy::classify_selector(paths[0]).is_none() {
        return render_pending_path_diff(paths[0], requested_root, projection);
    }
    render_worktree_diff(requested_root, None, &paths, projection)
}

fn project_dpk_records(value: &Value, projection: DiffProjection) -> Value {
    let Value::Array(records) = value else {
        return value.clone();
    };
    let mut projected = Vec::with_capacity(records.len());
    for record in records {
        if record.get("kind").and_then(Value::as_str) != Some("file") {
            projected.push(record.clone());
            continue;
        }
        let format = record
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("text");
        let patch = (projection == DiffProjection::Patch).then(|| {
            let diff = record.get("diff").and_then(Value::as_str).unwrap_or("");
            (format, diff)
        });
        projected.push(build_compact_file_record(
            CompactFileRecord {
                path: record.get("path").and_then(Value::as_str).unwrap_or(""),
                action: record.get("action").and_then(Value::as_str).unwrap_or(""),
                old_path: record.get("oldPath").and_then(Value::as_str).unwrap_or(""),
                new_path: record.get("newPath").and_then(Value::as_str).unwrap_or(""),
                file_type: record.get("type").and_then(Value::as_str).unwrap_or(""),
                additions: record.get("additions").and_then(Value::as_u64),
                deletions: record.get("deletions").and_then(Value::as_u64),
                cl: None,
            },
            projection,
            patch,
        ));
    }
    Value::Array(projected)
}

fn build_compact_file_record(
    record: CompactFileRecord<'_>,
    projection: DiffProjection,
    patch: Option<(&str, &str)>,
) -> Value {
    let mut fields = serde_json::Map::new();
    fields.insert("kind".to_owned(), Value::String("file".to_owned()));
    fields.insert("path".to_owned(), Value::String(record.path.to_owned()));
    fields.insert("action".to_owned(), Value::String(record.action.to_owned()));
    fields.insert(
        "oldPath".to_owned(),
        Value::String(record.old_path.to_owned()),
    );
    fields.insert(
        "newPath".to_owned(),
        Value::String(record.new_path.to_owned()),
    );
    fields.insert(
        "type".to_owned(),
        Value::String(record.file_type.to_owned()),
    );
    fields.insert(
        "additions".to_owned(),
        record.additions.map_or(Value::Null, Value::from),
    );
    fields.insert(
        "deletions".to_owned(),
        record.deletions.map_or(Value::Null, Value::from),
    );
    if let Some(changelist) = record.cl {
        fields.insert("cl".to_owned(), Value::String(changelist.to_owned()));
    }
    if projection == DiffProjection::Patch {
        let (format, diff) = patch.unwrap_or(("unified", ""));
        fields.insert("format".to_owned(), Value::String(format.to_owned()));
        fields.insert("diff".to_owned(), Value::String(diff.to_owned()));
    }
    Value::Object(fields)
}

struct RevisionRange {
    base: String,
    tip: Option<String>,
    selectors: Vec<String>,
}

fn parse_revision_range(args: &[String]) -> Result<Option<RevisionRange>, DiffError> {
    let has_range_option = args
        .iter()
        .take_while(|argument| argument.as_str() != "--")
        .any(|argument| matches!(argument.as_str(), "-r" | "-t"));
    if !has_range_option {
        return Ok(None);
    }

    let mut base = None;
    let mut tip = None;
    let mut selectors = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].as_str();
        if argument == "--" {
            selectors.extend(args[index + 1..].iter().cloned());
            break;
        }
        match argument {
            "-r" | "-t" => {
                let is_base = argument == "-r";
                let endpoint = if is_base { &mut base } else { &mut tip };
                if endpoint.is_some() {
                    return Err(DiffError::Invalid("usage: diff".to_owned()));
                }
                let value = args
                    .get(index + 1)
                    .filter(|value| !value.is_empty() && !value.starts_with('-'))
                    .ok_or_else(|| DiffError::Invalid(format!("{argument} requires a revision")))?;
                *endpoint = Some(value.clone());
                index += 1;
            }
            "-c" | "-s" | "-p" => {
                return Err(DiffError::Invalid(
                    "range diff cannot be combined with -c, -s, or -p".to_owned(),
                ));
            }
            value if value.starts_with('-') => {
                return Err(DiffError::Invalid("usage: diff".to_owned()));
            }
            _ => selectors.push(argument.to_owned()),
        }
        index += 1;
    }

    let Some(base) = base else {
        return Err(DiffError::Invalid("-t requires -r".to_owned()));
    };
    Ok(Some(RevisionRange {
        base,
        tip,
        selectors,
    }))
}

fn parse_stream_selector(args: &[String]) -> Result<Option<(&str, Vec<String>)>, DiffError> {
    let (options, terminated) = match args.iter().position(|argument| argument == "--") {
        Some(index) => (&args[..index], &args[index + 1..]),
        None => (args, &[][..]),
    };
    if !options.iter().any(|argument| argument == "-s") {
        return Ok(None);
    }
    let mut stream = None;
    let mut selectors = Vec::new();
    let mut options = options.iter();
    while let Some(argument) = options.next() {
        if argument == "-s" && stream.is_none() {
            let name = options
                .next()
                .filter(|name| !name.is_empty() && !name.starts_with('-'))
                .ok_or_else(|| DiffError::Invalid("-s requires a stream name or .".to_owned()))?;
            stream = Some(name.as_str());
        } else if argument.starts_with('-') {
            return Err(DiffError::Invalid(
                "-s accepts one stream and cannot be combined with -c or -p".to_owned(),
            ));
        } else {
            selectors.push(argument.clone());
        }
    }
    selectors.extend(terminated.iter().cloned());
    Ok(stream.map(|stream| (stream, selectors)))
}

fn render_stream_diff(
    stream: &str,
    selectors: &[String],
    requested_root: &Path,
    projection: DiffProjection,
) -> Result<Value, DiffError> {
    let discovered = GitRepository::discover(requested_root)
        .map_err(|error| DiffError::Failed(error.to_string()))?;
    if let Some(entry) = crate::dpk_sidequest::review_source(requested_root, stream)
        .map_err(|error| DiffError::Invalid(error.to_string()))?
    {
        let mut records = crate::dpk_sidequest::review_payload(requested_root, &entry)
            .map_err(|error| DiffError::Invalid(error.to_string()))?;
        if !selectors.is_empty() {
            let paths: Vec<_> = records
                .iter()
                .filter_map(|row| row["path"].as_str().map(str::to_owned))
                .collect();
            let patterns = selectors
                .iter()
                .map(|raw| range_selector_pattern(raw, &discovered, requested_root, &paths, &[]))
                .collect::<Result<Vec<_>, _>>()?;
            records.retain(|row| {
                row["path"].as_str().is_none_or(|path| {
                    patterns
                        .iter()
                        .any(|pattern| crate::files::glob_match(pattern, path))
                })
            });
        }
        let value = Value::Array(records);
        return Ok(if projection == DiffProjection::Full {
            value
        } else {
            project_dpk_records(&value, projection)
        });
    }
    let home_dir =
        crate::config::platform_home_dir().map_err(|error| DiffError::Failed(error.to_string()))?;
    let range =
        crate::history::stream_range(&discovered, &home_dir, stream).map_err(
            |error| match error {
                crate::history::HistoryError::Invalid(message) => DiffError::Invalid(message),
                error => DiffError::Failed(error.to_string()),
            },
        )?;
    let base = range.base.ok_or_else(|| {
        DiffError::Invalid(format!(
            "stream {} has no upstream to compare with; use sd diff for pending changes or sd diff -r <rev> for commits",
            range.name
        ))
    })?;
    render_commit_pair(
        &discovered,
        (base, range.tip),
        Some(&range.name),
        selectors,
        requested_root,
        projection,
    )
}

fn render_worktree_diff(
    requested_root: &Path,
    selected_cl: Option<&str>,
    selected_paths: &[&str],
    projection: DiffProjection,
) -> Result<Value, DiffError> {
    let discovered = GitRepository::discover(requested_root)
        .map_err(|error| DiffError::Failed(error.to_string()))?;
    let repo_root =
        discovered.info().worktree.clone().ok_or_else(|| {
            DiffError::Failed("the current repository has no worktree".to_owned())
        })?;
    let head = discovered
        .info()
        .head
        .as_deref()
        .map(Oid::from_str)
        .transpose()
        .map_err(|error| DiffError::Failed(format!("could not read HEAD commit: {error}")))?;
    let pending = read_pending_state(&discovered)?;
    let opened_dir_exists = |relative_dir: &str| {
        let prefix = format!("{}/", normalize_workspace_path(relative_dir));
        pending.changelists.values().any(|change| {
            change.files.iter().any(|file| {
                workspace_relative_path(&repo_root, &file.workspace_path)
                    .is_some_and(|path| path.starts_with(&prefix))
            })
        })
    };
    let mut path_filters = Vec::with_capacity(selected_paths.len());
    for path in selected_paths {
        path_filters.push(selected_path_filter(
            &repo_root,
            requested_root,
            path,
            opened_dir_exists,
        )?);
    }
    if let Some(changelist) = selected_cl.filter(|cl| !pending.changelists.contains_key(*cl)) {
        let commit = discovered.resolve_commitish(changelist).map_err(|error| {
            DiffError::Invalid(format!(
                "unknown changelist or revision {changelist}: {error}"
            ))
        })?;
        return render_committed_diff(&discovered, commit, &path_filters, projection);
    }
    let mut suppressed_native_exact = HashSet::new();
    let mut suppressed_native_folded = HashSet::new();
    let mut pending_moves = BTreeMap::<String, (String, String)>::new();
    let pending_count: usize = pending
        .changelists
        .values()
        .map(|value| value.files.len())
        .sum();
    let mut pending_by_path: HashMap<String, (&str, &OpenedFile)> =
        HashMap::with_capacity(pending_count);
    let mut depot_to_workspace: HashMap<&str, String> = HashMap::with_capacity(pending_count);
    for (cl, value) in &pending.changelists {
        for opened in &value.files {
            if let Some(relative) = workspace_relative_path(&repo_root, &opened.workspace_path) {
                pending_by_path
                    .entry(relative.clone())
                    .or_insert((cl.as_str(), opened));
                depot_to_workspace
                    .entry(opened.depot_path.as_str())
                    .or_insert(relative);
            }
            if opened.action != "move" {
                continue;
            }
            let Some(moved_from_raw) = opened.moved_from.as_deref() else {
                continue;
            };
            let new_path = normalize_path(&opened.workspace_path);
            let old_path = normalize_path(moved_from_raw);
            suppressed_native_exact.insert(new_path.clone());
            suppressed_native_exact.insert(old_path.clone());
            if new_path.eq_ignore_ascii_case(&old_path) {
                suppressed_native_folded.insert(new_path.to_lowercase());
            }
            let replace = pending_moves.get(&new_path).is_none_or(|(existing_cl, _)| {
                existing_cl != DEFAULT_CHANGELIST && cl == DEFAULT_CHANGELIST
            });
            if replace {
                pending_moves.insert(new_path, (cl.clone(), old_path));
            }
        }
    }

    let scoped_pathspecs: Option<Vec<String>> = if let Some(cl) =
        selected_cl.filter(|cl| *cl != DEFAULT_CHANGELIST)
    {
        let mut paths = BTreeSet::new();
        if let Some(changelist) = pending.changelists.get(cl) {
            for opened in &changelist.files {
                if opened.action == "move" {
                    continue;
                }
                if let Some(relative) = workspace_relative_path(&repo_root, &opened.workspace_path)
                {
                    if path_matches_filter(&relative, &path_filters) {
                        paths.insert(relative);
                    }
                }
            }
        }
        if let Some(ownership) = pending.chunk_ownership.as_ref() {
            for (depot_path, assignments) in ownership {
                if assignments.iter().any(|assignment| assignment.cl == cl) {
                    let candidate = depot_to_workspace
                        .get(depot_path.as_str())
                        .cloned()
                        .or_else(|| {
                            depot_path
                                .strip_prefix("//depot/")
                                .map(normalize_workspace_path)
                        });
                    if let Some(relative) = candidate {
                        if path_matches_filter(&relative, &path_filters) {
                            paths.insert(relative);
                        }
                    }
                }
            }
        }
        Some(paths.into_iter().collect())
    } else if !path_filters.is_empty() {
        crate::path_policy::scope_pathspecs_for_selectors(&path_filters)
    } else {
        None
    };

    let mut entries = match scoped_pathspecs.as_deref() {
        Some([]) => Vec::new(),
        Some(pathspecs) => discovered
            .diff_commit_to_worktree_scoped(head, pathspecs, true)
            .map_err(|error| DiffError::Failed(error.to_string()))?,
        None => discovered
            .diff_commit_to_worktree_scoped(head, &[], false)
            .map_err(|error| DiffError::Failed(error.to_string()))?,
    };
    entries.retain(|entry| {
        !entry
            .new_path
            .as_deref()
            .is_some_and(crate::git_engine::is_nested_repository_entry)
    });
    let mut records = vec![json!({
        "kind": "meta",
        "head": head.map(|head| head.to_string()),
        "previewKind": "worktree",
        "readOnly": true,
    })];

    let mut next_record_index = 0usize;
    for (new_path, (owner, old_path)) in &pending_moves {
        let matches_filter = path_matches_filter(new_path, &path_filters)
            || path_matches_filter(old_path, &path_filters);
        if !matches_filter {
            continue;
        }
        let synthetic_entry = GitDiffEntry {
            status: git2::Delta::Renamed,
            old_path: Some(old_path.clone()),
            new_path: Some(new_path.clone()),
            old_oid: None,
            new_oid: None,
        };
        if let Some(selected) = selected_cl {
            let opened = pending_by_path
                .get(&normalize_workspace_path(new_path))
                .map(|(_, file)| *file);
            if let Some(selected_records) = render_selected_pending_file(
                &synthetic_entry,
                next_record_index,
                &discovered,
                PendingSelection {
                    pending: &pending,
                    opened_file: opened,
                    owner,
                    selected,
                    projection,
                },
            )? {
                next_record_index += 1;
                records.extend(selected_records);
            }
            continue;
        }
        let old_bytes = discovered
            .read_head_worktree_form(Path::new(old_path))
            .map_err(|error| DiffError::Failed(error.to_string()))?;
        let new_bytes = discovered
            .read_worktree_bytes(Path::new(new_path))
            .map_err(|error| DiffError::Failed(error.to_string()))?;
        let patch = buffer_patch(&synthetic_entry, old_bytes.as_deref(), new_bytes.as_deref())?;
        records.push(render_file_contents(
            &synthetic_entry,
            next_record_index,
            Some(&patch),
            owner,
            old_bytes,
            new_bytes,
            projection,
        )?);
        next_record_index += 1;
    }

    let mut jobs = Vec::with_capacity(entries.len());
    for entry in &entries {
        if is_workspace_path(entry) {
            continue;
        }
        let path = entry_key(entry);
        if suppressed_native_exact.contains(&path)
            || suppressed_native_folded.contains(&path.to_lowercase())
        {
            continue;
        }
        if !path_matches_filter(&path, &path_filters) {
            continue;
        }
        let pending_match = pending_by_path
            .get(&normalize_workspace_path(&path))
            .copied();
        let owner = pending_match.map_or(DEFAULT_CHANGELIST, |(owner, _)| owner);
        let record_index = next_record_index;
        if let Some(selected) = selected_cl {
            if let Some(selected_records) = render_selected_pending_file(
                entry,
                record_index,
                &discovered,
                PendingSelection {
                    pending: &pending,
                    opened_file: pending_match.map(|(_, file)| file),
                    owner,
                    selected,
                    projection,
                },
            )? {
                next_record_index += 1;
                records.extend(selected_records);
            }
            continue;
        }
        jobs.push(RenderJob {
            entry,
            record_index,
            path,
            changelist: owner,
        });
        next_record_index += 1;
    }
    records.extend(render_files(
        &jobs,
        &repo_root,
        &discovered,
        head,
        projection,
    )?);
    Ok(Value::Array(records))
}

struct RenderJob<'a> {
    entry: &'a GitDiffEntry,
    record_index: usize,
    path: String,
    changelist: &'a str,
}

/// Renders the files in worker threads.
///
/// WHY: An edited text file gets its patch from its own bytes. To print the native patch of each
/// such file too, and then drop it, took 4.6 s of 8.5 s for 3,000 files.
fn render_files(
    jobs: &[RenderJob<'_>],
    repo_root: &Path,
    repository: &GitRepository,
    head: Option<Oid>,
    projection: DiffProjection,
) -> Result<Vec<Value>, DiffError> {
    let _sample = crate::perf::sample("diff:render-files");
    let failed =
        |error: crate::git_engine::GitRepositoryError| DiffError::Failed(error.to_string());
    let render = |jobs: &[&RenderJob<'_>], patches: Option<&BTreeMap<String, RenderedPatch>>| {
        repository
            .map_in_workers(jobs, |repository, jobs| {
                Ok(jobs
                    .iter()
                    .map(|job| render_file(job, repo_root, repository, patches, projection))
                    .collect())
            })
            .map_err(failed)?
            .into_iter()
            .collect::<Result<Vec<_>, DiffError>>()
    };
    let mut rendered = render(&jobs.iter().collect::<Vec<_>>(), None)?;
    crate::perf::add("diff:files", jobs.len());
    crate::perf::add(
        "diff:bytes-read",
        rendered.iter().map(|file| file.bytes_read).sum(),
    );

    let missing = (0..jobs.len())
        .filter(|index| rendered[*index].record.is_none())
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let native = repository.native_repository();
        let tree = head
            .map(|head| native.find_commit(head).and_then(|commit| commit.tree()))
            .transpose()
            .map_err(|error| DiffError::Failed(format!("could not read HEAD tree: {error}")))?;
        let missing_jobs = missing
            .iter()
            .map(|index| &jobs[*index])
            .collect::<Vec<_>>();
        let pathspecs = missing_jobs
            .iter()
            .filter_map(|job| {
                let entry = job.entry;
                entry.new_path.as_deref().or(entry.old_path.as_deref())
            })
            .collect::<Vec<_>>();
        crate::perf::add("diff:native-patches", pathspecs.len());
        let patches = native_patch_bodies(native, tree.as_ref(), Some(&pathspecs))?;
        for (index, file) in missing
            .into_iter()
            .zip(render(&missing_jobs, Some(&patches))?)
        {
            rendered[index] = file;
        }
    }
    Ok(rendered
        .into_iter()
        .filter_map(|file| file.record)
        .collect())
}

fn render_committed_diff(
    repository: &GitRepository,
    commit: Oid,
    path_filters: &[crate::path_policy::OpenedSelector],
    projection: DiffProjection,
) -> Result<Value, DiffError> {
    let entries = repository
        .diff_commit_from_first_parent(commit)
        .map_err(|error| DiffError::Failed(error.to_string()))?;
    let changelist = commit.to_string();
    render_committed_entries(
        repository,
        entries,
        &changelist,
        CommittedDiffMode::Commit { path_filters },
        projection,
    )
}

enum CommittedDiffMode<'a> {
    Commit {
        path_filters: &'a [crate::path_policy::OpenedSelector],
    },
    Range {
        base: &'a str,
        selectors: &'a [String],
        stream: Option<&'a str>,
    },
}

fn render_committed_range(
    range: &RevisionRange,
    requested_root: &Path,
    projection: DiffProjection,
) -> Result<Value, DiffError> {
    let discovered = GitRepository::discover(requested_root)
        .map_err(|error| DiffError::Failed(error.to_string()))?;
    let base = discovered.resolve_commitish(&range.base).map_err(|error| {
        DiffError::Invalid(format!("cannot resolve revision {}: {error}", range.base))
    })?;
    let tip_name = range.tip.as_deref().unwrap_or("HEAD");
    let tip = discovered.resolve_commitish(tip_name).map_err(|error| {
        DiffError::Invalid(format!("cannot resolve revision {tip_name}: {error}"))
    })?;
    render_commit_pair(
        &discovered,
        (base, tip),
        None,
        &range.selectors,
        requested_root,
        projection,
    )
}

fn render_commit_pair(
    repository: &GitRepository,
    (base, tip): (Oid, Oid),
    stream: Option<&str>,
    requested_selectors: &[String],
    requested_root: &Path,
    projection: DiffProjection,
) -> Result<Value, DiffError> {
    let entries = repository
        .diff_commits(base, tip)
        .map_err(|error| DiffError::Failed(error.to_string()))?;
    let base_paths = committed_blob_paths(repository, base)?;
    let tip_paths = committed_blob_paths(repository, tip)?;
    let mut selectors = Vec::new();
    for selector in requested_selectors {
        let pattern = range_selector_pattern(
            selector,
            repository,
            requested_root,
            &base_paths,
            &tip_paths,
        )?;
        if !selectors.contains(&pattern) {
            selectors.push(pattern);
        }
    }
    let base_name = base.to_string();
    let tip_name = tip.to_string();
    render_committed_entries(
        repository,
        entries,
        &tip_name,
        CommittedDiffMode::Range {
            base: &base_name,
            selectors: &selectors,
            stream,
        },
        projection,
    )
}

fn committed_blob_paths(repository: &GitRepository, commit: Oid) -> Result<Vec<String>, DiffError> {
    repository
        .list_tree(commit)
        .map_err(|error| DiffError::Failed(error.to_string()))
        .map(|entries| {
            entries
                .into_iter()
                .filter(|entry| entry.kind == Some(git2::ObjectType::Blob))
                .map(|entry| normalize_path(&entry.path))
                .collect()
        })
}

fn range_selector_pattern(
    raw_selector: &str,
    repository: &GitRepository,
    requested_root: &Path,
    base_paths: &[String],
    tip_paths: &[String],
) -> Result<String, DiffError> {
    let normalized = raw_selector.replace('\\', "/");
    let selector = normalized.strip_prefix("./").unwrap_or(&normalized);
    if selector.is_empty() || selector == "." || selector == "..." {
        let prefix = range_repo_relative_literal(".", repository, requested_root)?;
        return Ok(if prefix.is_empty() {
            "...".to_owned()
        } else {
            format!("{prefix}/...")
        });
    }
    let explicit_directory = selector.ends_with('/');
    let selector = selector
        .strip_suffix('/')
        .filter(|_| explicit_directory)
        .unwrap_or(selector);
    if selector.is_empty() {
        return range_repo_relative_literal(&normalized, repository, requested_root);
    }
    if let Some(prefix) = selector.strip_suffix("/...") {
        let prefix = if prefix.is_empty() { "." } else { prefix };
        let relative = range_repo_relative_literal(prefix, repository, requested_root)?;
        return Ok(if relative.is_empty() {
            "...".to_owned()
        } else {
            format!("{relative}/...")
        });
    }
    if selector.contains('*') || selector.contains('?') || selector.contains("...") {
        return range_repo_relative_literal(selector, repository, requested_root);
    }

    let relative = range_repo_relative_literal(selector, repository, requested_root)?;
    if relative.is_empty() {
        return Ok("...".to_owned());
    }
    let prefix = format!("{relative}/");
    if explicit_directory
        || base_paths
            .iter()
            .chain(tip_paths)
            .any(|path| path.starts_with(&prefix))
    {
        return Err(DiffError::Invalid(format!(
            "a bare directory is not a selector; use {raw_selector}/..."
        )));
    }
    Ok(relative)
}

fn range_repo_relative_literal(
    path: &str,
    repository: &GitRepository,
    requested_root: &Path,
) -> Result<String, DiffError> {
    crate::files::repo_relative_literal(path, repository, requested_root).map_err(|error| {
        match error {
            crate::files::FilesError::Invalid(message) => DiffError::Invalid(message),
            crate::files::FilesError::Failed(message) => DiffError::Failed(message),
            crate::files::FilesError::Publication(error) => DiffError::Failed(error.to_string()),
        }
    })
}

fn render_committed_entries(
    repository: &GitRepository,
    entries: Vec<GitDiffEntry>,
    head: &str,
    mode: CommittedDiffMode<'_>,
    projection: DiffProjection,
) -> Result<Value, DiffError> {
    let mut records = match &mode {
        CommittedDiffMode::Commit { .. } => vec![json!({
            "kind": "meta",
            "head": head,
            "previewKind": "commit",
            "readOnly": true,
        })],
        CommittedDiffMode::Range { base, .. } => vec![json!({
            "kind": "meta",
            "head": head,
            "base": base,
            "tip": head,
            "previewKind": "range",
            "readOnly": true,
        })],
    };
    if let CommittedDiffMode::Range {
        stream: Some(stream),
        ..
    } = &mode
    {
        records[0]["previewKind"] = json!("stream");
        records[0]["previewStream"] = json!(stream);
    }
    for (record_index, entry) in entries.iter().enumerate() {
        let path = entry_key(entry);
        let selected = match &mode {
            CommittedDiffMode::Commit { path_filters } => path_matches_filter(&path, path_filters),
            CommittedDiffMode::Range { selectors, .. } => {
                selectors.is_empty()
                    || selectors
                        .iter()
                        .any(|selector| crate::files::glob_match(selector, &path))
            }
        };
        if is_workspace_path(entry) || !selected {
            continue;
        }
        let old_bytes = entry
            .old_oid
            .map(|oid| repository.read_blob(oid))
            .transpose()
            .map_err(|error| DiffError::Failed(error.to_string()))?;
        let new_bytes = entry
            .new_oid
            .map(|oid| repository.read_blob(oid))
            .transpose()
            .map_err(|error| DiffError::Failed(error.to_string()))?;
        let patch = buffer_patch(entry, old_bytes.as_deref(), new_bytes.as_deref())?;
        let mut record = render_file_contents(
            entry,
            record_index,
            Some(&patch),
            head,
            old_bytes,
            new_bytes,
            projection,
        )?;
        if projection == DiffProjection::Full {
            match &mode {
                CommittedDiffMode::Commit { .. } => {
                    record["source"]["origin"] = json!("commit");
                    record["context"] = json!({
                        "recordIndex": record_index,
                        "commit": head,
                        "readOnly": true,
                    });
                }
                CommittedDiffMode::Range { base, .. } => {
                    record["source"]["origin"] = json!("range");
                    record["context"] = json!({
                        "recordIndex": record_index,
                        "base": base,
                        "tip": head,
                        "readOnly": true,
                    });
                }
            }
        }
        records.push(record);
    }
    Ok(Value::Array(records))
}

fn path_matches_filter(path: &str, filters: &[crate::path_policy::OpenedSelector]) -> bool {
    filters.is_empty() || filters.iter().any(|selector| selector.matches(path))
}

fn render_selected_pending_file(
    entry: &GitDiffEntry,
    record_index: usize,
    repository: &GitRepository,
    selection: PendingSelection<'_>,
) -> Result<Option<Vec<Value>>, DiffError> {
    let _sample = crate::perf::sample("diff:render-file");
    let PendingSelection {
        pending,
        opened_file,
        owner,
        selected,
        projection,
    } = selection;
    let path = entry_key(entry);
    let depot_path = opened_file
        .map(|file| file.depot_path.clone())
        .unwrap_or_else(|| format!("//depot/{}", normalize_workspace_path(&path)));
    let assignments = pending
        .chunk_ownership
        .as_ref()
        .and_then(|ownership| ownership.get(&depot_path))
        .map_or(&[][..], Vec::as_slice);
    if selected != owner
        && !assignments
            .iter()
            .any(|assignment| assignment.cl == selected)
    {
        return Ok(None);
    }
    let read = crate::perf::sample("diff:read-files");
    let old_bytes = entry
        .old_path
        .as_ref()
        .map(|path| repository.read_head_worktree_form(Path::new(path)))
        .transpose()
        .map_err(|error| DiffError::Failed(error.to_string()))?
        .flatten();
    let mut new_bytes = entry
        .new_path
        .as_ref()
        .map(|path| repository.read_worktree_bytes(Path::new(path)))
        .transpose()
        .map_err(|error| DiffError::Failed(error.to_string()))?
        .flatten();
    count_file(old_bytes.as_deref(), new_bytes.as_deref());
    drop(read);
    let mut selected_chunks = Vec::new();
    if let (git2::Delta::Modified | git2::Delta::Renamed, Some(head), Some(work)) =
        (entry.status, old_bytes.as_deref(), new_bytes.as_deref())
    {
        if !is_binary(head) && !is_binary(work) {
            let views = chunks_for_file(pending, &depot_path, head, work, owner);
            if !views.is_empty() && !views.iter().any(|view| view.cl == selected) {
                return Ok(None);
            }
            selected_chunks = views
                .into_iter()
                .filter(|view| view.cl == selected)
                .collect();
            if !(assignments.is_empty() && selected == owner) {
                new_bytes = Some(crate::chunks::materialize_with_ownership(
                    head,
                    work,
                    assignments,
                    selected,
                    owner,
                ));
            }
        }
    }
    if selected_chunks.is_empty() && selected != owner {
        return Ok(None);
    }
    let patch = buffer_patch(entry, old_bytes.as_deref(), new_bytes.as_deref())?;
    let mut records = vec![render_file_contents(
        entry,
        record_index,
        Some(&patch),
        selected,
        old_bytes,
        new_bytes,
        projection,
    )?];
    records.extend(selected_chunks.iter().map(|view| chunk_record(&path, view)));
    Ok(Some(records))
}

fn count_file(old: Option<&[u8]>, new: Option<&[u8]>) {
    let size = |bytes: Option<&[u8]>| bytes.map_or(0, <[u8]>::len);
    crate::perf::add("diff:files", 1);
    crate::perf::add("diff:bytes-read", size(old) + size(new));
}

fn buffer_patch(
    entry: &GitDiffEntry,
    old_bytes: Option<&[u8]>,
    new_bytes: Option<&[u8]>,
) -> Result<RenderedPatch, DiffError> {
    let _sample = crate::perf::sample("diff:compare-lines");
    let mut patch = git2::Patch::from_buffers(
        old_bytes.unwrap_or_default(),
        entry.old_path.as_deref().map(Path::new),
        new_bytes.unwrap_or_default(),
        entry.new_path.as_deref().map(Path::new),
        None,
    )
    .map_err(|error| DiffError::Failed(format!("could not render selected diff: {error}")))?;
    let mut rendered = RenderedPatch::default();
    patch
        .print(&mut |_delta, _hunk, line| {
            append_diff_line(&mut rendered, &line);
            true
        })
        .map_err(|error| {
            DiffError::Failed(format!("could not read selected diff patch: {error}"))
        })?;
    Ok(rendered)
}

fn parse_changelist_selector(args: &[String]) -> Result<Option<(&str, Vec<&str>)>, DiffError> {
    let (arguments, terminated_paths) = args
        .iter()
        .position(|argument| argument == "--")
        .map_or((args, None), |index| {
            (&args[..index], Some(&args[index + 1..]))
        });
    if !arguments.iter().any(|arg| arg == "-c") {
        return Ok(None);
    }
    let mut cl = None;
    let mut paths = Vec::new();
    let mut index = 0;
    while index < arguments.len() {
        let argument = arguments[index].as_str();
        if argument == "-c" {
            if cl.is_some() {
                return Err(DiffError::Invalid(
                    "usage: diff [<path>...] -c <cl>".to_owned(),
                ));
            }
            index += 1;
            let Some(value) = arguments.get(index) else {
                return Err(DiffError::Invalid(
                    "usage: diff [<path>...] -c <cl>".to_owned(),
                ));
            };
            cl = Some(value.as_str());
        } else if argument.starts_with('-') {
            return Err(DiffError::Invalid(
                "usage: diff [<path>...] -c <cl>".to_owned(),
            ));
        } else {
            paths.push(argument);
        }
        index += 1;
    }
    let cl = cl.ok_or_else(|| DiffError::Invalid("usage: diff [<path>...] -c <cl>".to_owned()))?;
    if cl.trim().is_empty() || cl.starts_with('-') {
        return Err(DiffError::Invalid(
            "-c requires a changelist or revision".to_owned(),
        ));
    }
    if let Some(terminated) = terminated_paths {
        paths.extend(terminated.iter().map(String::as_str));
    }
    Ok(Some((cl, paths)))
}

fn selected_path_filter(
    repo_root: &Path,
    requested_root: &Path,
    argument: &str,
    is_known_dir: impl Fn(&str) -> bool,
) -> Result<crate::path_policy::OpenedSelector, DiffError> {
    crate::path_policy::resolve_opened_selector(argument, repo_root, requested_root, is_known_dir)
        .map_err(|error| match error {
            crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                DiffError::Invalid(message)
            }
            crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                DiffError::Failed(message)
            }
        })
}

fn render_pending_path_diff(
    argument: &str,
    requested_root: &Path,
    projection: DiffProjection,
) -> Result<Value, DiffError> {
    let discovered = GitRepository::discover(requested_root)
        .map_err(|error| DiffError::Failed(error.to_string()))?;
    let repo_root =
        discovered.info().worktree.as_ref().ok_or_else(|| {
            DiffError::Failed("the current repository has no worktree".to_owned())
        })?;
    let state = read_pending_state(&discovered)?;
    let opened_dir_exists = |relative_dir: &str| {
        let prefix = format!("{}/", normalize_workspace_path(relative_dir));
        state.changelists.values().any(|change| {
            change.files.iter().any(|file| {
                workspace_relative_path(repo_root, &file.workspace_path)
                    .is_some_and(|path| path.starts_with(&prefix))
            })
        })
    };
    let selector = selected_path_filter(repo_root, requested_root, argument, opened_dir_exists)?;
    let path = match selector {
        crate::path_policy::OpenedSelector::Literal(path) => normalize_workspace_path(&path),
        crate::path_policy::OpenedSelector::Pattern(_) => {
            return render_worktree_diff(requested_root, None, &[argument], projection);
        }
    };
    let opened = pending_file(&state, repo_root, &path);

    let head = discovered.info().head.as_deref();
    let head_oid = head
        .map(Oid::from_str)
        .transpose()
        .map_err(|error| DiffError::Failed(format!("could not read HEAD commit: {error}")))?;
    let entries = discovered
        .diff_commit_to_worktree_scoped(head_oid, std::slice::from_ref(&path), true)
        .map_err(|error| DiffError::Failed(error.to_string()))?;
    let (record_index, entry) = entries
        .iter()
        .enumerate()
        .find(|(_, entry)| {
            !is_workspace_path(entry) && normalize_workspace_path(&entry_key(entry)) == path
        })
        .ok_or_else(|| DiffError::Invalid(format!("no worktree changes for {path}")))?;

    let fallback_owner = opened.map_or(DEFAULT_CHANGELIST, |(owner, _)| owner);
    let file_cl = compact_pending_cl(&state, repo_root, &path, fallback_owner, projection);
    let job = RenderJob {
        entry,
        record_index,
        path: entry_key(entry),
        changelist: file_cl,
    };
    let mut file_record = render_files(&[job], repo_root, &discovered, head_oid, projection)?
        .pop()
        .ok_or_else(|| DiffError::Failed(format!("could not render {path}")))?;
    if projection == DiffProjection::Full {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| DiffError::Failed("system clock is before Unix epoch".to_owned()))?;
        let produced_at = iso_timestamp(now)?;
        if let Some((_, opened_file)) = opened {
            render_pending_file_metadata(
                &mut file_record,
                opened_file,
                &path,
                record_index,
                repo_root,
                &produced_at,
            )?;
        }
    }

    let mut records = vec![json!({ "kind": "meta", "head": head })];
    records.push(file_record);
    if let Some((owner, opened_file)) =
        opened.filter(|(_, file)| file.action == "edit" && file.file_type == "text")
    {
        let head_bytes = discovered
            .read_head_worktree_form(Path::new(&path))
            .map_err(|error| DiffError::Failed(error.to_string()))?;
        let work_bytes = discovered
            .read_worktree_bytes(Path::new(&path))
            .map_err(|error| DiffError::Failed(error.to_string()))?;
        if let (Some(head_bytes), Some(work_bytes)) = (head_bytes, work_bytes) {
            for view in chunks_for_file(
                &state,
                &opened_file.depot_path,
                &head_bytes,
                &work_bytes,
                owner,
            ) {
                records.push(chunk_record(&path, &view));
            }
        }
    }
    Ok(Value::Array(records))
}

fn read_pending_state(repository: &GitRepository) -> Result<PendingState, DiffError> {
    let paths = crate::workspace_paths::WorkspacePaths::from_common_git_dir(
        &repository.info().common_git_dir,
    )
    .ok_or_else(|| DiffError::Failed("repository common git directory has no parent".to_owned()))?;
    let worktree = crate::workspace_init::worktree_name(repository)
        .map_err(|error| DiffError::Failed(error.to_string()))?;
    crate::status::read_pending(&paths, &worktree)
        .map_err(|error| DiffError::Failed(error.to_string()))
}

fn pending_file<'a>(
    state: &'a PendingState,
    repo_root: &Path,
    path: &str,
) -> Option<(&'a str, &'a OpenedFile)> {
    let path = normalize_workspace_path(path);
    state
        .changelists
        .iter()
        .flat_map(|(owner, changelist)| {
            changelist
                .files
                .iter()
                .map(move |file| (owner.as_str(), file))
        })
        .find(|(_, file)| {
            workspace_relative_path(repo_root, &file.workspace_path).as_deref()
                == Some(path.as_str())
        })
}

fn compact_pending_cl<'a>(
    state: &'a PendingState,
    repo_root: &Path,
    path: &str,
    fallback_owner: &'a str,
    projection: DiffProjection,
) -> &'a str {
    if projection == DiffProjection::Full {
        return fallback_owner;
    }
    let path = normalize_workspace_path(path);
    let mut depot_path = None;
    for (owner, changelist) in &state.changelists {
        for file in &changelist.files {
            if workspace_relative_path(repo_root, &file.workspace_path).as_deref()
                != Some(path.as_str())
            {
                continue;
            }
            if depot_path.is_none() {
                depot_path = Some(file.depot_path.as_str());
            }
            if owner != DEFAULT_CHANGELIST {
                return owner.as_str();
            }
        }
    }
    let depot_path = depot_path
        .map(str::to_owned)
        .unwrap_or_else(|| format!("//depot/{}", path));
    if let Some(assignments) = state
        .chunk_ownership
        .as_ref()
        .and_then(|ownership| ownership.get(&depot_path))
    {
        if let Some(owner) = assignments
            .iter()
            .find(|assignment| assignment.cl != DEFAULT_CHANGELIST)
        {
            return owner.cl.as_str();
        }
    }
    fallback_owner
}

fn render_pending_file_metadata(
    record: &mut Value,
    opened_file: &OpenedFile,
    path: &str,
    record_index: usize,
    repo_root: &Path,
    produced_at: &str,
) -> Result<(), DiffError> {
    let file = record
        .as_object_mut()
        .ok_or_else(|| DiffError::Failed("diff file record is not an object".to_owned()))?;
    let action = file
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or(&opened_file.action)
        .to_owned();
    let file_type = file
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or(&opened_file.file_type)
        .to_owned();
    let workspace_path = repo_root.join(path).to_string_lossy().into_owned();
    file.insert("ocd".to_owned(), json!(""));
    file.insert("depotSpec".to_owned(), json!(opened_file.depot_path));
    file.insert("baseRev".to_owned(), Value::Null);
    file.insert("mappedSpec".to_owned(), json!(workspace_path));
    file.insert("readOnly".to_owned(), json!(false));
    file.remove("cl");
    let source = file
        .get_mut("source")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| DiffError::Failed("diff source record is not an object".to_owned()))?;
    source.insert("origin".to_owned(), json!("pending"));
    source.insert("producedAt".to_owned(), json!(produced_at));
    let context = json!({
        "recordIndex": record_index,
        "workspacePath": workspace_path,
        "depotPath": opened_file.depot_path,
        "action": action,
        "type": file_type,
    });
    file.insert("context".to_owned(), context);
    for key in ["orig", "changed"] {
        if let Some(reference) = file.get_mut(key).and_then(Value::as_object_mut) {
            reference.insert("path".to_owned(), json!(opened_file.depot_path));
        }
    }
    Ok(())
}

pub(crate) fn chunk_record(path: &str, view: &ChunkView) -> Value {
    json!({
        "kind": "chunk",
        "path": path,
        "index": view.index,
        "worktreeStart": view.worktree_start,
        "worktreeLines": view.worktree_lines,
        "headStart": view.head_start,
        "headLines": view.head_lines,
        "cl": view.cl,
    })
}

fn workspace_relative_path(repo_root: &Path, workspace_path: &str) -> Option<String> {
    let path = Path::new(workspace_path);
    let relative = if path.is_absolute() {
        PathBuf::from(rel_repo_path(path, repo_root))
    } else {
        path.to_path_buf()
    };
    normalized_relative_path(&relative)
}

fn normalized_relative_path(path: &Path) -> Option<String> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(value) => normalized.push(value),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if normalized.as_os_str().is_empty() {
        return None;
    }
    Some(normalize_workspace_path(&normalized.to_string_lossy()))
}

fn iso_timestamp(timestamp: std::time::Duration) -> Result<String, DiffError> {
    let seconds = i64::try_from(timestamp.as_secs())
        .map_err(|_| DiffError::Failed("timestamp is out of range".to_owned()))?;
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_date(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        timestamp.subsec_millis()
    ))
}

fn civil_date(days_since_epoch: i64) -> (i64, i64, i64) {
    let shifted_days = days_since_epoch + 719_468;
    let era = (if shifted_days >= 0 {
        shifted_days
    } else {
        shifted_days - 146_096
    }) / 146_097;
    let day_of_era = shifted_days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year, month, day)
}

fn parse_dpk_path(args: &[String]) -> Result<Option<PathBuf>, DiffError> {
    let mut dpk_path = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--" {
            if dpk_path.is_some() {
                return Err(DiffError::Invalid(
                    "-p cannot be combined with other diff source selectors".to_owned(),
                ));
            }
            return Ok(None);
        }
        match args[index].as_str() {
            "-p" => {
                if dpk_path.is_some() {
                    return Err(DiffError::Invalid(
                        "diff accepts only one DPK source".to_owned(),
                    ));
                }
                index += 1;
                let path = args
                    .get(index)
                    .filter(|value| !value.starts_with('-'))
                    .ok_or_else(|| {
                        DiffError::Invalid(format!("{} requires a DPK path", args[index - 1]))
                    })?;
                dpk_path = Some(PathBuf::from(path));
            }
            "-c" | "-s" | "-r" | "-t" => {
                if dpk_path.is_some() {
                    return Err(DiffError::Invalid(
                        "-p cannot be combined with other diff source selectors".to_owned(),
                    ));
                }
                return Ok(None);
            }
            value if value.starts_with('-') => {
                if dpk_path.is_some() {
                    return Err(DiffError::Invalid(
                        "-p cannot be combined with other diff source selectors".to_owned(),
                    ));
                }
                return Ok(None);
            }
            _ => {
                if dpk_path.is_some() {
                    return Err(DiffError::Invalid(
                        "-p cannot be combined with other diff source selectors".to_owned(),
                    ));
                }
                return Ok(None);
            }
        }
        index += 1;
    }
    Ok(dpk_path)
}

#[derive(Debug, Clone, Default, Eq, PartialEq)]
struct RenderedPatch {
    body: String,
    additions: usize,
    deletions: usize,
}

fn append_diff_line(rendered: &mut RenderedPatch, line: &git2::DiffLine<'_>) {
    let content = String::from_utf8_lossy(line.content());
    match line.origin() {
        'H' => rendered.body.push_str(&content),
        ' ' => {
            rendered.body.push(' ');
            rendered.body.push_str(&content);
        }
        '+' => {
            rendered.additions += 1;
            rendered.body.push('+');
            rendered.body.push_str(&content);
        }
        '-' => {
            rendered.deletions += 1;
            rendered.body.push('-');
            rendered.body.push_str(&content);
        }
        '=' | '>' | '<' => rendered.body.push_str(&content),
        'B' => rendered
            .body
            .push_str(content.trim_end_matches(['\r', '\n'])),
        _ => {}
    }
}

struct RenderedFile {
    /// Empty when the file needs its native patch and the caller did not supply one.
    record: Option<Value>,
    bytes_read: usize,
}

fn render_file(
    job: &RenderJob<'_>,
    repo_root: &Path,
    repository: &GitRepository,
    native_patches: Option<&BTreeMap<String, RenderedPatch>>,
    projection: DiffProjection,
) -> Result<RenderedFile, DiffError> {
    let entry = job.entry;
    let _sample = crate::perf::sample("diff:render-file");
    let old_path = entry.old_path.as_deref().map(normalize_path);
    let new_path = entry.new_path.as_deref().map(normalize_path);
    let read = crate::perf::sample("diff:read-files");
    let old_bytes = match old_path.as_deref() {
        Some(path) => repository
            .read_head_worktree_form(path)
            .map_err(|error| DiffError::Failed(error.to_string()))?,
        None => None,
    };
    let new_bytes = match new_path.as_deref() {
        Some(path) => read_worktree_file(repo_root, path)?,
        None => None,
    };
    let bytes_read = [&old_bytes, &new_bytes]
        .into_iter()
        .flatten()
        .map(Vec::len)
        .sum();
    drop(read);
    let canonical_patch = if entry.status == git2::Delta::Modified
        && old_bytes.as_deref().is_some_and(|bytes| !is_binary(bytes))
        && new_bytes.as_deref().is_some_and(|bytes| !is_binary(bytes))
    {
        let old_oid = entry
            .old_oid
            .ok_or_else(|| DiffError::Failed("modified diff entry has no base blob".to_owned()))?;
        let path = new_path.as_deref().ok_or_else(|| {
            DiffError::Failed("modified diff entry has no worktree path".to_owned())
        })?;
        let canonical_old = repository
            .read_blob(old_oid)
            .map_err(|error| DiffError::Failed(error.to_string()))?;
        let canonical_new = new_bytes
            .as_deref()
            .map(|bytes| repository.clean_worktree_form(path, bytes))
            .transpose()
            .map_err(|error| DiffError::Failed(error.to_string()))?;
        Some(buffer_patch(
            entry,
            Some(&canonical_old),
            canonical_new.as_deref(),
        )?)
    } else {
        None
    };
    if canonical_patch.is_none() && native_patches.is_none() {
        return Ok(RenderedFile {
            record: None,
            bytes_read,
        });
    }
    let native_patch = native_patches.and_then(|patches| patches.get(&job.path));
    let record = render_file_contents(
        entry,
        job.record_index,
        canonical_patch.as_ref().or(native_patch),
        job.changelist,
        old_bytes,
        new_bytes,
        projection,
    )?;
    Ok(RenderedFile {
        record: Some(record),
        bytes_read,
    })
}

fn render_file_contents(
    entry: &GitDiffEntry,
    record_index: usize,
    rendered_patch: Option<&RenderedPatch>,
    changelist: &str,
    old_bytes: Option<Vec<u8>>,
    new_bytes: Option<Vec<u8>>,
    projection: DiffProjection,
) -> Result<Value, DiffError> {
    let _sample = crate::perf::sample("diff:build-record");
    let path = entry_key(entry);
    let old_path = entry.old_path.as_deref().map(normalize_path);
    let new_path = entry.new_path.as_deref().map(normalize_path);
    let file_type = if old_bytes
        .as_deref()
        .into_iter()
        .chain(new_bytes.as_deref())
        .any(is_binary)
    {
        "binary"
    } else {
        "text"
    };
    let action = action_for(entry);
    let (patch, additions, deletions) = match (projection, rendered_patch) {
        (DiffProjection::Stat, Some(rendered)) => {
            (String::new(), rendered.additions, rendered.deletions)
        }
        (_, Some(rendered)) => (
            rendered.body.clone(),
            rendered.additions,
            rendered.deletions,
        ),
        (_, None) => (String::new(), 0, 0),
    };
    let old_path_value = old_path.as_deref().unwrap_or("/dev/null");
    let new_path_value = new_path.as_deref().unwrap_or("/dev/null");
    match projection {
        DiffProjection::Stat => {
            return Ok(build_compact_file_record(
                CompactFileRecord {
                    path: path.as_str(),
                    action,
                    old_path: old_path_value,
                    new_path: new_path_value,
                    file_type,
                    additions: Some(u64::try_from(additions).unwrap_or_default()),
                    deletions: Some(u64::try_from(deletions).unwrap_or_default()),
                    cl: Some(changelist),
                },
                projection,
                None,
            ));
        }
        DiffProjection::Patch => {
            return Ok(build_compact_file_record(
                CompactFileRecord {
                    path: path.as_str(),
                    action,
                    old_path: old_path_value,
                    new_path: new_path_value,
                    file_type,
                    additions: Some(u64::try_from(additions).unwrap_or_default()),
                    deletions: Some(u64::try_from(deletions).unwrap_or_default()),
                    cl: Some(changelist),
                },
                projection,
                Some(("unified", patch.as_str())),
            ));
        }
        DiffProjection::Full => {}
    }
    let produced_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DiffError::Failed("system clock is before Unix epoch".to_owned()))?
        .as_millis()
        .to_string();
    let depot_spec = path.clone();
    let old_content = old_bytes
        .as_deref()
        .and_then(text_content)
        .map(Value::String)
        .unwrap_or(Value::Null);
    let new_content = new_bytes
        .as_deref()
        .and_then(text_content)
        .map(Value::String)
        .unwrap_or(Value::Null);

    Ok(json!({
        "kind": "file",
        "path": path,
        "action": action,
        "oldPath": old_path_value,
        "newPath": new_path_value,
        "format": "unified",
        "additions": additions,
        "deletions": deletions,
        "diff": patch,
        "type": file_type,
        "ocd": ocd_for(action),
        "depotSpec": depot_spec,
        "baseRev": if action == "add" { 0 } else { 1 },
        "mappedSpec": path,
        "oldContent": old_content,
        "newContent": new_content,
        "source": {
            "kind": "sd-diff",
            "formatVersion": 1,
            "origin": "worktree",
            "producedAt": produced_at,
        },
        "readOnly": true,
        "context": {
            "recordIndex": record_index,
            "pendingCl": changelist,
            "workspacePath": path,
            "depotPath": depot_spec,
            "action": action,
            "type": file_type,
        },
        "cl": changelist,
        "orig": content_reference(old_bytes.as_deref(), old_path_value),
        "changed": content_reference(new_bytes.as_deref(), new_path_value),
    }))
}

fn native_patch_bodies(
    repository: &Repository,
    tree: Option<&git2::Tree<'_>>,
    pathspecs: Option<&[&str]>,
) -> Result<BTreeMap<String, RenderedPatch>, DiffError> {
    let _sample = crate::perf::sample("git:diff-worktree");
    let mut options = DiffOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true);
    if let Some(specs) = pathspecs {
        options.disable_pathspec_match(true);
        for spec in specs {
            options.pathspec(spec);
        }
    }
    let mut phases = crate::perf::Steps::start("git:scan-worktree");
    let diff = repository
        .diff_tree_to_workdir_with_index(tree, Some(&mut options))
        .map_err(|error| DiffError::Failed(format!("could not render worktree diff: {error}")))?;
    phases.next("diff:print-patches");
    let mut patches = BTreeMap::new();
    diff.print(DiffFormat::Patch, |delta, _, line| {
        let Some(path) = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .and_then(|path| path.to_str())
        else {
            return true;
        };
        let patch = patches.entry(normalize_path(path)).or_default();
        append_diff_line(patch, &line);
        true
    })
    .map_err(|error| DiffError::Failed(format!("could not read worktree diff patch: {error}")))?;
    Ok(patches)
}

fn read_worktree_file(repo_root: &Path, path: &str) -> Result<Option<Vec<u8>>, DiffError> {
    let path = repo_root.join(path);
    match fs::read(&path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(DiffError::Failed(format!(
            "could not read worktree file {}: {error}",
            path.display()
        ))),
    }
}

fn content_reference(bytes: Option<&[u8]>, path: &str) -> Value {
    let Some(bytes) = bytes else {
        return Value::Null;
    };
    let encoding = if is_binary(bytes) { "base64" } else { "utf8" };
    let content = if encoding == "utf8" {
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        base64_encode(bytes)
    };
    json!({
        "kind": "inline",
        "content": content,
        "path": path,
        "encoding": encoding,
        "sha256": sha256(bytes),
        "size": bytes.len(),
    })
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        result.push(TABLE[(first >> 2) as usize] as char);
        result.push(TABLE[((first & 0x03) << 4 | second >> 4) as usize] as char);
        result.push(if chunk.len() > 1 {
            TABLE[((second & 0x0f) << 2 | third >> 6) as usize] as char
        } else {
            '='
        });
        result.push(if chunk.len() > 2 {
            TABLE[(third & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    result
}

fn text_content(bytes: &[u8]) -> Option<String> {
    (!is_binary(bytes)).then(|| String::from_utf8(bytes.to_vec()).ok())?
}

fn sha256(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.contains(&0) || std::str::from_utf8(bytes).is_err()
}

fn entry_key(entry: &GitDiffEntry) -> String {
    entry
        .new_path
        .as_deref()
        .or(entry.old_path.as_deref())
        .map(normalize_path)
        .unwrap_or_default()
}

fn is_workspace_path(entry: &GitDiffEntry) -> bool {
    [entry.old_path.as_deref(), entry.new_path.as_deref()]
        .into_iter()
        .flatten()
        .map(normalize_path)
        .any(|path| path == ".sd" || path.starts_with(".sd/"))
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn action_for(entry: &GitDiffEntry) -> &'static str {
    match entry.status {
        git2::Delta::Added | git2::Delta::Untracked => "add",
        git2::Delta::Deleted => "delete",
        git2::Delta::Renamed => "move",
        _ => "edit",
    }
}

fn ocd_for(action: &str) -> &'static str {
    match action {
        "add" => "_c_",
        "delete" => "o__",
        _ => "oc_",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;

    #[test]
    fn diff_filename_containing_hunk_marker_keeps_exact_hunk_and_line_counts() {
        let entry = GitDiffEntry {
            status: git2::Delta::Modified,
            old_path: Some("weird @@ file.txt".to_owned()),
            new_path: Some("weird @@ file.txt".to_owned()),
            old_oid: None,
            new_oid: None,
        };
        let old_bytes = b"old\n".to_vec();
        let new_bytes = b"new\n".to_vec();
        let patch = buffer_patch(&entry, Some(&old_bytes), Some(&new_bytes))
            .required("render buffer patch");
        let record = render_file_contents(
            &entry,
            0,
            Some(&patch),
            "default",
            Some(old_bytes),
            Some(new_bytes),
            DiffProjection::Full,
        )
        .required("render file record");
        assert_eq!(record["additions"], 1);
        assert_eq!(record["deletions"], 1);
        let diff_text = record["diff"].as_str().required("diff string");
        assert!(
            diff_text.starts_with("@@ -1 +1 @@\n"),
            "expected hunk header at start of diff, got: {diff_text:?}"
        );
        assert_eq!(diff_text, "@@ -1 +1 @@\n-old\n+new\n");
    }

    #[test]
    fn scoped_diff_by_path_and_named_changelist_skips_unrelated_dirty_files() {
        let root =
            std::env::temp_dir().join(format!("soda-rs-diff-scoped-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).required("create root");
        let repository = Repository::init(&root).required("init repo");
        let mut config = repository.config().required("open config");
        config
            .set_str("filter.boom.clean", "nonexistent-soda-boom-filter-cmd")
            .required("set boom clean");
        config
            .set_bool("filter.boom.required", true)
            .required("set boom required");
        drop(config);

        std::fs::write(root.join(".gitattributes"), "boom.txt filter=boom\n")
            .required("write gitattributes");
        std::fs::write(root.join("target.txt"), "one\ntwo\n").required("write target");
        std::fs::write(root.join("boom.txt"), "base\n").required("write boom");
        let mut index = repository.index().required("open index");
        for name in [".gitattributes", "target.txt", "boom.txt"] {
            let bytes = std::fs::read(root.join(name)).required("read seed file");
            let blob = repository.blob(&bytes).required("write seed blob");
            let entry = git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100644,
                uid: 0,
                gid: 0,
                file_size: bytes.len() as u32,
                id: blob,
                flags: 0,
                flags_extended: 0,
                path: name.as_bytes().to_vec(),
            };
            index.add(&entry).required("add seed entry");
        }
        let tree_id = index.write_tree().required("write tree");
        index.write().required("write index");
        let tree = repository.find_tree(tree_id).required("find tree");
        let sig = git2::Signature::now("Test", "test@example.invalid").required("sig");
        let head = repository
            .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
            .required("commit");
        drop(tree);
        drop(index);
        drop(repository);

        crate::workspace_init::initialize_workspace(&root, "2026-11-30T00:00:00Z")
            .required("init workspace");
        std::fs::write(root.join("target.txt"), "one\nTWO\n").required("modify target");
        std::fs::write(root.join("boom.txt"), "dirty\n").required("modify boom");

        let paths = crate::workspace_paths::WorkspacePaths::new(root.join(".sd"));
        let discovered = GitRepository::discover(&root).required("discover");
        let worktree = crate::workspace_init::worktree_name(&discovered).required("worktree");
        let (mut pending, _) = crate::sidecar::read_pending(
            &paths.pending_path(&worktree),
            crate::workspace::default_pending_state("2026-11-30T00:00:00Z".to_owned()),
        )
        .required("read pending");
        pending.changelists.insert(
            "small".to_owned(),
            crate::sidecar::PendingChangelist {
                description: "small".to_owned(),
                files: vec![OpenedFile {
                    depot_path: "//depot/target.txt".to_owned(),
                    workspace_path: "target.txt".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: head.to_string(),
                    opened_at: "2026-11-30T00:00:00Z".to_owned(),
                    auto: Some(false),
                    moved_from: None,
                }],
                created_at: "2026-11-30T00:00:00Z".to_owned(),
                updated_at: "2026-11-30T00:00:00Z".to_owned(),
                blocks: None,
            },
        );
        crate::sidecar::write_pending(&paths.pending_path(&worktree), &pending)
            .required("write pending");

        let by_path = run(&["target.txt".to_owned()], &root)
            .required("scoped path diff must skip unrelated boom.txt");
        let path_files: Vec<_> = by_path
            .as_array()
            .required("diff array")
            .iter()
            .filter(|record| record["kind"] == "file")
            .collect();
        assert_eq!(path_files.len(), 1);
        assert_eq!(path_files[0]["path"], "target.txt");

        let by_cl = run(&["-c".to_owned(), "small".to_owned()], &root)
            .required("scoped named CL diff must skip unrelated boom.txt");
        let cl_files: Vec<_> = by_cl
            .as_array()
            .required("cl diff array")
            .iter()
            .filter(|record| record["kind"] == "file")
            .collect();
        assert_eq!(cl_files.len(), 1);
        assert_eq!(cl_files[0]["path"], "target.txt");

        let by_cl_and_path = run(
            &["-c".to_owned(), "small".to_owned(), "target.txt".to_owned()],
            &root,
        )
        .required("scoped named CL + path diff must skip unrelated boom.txt");
        let both_files: Vec<_> = by_cl_and_path
            .as_array()
            .required("cl+path diff array")
            .iter()
            .filter(|record| record["kind"] == "file")
            .collect();
        assert_eq!(both_files.len(), 1);
        assert_eq!(both_files[0]["path"], "target.txt");

        std::fs::remove_dir_all(&root).required("cleanup");
    }
}
