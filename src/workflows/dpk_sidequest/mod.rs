use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
use git2::Repository;
use git2::{DiffOptions, ErrorCode, ObjectType, Oid, Status, StatusOptions};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::checkout_form::{AutoCrlfPolicy, CoreEolPolicy};
use crate::dpk::{
    verify_archive_matches_manifest, write_archive_to_writer, DpkAction, DpkFileType, DpkManifest,
    DpkPayloads, DpkRecord,
};
use crate::dpk_transform::{is_text, DpkOpsError};
use crate::git_engine::GitFileMode;
use crate::path_policy::resolve_filesystem_artifact_path;
use crate::sidequest_registry::{read_profile_sidequests, SidequestEntry};
use crate::workspace::{normalize_workspace_path, normalize_workspace_path_preserving_case};
use crate::workspace_init::{
    readonly_workspace, repo_identity_for_repository, same_repo_identity, WorkspaceContext,
};
use crate::workspace_paths::WorkspacePaths;

type Result<T> = std::result::Result<T, DpkOpsError>;
type RefsMap = BTreeMap<String, String>;
type ControlsMap = BTreeMap<PathBuf, Option<Vec<u8>>>;

#[derive(Debug, Eq, PartialEq)]
struct Image {
    mode: i32,
    bytes: Option<Vec<u8>>,
}

#[derive(Eq, PartialEq)]
struct Capture {
    base: Oid,
    head: Oid,
    origin: Oid,
    refs: BTreeMap<String, String>,
    controls: BTreeMap<PathBuf, Option<Vec<u8>>>,
    config: Vec<(String, Option<String>)>,
    original: BTreeMap<String, Image>,
    final_state: BTreeMap<String, Image>,
}

struct CaptureVerifyState {
    tree_index_candidates: BTreeSet<String>,
    deleted_paths: BTreeSet<String>,
    candidates: BTreeSet<String>,
    checked_parents: BTreeSet<String>,
    executable_paths: BTreeSet<String>,
    has_sparse_or_gitlink: bool,
    dirty_attributes: bool,
    check_worktree_mode: bool,
}

fn failed(error: impl std::fmt::Display) -> DpkOpsError {
    DpkOpsError::Failed(error.to_string())
}

fn invalid(message: impl Into<String>) -> DpkOpsError {
    DpkOpsError::Invalid(message.into())
}

fn canonical(path: &Path) -> Result<PathBuf> {
    fs::canonicalize(path)
        .map_err(|error| failed(format!("could not resolve {}: {error}", path.display())))
}

fn path_key(path: &Path) -> String {
    normalize_workspace_path(&path.to_string_lossy())
}

fn same_path(left: &Path, right: &Path) -> Result<bool> {
    Ok(path_key(&canonical(left)?) == path_key(&canonical(right)?))
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed(format!(
            "could not read {}: {error}",
            path.display()
        ))),
    }
}

fn selected_entry(
    caller: &WorkspaceContext,
    selector: &str,
    profile: &Path,
) -> Result<SidequestEntry> {
    let registry = read_profile_sidequests(profile).map_err(failed)?;
    let identity = repo_identity_for_repository(&caller.repository).map_err(failed)?;
    let entry = if selector == "." {
        let caller_path = path_key(&canonical(&caller.repo_root)?);
        let mut matches = Vec::new();
        for entry in registry
            .sidequests
            .values()
            .filter(|entry| entry.state == "active")
        {
            if !entry
                .repo_identity
                .as_deref()
                .is_some_and(|value| same_repo_identity(value, identity.as_str()))
            {
                continue;
            }
            let registered_path = match fs::canonicalize(&entry.path) {
                Ok(path) => path,
                // A missing entry cannot identify the current live worktree.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(failed(error)),
            };
            if path_key(&registered_path) == caller_path {
                matches.push(entry);
            }
        }
        if matches.len() != 1 {
            return Err(invalid(
                "pack -s . requires one current registered active sidequest",
            ));
        }
        matches[0]
    } else {
        registry
            .sidequests
            .get(selector)
            .ok_or_else(|| invalid(format!("unknown sidequest {selector}")))?
    };
    if entry.state != "active" {
        return Err(invalid(format!("sidequest {} is not active", entry.name)));
    }
    if !entry
        .repo_identity
        .as_deref()
        .is_some_and(|value| same_repo_identity(value, identity.as_str()))
    {
        return Err(invalid(
            "sidequest repository identity is missing or does not match the caller",
        ));
    }
    Ok(entry.clone())
}

pub(crate) fn run(caller_root: &Path, selector: &str, output: &Path) -> Result<Value> {
    run_with_check(caller_root, selector, output, || Ok(()))
}

enum Source<'a> {
    Sidequest(&'a SidequestEntry),
    Branch {
        reference: String,
        head: Oid,
        comparison: String,
        tip: Oid,
    },
}

pub(crate) fn run_unpushed(
    context: &WorkspaceContext,
    caller_root: &Path,
    revision: Option<&str>,
    output: &Path,
    timestamp: &str,
) -> Result<Value> {
    use crate::remote_sync::{resolve_remote_tip_with_context, TipSource};

    let output = output_path(caller_root, output, context)?;
    let streams = WorkspacePaths::new(context.store.workspace_root()).streams_path();
    let stream_state = read_optional(&streams)?;
    let config = read_config_snapshot(context.repository.native_repository())?;
    let reference = crate::stream::submit_target(context, timestamp)
        .map_err(failed)?
        .reference;
    let head = context.repository.head_commit().map_err(failed)?;
    // Inspect once before taking the source lock. Never fetch under the submit lock.
    let (comparison, tip) = if let Some(revision) = revision {
        (
            revision.to_owned(),
            context
                .repository
                .resolve_commitish(revision)
                .map_err(failed)?,
        )
    } else {
        let destination =
            resolve_remote_tip_with_context(context, timestamp, None, TipSource::Push, true)
                .map_err(|error| {
                    invalid(format!(
                        "pack -u: {error}; specify a local comparison with -r <rev>"
                    ))
                })?;
        let tip = destination.tip.ok_or_else(|| {
            invalid("pack -u: destination branch does not exist; use -r <rev> to compare locally")
        })?;
        (
            format!("{}/{}", destination.remote, destination.branch),
            tip,
        )
    };
    let source = Source::Branch {
        reference,
        head,
        comparison,
        tip,
    };
    export(context, caller_root, &output, &source, &streams, || {
        // Reopen to avoid using cached HEAD and binding data from before the network read.
        let current = readonly_workspace(&context.repo_root).map_err(failed)?;
        if current.repository.info().head_name != context.repository.info().head_name
            || read_optional(&streams)? != stream_state
            || read_config_snapshot(current.repository.native_repository())? != config
            || revision
                .is_some_and(|rev| current.repository.resolve_commitish(rev).ok() != Some(tip))
        {
            return Err(invalid(
                "pack -u source changed during capture; rerun the command",
            ));
        }
        Ok(())
    })
}

fn resolve_profile(
    caller: &WorkspaceContext,
    default_profile: impl FnOnce() -> Result<PathBuf>,
) -> Result<PathBuf> {
    match caller.profile_dir.as_ref().map_err(failed)? {
        Some(profile) => Ok(resolve_filesystem_artifact_path(&caller.repo_root, profile)),
        None => default_profile(),
    }
}

fn run_with_check(
    caller_root: &Path,
    selector: &str,
    output: &Path,
    before_publish: impl FnOnce() -> Result<()>,
) -> Result<Value> {
    let caller = readonly_workspace(caller_root).map_err(failed)?;
    let profile = caller_profile(&caller)?;
    let entry = selected_entry(&caller, selector, &profile)?;
    with_registered_child(
        &caller,
        &entry,
        |path| readonly_workspace(path),
        |context| {
            let output = output_path(caller_root, output, context)?;
            export(
                context,
                caller_root,
                &output,
                &Source::Sidequest(&entry),
                &profile.join("sidequests.json"),
                || {
                    before_publish()?;
                    if selected_entry(&caller, selector, &profile)? != entry {
                        return Err(invalid(
                            "sidequest changed during capture; no backup was published",
                        ));
                    }
                    Ok(())
                },
            )
        },
    )
}

fn caller_profile(caller: &WorkspaceContext) -> Result<PathBuf> {
    resolve_profile(caller, || {
        crate::config::platform_home_dir()
            .map(|home| crate::sidequest_registry::profile_dir(&home))
            .map_err(failed)
    })
}

fn with_registered_child<T>(
    caller: &WorkspaceContext,
    entry: &SidequestEntry,
    open: impl Fn(
        &Path,
    )
        -> std::result::Result<WorkspaceContext, crate::workspace_init::WorkspaceInitError>,
    read: impl FnOnce(&WorkspaceContext) -> Result<T>,
) -> Result<T> {
    let owned_context;
    let context = if same_path(&caller.repo_root, Path::new(&entry.path)).unwrap_or(false) {
        caller
    } else {
        owned_context = open(Path::new(&entry.path)).map_err(failed)?;
        &owned_context
    };
    let owned_origin;
    let origin = if same_path(&caller.repo_root, Path::new(&entry.repo_root)).unwrap_or(false) {
        caller
    } else {
        owned_origin = open(Path::new(&entry.repo_root)).map_err(failed)?;
        &owned_origin
    };
    let identity = repo_identity_for_repository(&context.repository).map_err(failed)?;
    let origin_identity = repo_identity_for_repository(&origin.repository).map_err(failed)?;
    let caller_identity = repo_identity_for_repository(&caller.repository).map_err(failed)?;
    if !same_repo_identity(identity.as_str(), origin_identity.as_str())
        || !same_repo_identity(identity.as_str(), caller_identity.as_str())
        || context.worktree != entry.wt_name
        || origin.worktree != entry.origin_wt_name
        || !same_path(Path::new(&entry.path), &context.repo_root)?
        || !same_path(Path::new(&entry.repo_root), &origin.repo_root)?
        || !same_path(
            &context.repository.info().common_git_dir,
            &origin.repository.info().common_git_dir,
        )?
        || !same_path(
            &context.repository.info().common_git_dir,
            &caller.repository.info().common_git_dir,
        )?
    {
        return Err(invalid(
            "sidequest registration does not match the live repository/worktree",
        ));
    }
    let registered = context
        .repository
        .registered_worktree_path(&entry.wt_name)
        .map_err(failed)?
        .ok_or_else(|| invalid("sidequest Git worktree registration is missing"))?;
    if !same_path(&registered, &context.repo_root)? {
        return Err(invalid(
            "sidequest path does not match its Git worktree registration",
        ));
    }
    read(context)
}

mod review;
pub(crate) use review::{review_entries, review_payload, review_source};

fn export(
    context: &WorkspaceContext,
    caller_root: &Path,
    output: &Path,
    source: &Source<'_>,
    control_path: &Path,
    before_publish: impl FnOnce() -> Result<()>,
) -> Result<Value> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(failed)?
        .as_secs();
    let datime = i64::try_from(seconds).map_err(failed)?;
    context
        .store
        .with_submit_lock(&seconds.to_string(), |pending, _| {
            if matches!(source, Source::Branch { .. }) {
                if pending
                    .changelists
                    .values()
                    .flat_map(|cl| &cl.files)
                    .any(|opened| opened.action == crate::workspace::UNTRACK_ACTION)
                {
                    return Err(invalid(
                        "pack -u cannot represent keep-local removals; submit or revert them first",
                    ));
                }
                let paths = WorkspacePaths::new(context.store.workspace_root());
                let conflicts = crate::conflicts::read_carried_conflicts(
                    &paths.conflicts_path(&context.worktree),
                )
                .map_err(failed)?;
                if !conflicts.is_empty() {
                    return Err(invalid(
                        "pack -u cannot export unresolved carried conflicts",
                    ));
                }
            }
            let (first, verify_state) = capture_with_verify_state(context, source, control_path)?;
            let source_kind = match source {
                Source::Sidequest(_) => "sidequest",
                Source::Branch { .. } => "branch",
            };
            let records = records(&first, source_kind)?;
            let paths: Vec<_> = records
                .iter()
                .map(|record| record.mapped_path.clone())
                .collect();
            let (description, reference, comparison, root) = match source {
                Source::Sidequest(entry) => (
                    format!("Net changes of sidequest {}", entry.name),
                    format!("refs/sd/streams/{}", entry.stream),
                    &entry.origin_ref,
                    entry.path.clone(),
                ),
                Source::Branch {
                    reference,
                    comparison,
                    ..
                } => (
                    format!("Net changes of {reference} relative to {comparison}"),
                    reference.clone(),
                    comparison,
                    context.repo_root.to_string_lossy().into_owned(),
                ),
            };
            let mut manifest = DpkManifest::new(
                "soda-native",
                "soda",
                "native",
                datime,
                vec![description],
                records,
            );
            manifest.provenance = BTreeMap::from([
                ("sourceRepoRoot".to_owned(), root),
                ("sourceWorktree".to_owned(), context.worktree.clone()),
                ("sourceHead".to_owned(), first.head.to_string()),
                ("sourceRef".to_owned(), reference),
                ("sourceBase".to_owned(), first.base.to_string()),
                ("sourceOriginRef".to_owned(), comparison.clone()),
                ("sourceOriginHead".to_owned(), first.origin.to_string()),
            ]);
            if let Source::Sidequest(entry) = source {
                manifest
                    .provenance
                    .insert("sourceSidequest".to_owned(), entry.name.clone());
                manifest
                    .provenance
                    .insert("sourceRecordedBase".to_owned(), entry.base_sha.clone());
            }
            publish(output, &manifest, || {
                before_publish()?;
                if !verify_capture_unchanged(context, source, control_path, &first, &verify_state)?
                {
                    return Err(invalid(
                        "source changed during capture; no backup was published",
                    ));
                }
                if output_path(caller_root, output, context)? != output {
                    return Err(invalid("backup output directory changed during capture"));
                }
                Ok(())
            })?;
            let mut result = json!({
                "file": output.to_string_lossy(),
                "fileCount": manifest.records.len(),
                "paths": paths,
                "base": first.base.to_string(),
                "head": first.head.to_string(),
                "readOnly": true,
                "provenance": manifest.provenance
            });
            match source {
                Source::Sidequest(entry) => result["sidequest"] = json!(entry.name),
                Source::Branch { .. } => result["kind"] = json!("unpushed"),
            }
            Ok(Value::Array(vec![result]))
        })
        .map_err(failed)?
}

fn output_path(caller: &Path, output: &Path, context: &WorkspaceContext) -> Result<PathBuf> {
    let requested = resolve_filesystem_artifact_path(caller, output);
    let leaf = requested
        .file_name()
        .ok_or_else(|| invalid("backup output needs a file name"))?;
    let parent = canonical(
        requested
            .parent()
            .ok_or_else(|| invalid("backup output needs a parent directory"))?,
    )?;
    let resolved = parent.join(leaf);
    let mut roots = context
        .repository
        .list_worktrees()
        .map_err(failed)?
        .into_iter()
        .map(|worktree| worktree.path)
        .collect::<Vec<_>>();
    roots.push(context.repository.info().common_git_dir.clone());
    for root in roots {
        let root = path_key(&canonical(&root)?);
        let parent_key = path_key(&parent);
        if parent_key == root || parent_key.starts_with(&format!("{}/", root.trim_end_matches('/')))
        {
            return Err(invalid(
                "backup output must be outside all source worktrees and Git metadata",
            ));
        }
    }
    match fs::symlink_metadata(&resolved) {
        Ok(_) => {
            return Err(invalid(format!(
                "backup output already exists: {}",
                resolved.display()
            )))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(failed(error)),
    }
    Ok(resolved)
}

fn is_gitattributes_path(path: &str) -> bool {
    path.rsplit('/').next() == Some(".gitattributes")
}

fn collect_diff_paths(
    diff: &git2::Diff<'_>,
    candidates: &mut BTreeSet<String>,
    attributes_changed: &mut bool,
) -> Result<()> {
    for delta in diff.deltas() {
        for raw_path in [delta.old_file().path(), delta.new_file().path()]
            .into_iter()
            .flatten()
        {
            let path = raw_path
                .to_str()
                .ok_or_else(|| invalid("non-UTF8 backup path"))?;
            if is_gitattributes_path(path) {
                *attributes_changed = true;
            }
            candidates.insert(path.to_owned());
        }
    }
    Ok(())
}

fn tree_entry_at(tree: &git2::Tree<'_>, path: &str) -> Result<Option<(Oid, i32)>> {
    match tree.get_path(Path::new(path)) {
        Ok(entry) if entry.kind() != Some(ObjectType::Tree) => {
            Ok(Some((entry.id(), entry.filemode())))
        }
        Ok(_) => Ok(None),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(failed(error)),
    }
}

fn commit_image(
    engine: &mut crate::git_engine::CheckoutIndexFormReader,
    path: &str,
    oid: Oid,
    mode: i32,
    autocrlf: AutoCrlfPolicy,
    core_eol: Option<CoreEolPolicy>,
) -> Result<Image> {
    let bytes = match mode {
        0o100644 | 0o100755 => Some(
            engine
                .read_blob_index_worktree_form_with_policies(
                    oid,
                    Path::new(path),
                    autocrlf,
                    core_eol,
                )
                .map_err(failed)?,
        ),
        0o120000 => Some(engine.read_blob(oid).map_err(failed)?),
        0o160000 => Some(oid.to_string().into_bytes()),
        _ => return Err(invalid(format!("unsupported Git tree mode for {path}"))),
    };
    Ok(Image { mode, bytes })
}

fn check_parent_dir(parent: &Path, context_path: &str) -> Result<bool> {
    match fs::symlink_metadata(parent) {
        Ok(metadata) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x400 != 0 {
                    return Err(invalid(format!(
                        "reparse-point parent of {context_path} is unsupported"
                    )));
                }
            }
            if metadata.file_type().is_symlink() {
                return Err(invalid(format!(
                    "symlink parent of {context_path} is unsupported"
                )));
            }
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(failed(error)),
    }
}

fn safe_path_cached(root: &Path, path: &str, checked_parents: &mut BTreeSet<String>) -> Result<()> {
    let relative = Path::new(path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
        || path.split('/').any(|component| {
            component.eq_ignore_ascii_case(".git") || component.eq_ignore_ascii_case(".sd")
        })
    {
        return Err(invalid(format!("unsafe backup path {path}")));
    }
    let mut parent = root.to_path_buf();
    let mut prefix = String::new();
    for component in relative
        .components()
        .take(relative.components().count().saturating_sub(1))
    {
        let part = component.as_os_str();
        parent.push(part);
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(&part.to_string_lossy());
        if checked_parents.contains(&prefix) {
            continue;
        }
        if check_parent_dir(&parent, path)? {
            checked_parents.insert(prefix.clone());
        }
    }
    Ok(())
}

fn resolve_commits(context: &WorkspaceContext, source: &Source<'_>) -> Result<(Oid, Oid, Oid)> {
    let engine = &context.repository;
    let repo = engine.native_repository();
    if repo.state() != git2::RepositoryState::Clean {
        return Err(invalid("source has an unfinished Git operation"));
    }
    let head = engine.head_commit().map_err(failed)?;
    let entry = match source {
        Source::Sidequest(entry) => entry,
        Source::Branch {
            reference,
            head: observed,
            tip,
            ..
        } => {
            if head != *observed || engine.resolve_commitish(reference).map_err(failed)? != head {
                return Err(invalid(
                    "source changed during capture; no backup was published",
                ));
            }
            let bases = repo.merge_bases(*tip, head).map_err(|error| invalid(format!(
                "pack -u: cannot find a common base ({error}); specify a related local revision with -r <rev>"
            )))?;
            if bases.len() != 1 {
                return Err(invalid("pack -u requires one unambiguous merge base"));
            }
            return Ok((bases[0], head, *tip));
        }
    };
    let stream = engine
        .resolve_commitish(&format!("refs/sd/streams/{}", entry.stream))
        .map_err(failed)?;
    if stream != head {
        return Err(invalid(
            "sidequest HEAD does not match its registered stream tip",
        ));
    }
    let recorded = Oid::from_str(&entry.base_sha).map_err(failed)?;
    repo.find_commit(recorded).map_err(failed)?;
    if !entry.origin_ref.starts_with("refs/") {
        return Err(invalid(
            "sidequest origin must be a recorded full reference",
        ));
    }
    let origin = engine
        .resolve_commitish(&entry.origin_ref)
        .map_err(failed)?;
    if !engine.is_ancestor(recorded, head).map_err(failed)?
        || !engine.is_ancestor(recorded, origin).map_err(failed)?
    {
        return Err(invalid(
            "sidequest recorded base is not an ancestor of its source and origin",
        ));
    }
    let bases = repo.merge_bases(origin, head).map_err(failed)?;
    if bases.len() != 1 {
        return Err(invalid(
            "sidequest origin and source must have one unambiguous merge base",
        ));
    }
    Ok((bases[0], head, origin))
}

fn read_config_snapshot(repo: &git2::Repository) -> Result<Vec<(String, Option<String>)>> {
    let config_snapshot = repo
        .config()
        .and_then(|mut config| config.snapshot())
        .map_err(failed)?;
    let mut config = Vec::new();
    let mut values = config_snapshot.entries(None).map_err(failed)?;
    while let Some(value) = values.next() {
        let value = value.map_err(failed)?;
        config.push((
            value.name().map_err(failed)?.to_owned(),
            if value.has_value() {
                Some(value.value().map_err(failed)?.to_owned())
            } else {
                None
            },
        ));
    }
    Ok(config)
}

fn read_refs_and_controls(
    context: &WorkspaceContext,
    control_path: &Path,
) -> Result<(RefsMap, ControlsMap)> {
    let engine = &context.repository;
    let repo = engine.native_repository();
    let mut refs = BTreeMap::new();
    for reference in repo.references().map_err(failed)? {
        let reference = reference.map_err(failed)?;
        let name = reference.name().map_err(failed)?;
        let target = reference
            .target()
            .map(|oid| oid.to_string())
            .or(reference
                .symbolic_target()
                .map_err(failed)?
                .map(str::to_owned))
            .ok_or_else(|| invalid("reference without a target"))?;
        refs.insert(name.to_owned(), target);
    }
    let info = engine.info();
    let mut controls = BTreeMap::new();
    for path in [
        context.store.pending_path(),
        context.store.workspace_root().join("config.json"),
        control_path.to_owned(),
        info.git_dir.join("index"),
        info.git_dir.join("HEAD"),
        info.git_dir.join("config.worktree"),
        info.common_git_dir.join("config"),
        info.common_git_dir.join("info").join("attributes"),
        info.common_git_dir.join("info").join("exclude"),
    ] {
        controls.insert(path.clone(), read_optional(&path)?);
    }
    Ok((refs, controls))
}

fn read_worktree_regular_or_symlink_image(
    context: &WorkspaceContext,
    path: &str,
    mode: GitFileMode,
    indexed_executable: bool,
) -> Result<Option<Image>> {
    match mode {
        GitFileMode::Regular | GitFileMode::Executable => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                let metadata =
                    fs::symlink_metadata(context.repo_root.join(path)).map_err(failed)?;
                if metadata.file_attributes() & 0x400 != 0 {
                    return Err(invalid(format!(
                        "reparse-point file at {path} is unsupported"
                    )));
                }
            }
            let executable = mode == GitFileMode::Executable;
            #[cfg(windows)]
            let executable = executable || indexed_executable;
            #[cfg(not(windows))]
            let _ = indexed_executable;
            Ok(Some(Image {
                mode: if executable { 0o100755 } else { 0o100644 },
                bytes: Some(fs::read(context.repo_root.join(path)).map_err(failed)?),
            }))
        }
        GitFileMode::Symlink => Ok(Some(Image {
            mode: 0o120000,
            bytes: Some(
                fs::read_link(context.repo_root.join(path))
                    .map_err(failed)?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| invalid("non-UTF8 symlink target"))?
                    .into_bytes(),
            ),
        })),
        GitFileMode::Missing => Ok(None),
        GitFileMode::Directory => Err(invalid(format!(
            "file/directory replacement at {path} is unsupported"
        ))),
    }
}

fn capture_with_verify_state(
    context: &WorkspaceContext,
    source: &Source<'_>,
    control_path: &Path,
) -> Result<(Capture, CaptureVerifyState)> {
    let _sample = crate::perf::sample("pack:capture");
    let engine = &context.repository;
    let repo = engine.native_repository();
    let (base, head, origin) = resolve_commits(context, source)?;
    let base_tree = repo
        .find_commit(base)
        .and_then(|commit| commit.tree())
        .map_err(failed)?;
    let head_tree = repo
        .find_commit(head)
        .and_then(|commit| commit.tree())
        .map_err(failed)?;
    let mut index = repo.index().map_err(failed)?;
    // WHY: Reload the index from disk so the second race-check capture observes concurrent staging.
    index.read(true).map_err(failed)?;
    if index.has_conflicts() {
        return Err(invalid("source index contains unresolved conflicts"));
    }
    let mut indexed = BTreeMap::new();
    let mut candidates = BTreeSet::new();
    let mut executable_paths = BTreeSet::new();
    let mut has_sparse_or_gitlink = false;
    for entry in index.iter() {
        let path = String::from_utf8(entry.path).map_err(failed)?;
        let mode = entry.mode as i32;
        if mode == 0o100755 {
            executable_paths.insert(path.clone());
        }
        if entry.flags_extended & 0x4000 != 0 || mode == 0o160000 {
            has_sparse_or_gitlink = true;
        }
        if entry.flags_extended & 0x4000 != 0
            || entry.flags & 0x8000 != 0
            || (mode != 0o100644 && mode != 0o100755)
        {
            candidates.insert(path.clone());
        }
        indexed.insert(path, (entry.id, mode, entry.flags_extended));
    }
    let mut diff_opts = DiffOptions::new();
    diff_opts
        .include_typechange(true)
        .include_typechange_trees(true)
        .disable_pathspec_match(true);
    let mut attributes_changed = false;
    if base != head {
        let base_to_head = repo
            .diff_tree_to_tree(Some(&base_tree), Some(&head_tree), Some(&mut diff_opts))
            .map_err(failed)?;
        collect_diff_paths(&base_to_head, &mut candidates, &mut attributes_changed)?;
    }
    let head_to_index = repo
        .diff_tree_to_index(Some(&head_tree), Some(&index), Some(&mut diff_opts))
        .map_err(failed)?;
    collect_diff_paths(&head_to_index, &mut candidates, &mut attributes_changed)?;
    let tree_index_candidates = candidates.clone();
    // A committed deletion can have an ignored replacement on disk. Only an
    // untracked file reported by status can put that path back in the pack.
    let deleted_paths: BTreeSet<_> = candidates
        .iter()
        .filter(|path| !indexed.contains_key(*path))
        .cloned()
        .collect();
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false);
    let statuses = repo.statuses(Some(&mut options)).map_err(failed)?;
    let mut dirty = BTreeSet::new();
    let mut absent = deleted_paths.clone();
    let mut dirty_attributes = false;
    for status in statuses.iter() {
        let path = status.path().map_err(failed)?;
        if status.status().contains(Status::WT_NEW) {
            absent.remove(path);
        }
        if matches!(source, Source::Branch { .. }) {
            let mut flags = status.status();
            if crate::git_engine::staged_index_issue(flags).is_some() {
                // Conversion can make a file differ from its staged content without an edit.
                let mut normalizer = context.repository.worktree_status_normalizer();
                flags = normalizer
                    .normalize(Path::new(path), flags)
                    .map_err(failed)?;
                normalizer.finish().map_err(failed)?;
            }
            let staged_delete = flags.contains(Status::INDEX_DELETED)
                && context.repo_root.join(path).try_exists().map_err(failed)?;
            if staged_delete
                || flags.intersects(
                    Status::WT_MODIFIED
                        | Status::WT_DELETED
                        | Status::WT_TYPECHANGE
                        | Status::WT_RENAMED,
                )
            {
                if let Some(issue) = crate::git_engine::staged_index_issue(flags) {
                    return Err(invalid(crate::git_engine::staged_index_detail(path, issue)));
                }
            }
        }
        candidates.insert(path.to_owned());
        if is_gitattributes_path(path) && status.status() != Status::CURRENT {
            dirty_attributes = true;
            attributes_changed = true;
        }
        if status
            .status()
            .intersects(Status::WT_MODIFIED | Status::WT_DELETED | Status::WT_TYPECHANGE)
        {
            dirty.insert(path.to_owned());
        }
    }
    let config = read_config_snapshot(repo)?;
    let check_worktree_mode = cfg!(unix)
        && config
            .iter()
            .rev()
            .find(|(key, _)| key.eq_ignore_ascii_case("core.filemode"))
            .and_then(|(_, value)| value.as_deref())
            .is_some_and(|value| value.eq_ignore_ascii_case("false") || value == "0");
    if attributes_changed {
        // WHY: Attribute changes can alter checkout form for files whose blob OID did not change.
        candidates.extend(indexed.keys().cloned());
    } else if check_worktree_mode {
        for (path, &(_, mode, _)) in &indexed {
            if candidates.contains(path) {
                continue;
            }
            let expected = if mode == 0o100755 {
                GitFileMode::Executable
            } else {
                GitFileMode::Regular
            };
            if engine.read_worktree_file_mode(path).map_err(failed)? != expected {
                candidates.insert(path.clone());
            }
        }
    }
    let mut checked_parents = BTreeSet::new();
    for path in indexed.keys() {
        safe_path_cached(&context.repo_root, path, &mut checked_parents)?;
    }
    let (autocrlf, core_eol) = engine.local_checkout_eol_policies().map_err(failed)?;
    let mut base_reader: Option<crate::git_engine::CheckoutIndexFormReader> = None;
    let mut head_reader: Option<crate::git_engine::CheckoutIndexFormReader> = None;
    let mut original = BTreeMap::new();
    let mut final_state = BTreeMap::new();
    for path in &candidates {
        safe_path_cached(&context.repo_root, path, &mut checked_parents)?;
        if let Some((oid, mode)) = tree_entry_at(&base_tree, path)? {
            let reader = match base_reader.as_mut() {
                Some(reader) => reader,
                None => {
                    base_reader = Some(
                        engine
                            .checkout_index_form_reader_at_paths(
                                base,
                                candidates.iter().map(String::as_str),
                            )
                            .map_err(failed)?,
                    );
                    base_reader
                        .as_mut()
                        .ok_or_else(|| failed("missing base checkout form reader"))?
                }
            };
            original.insert(
                path.clone(),
                commit_image(reader, path, oid, mode, autocrlf, core_eol)?,
            );
        }
        if absent.contains(path) {
            continue;
        }
        let mode = engine.read_worktree_file_mode(path).map_err(failed)?;
        let image = match mode {
            GitFileMode::Regular | GitFileMode::Executable | GitFileMode::Symlink => {
                read_worktree_regular_or_symlink_image(
                    context,
                    path,
                    mode,
                    executable_paths.contains(path),
                )?
            }
            GitFileMode::Missing => {
                if let Some(&(oid, mode, flags)) = indexed
                    .get(path)
                    .filter(|entry| entry.2 & 0x4000 != 0 || entry.1 == 0o160000)
                {
                    if dirty_attributes && flags & 0x4000 != 0 {
                        return Err(invalid("cannot capture unmaterialized sparse files with pending attribute changes"));
                    }
                    let reader = if head == base {
                        match base_reader.as_mut() {
                            Some(reader) => reader,
                            None => {
                                base_reader = Some(
                                    engine
                                        .checkout_index_form_reader_at_paths(
                                            base,
                                            candidates.iter().map(String::as_str),
                                        )
                                        .map_err(failed)?,
                                );
                                base_reader
                                    .as_mut()
                                    .ok_or_else(|| failed("missing base checkout form reader"))?
                            }
                        }
                    } else {
                        match head_reader.as_mut() {
                            Some(reader) => reader,
                            None => {
                                head_reader = Some(
                                    engine
                                        .checkout_index_form_reader_at_paths(
                                            head,
                                            candidates.iter().map(String::as_str),
                                        )
                                        .map_err(failed)?,
                                );
                                head_reader
                                    .as_mut()
                                    .ok_or_else(|| failed("missing head checkout form reader"))?
                            }
                        }
                    };
                    Some(commit_image(reader, path, oid, mode, autocrlf, core_eol)?)
                } else {
                    None
                }
            }
            GitFileMode::Directory => {
                if let Some(&(oid, mode, _)) = indexed.get(path).filter(|entry| entry.1 == 0o160000)
                {
                    Some(Image {
                        mode: if dirty.contains(path) { 0o040000 } else { mode },
                        bytes: Some(oid.to_string().into_bytes()),
                    })
                } else {
                    return Err(invalid(format!(
                        "file/directory replacement at {path} is unsupported"
                    )));
                }
            }
        };
        if let Some(image) = image {
            final_state.insert(path.clone(), image);
        }
    }
    // INVARIANT: Unchanged tracked files omitted from original/final_state must still participate
    // in case-collision validation against changed or added paths.
    let mut identities = BTreeSet::new();
    for path in indexed
        .keys()
        .filter(|path| !candidates.contains(*path))
        .chain(original.keys())
        .chain(
            final_state
                .keys()
                .filter(|path| !original.contains_key(*path)),
        )
    {
        if !identities.insert(normalize_workspace_path_preserving_case(path).to_lowercase()) {
            return Err(invalid(format!("case-colliding backup path {path}")));
        }
    }
    let (refs, controls) = read_refs_and_controls(context, control_path)?;
    let capture = Capture {
        base,
        head,
        origin,
        refs,
        controls,
        config,
        original,
        final_state,
    };
    let verify_state = CaptureVerifyState {
        tree_index_candidates,
        deleted_paths,
        candidates,
        checked_parents,
        executable_paths,
        has_sparse_or_gitlink,
        dirty_attributes,
        check_worktree_mode,
    };
    Ok((capture, verify_state))
}

fn verify_capture_unchanged(
    context: &WorkspaceContext,
    source: &Source<'_>,
    control_path: &Path,
    first: &Capture,
    verify_state: &CaptureVerifyState,
) -> Result<bool> {
    let _sample = crate::perf::sample("pack:verify-unchanged");
    let engine = &context.repository;
    let repo = engine.native_repository();
    let (base, head, origin) = resolve_commits(context, source)?;
    if base != first.base || head != first.head || origin != first.origin {
        return Ok(false);
    }
    let (refs, controls) = read_refs_and_controls(context, control_path)?;
    if refs != first.refs || controls != first.controls {
        return Ok(false);
    }
    let config = read_config_snapshot(repo)?;
    if config != first.config {
        return Ok(false);
    }
    let has_external_attributes_file = config
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case("core.attributesfile"));
    if verify_state.check_worktree_mode
        || verify_state.dirty_attributes
        || verify_state.has_sparse_or_gitlink
        || has_external_attributes_file
    {
        return Ok(capture_with_verify_state(context, source, control_path)?.0 == *first);
    }
    // WHY: Commit tips, refs, index bytes, info/attributes, and config match bit-for-bit, so only worktree state can differ.
    for dir in &verify_state.checked_parents {
        check_parent_dir(&context.repo_root.join(dir), dir)?;
    }
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false);
    let statuses = repo.statuses(Some(&mut options)).map_err(failed)?;
    let mut after_candidates = verify_state.tree_index_candidates.clone();
    let mut absent = verify_state.deleted_paths.clone();
    for status in statuses.iter() {
        let path = status.path().map_err(failed)?;
        if status.status().contains(Status::WT_NEW) {
            absent.remove(path);
        }
        if is_gitattributes_path(path) && status.status() != Status::CURRENT {
            return Ok(capture_with_verify_state(context, source, control_path)?.0 == *first);
        }
        after_candidates.insert(path.to_owned());
    }
    if after_candidates != verify_state.candidates {
        return Ok(capture_with_verify_state(context, source, control_path)?.0 == *first);
    }
    let mut after_final = BTreeMap::new();
    for path in &after_candidates {
        if absent.contains(path) {
            continue;
        }
        let mode = engine.read_worktree_file_mode(path).map_err(failed)?;
        if let Some(image) = read_worktree_regular_or_symlink_image(
            context,
            path,
            mode,
            verify_state.executable_paths.contains(path),
        )? {
            after_final.insert(path.clone(), image);
        }
    }
    Ok(after_final == first.final_state)
}

fn records(capture: &Capture, source_kind: &str) -> Result<Vec<DpkRecord>> {
    let paths: BTreeSet<_> = capture
        .original
        .keys()
        .chain(capture.final_state.keys())
        .collect();
    let mut records = Vec::new();
    let mut identities = BTreeSet::new();
    for path in paths {
        let before = capture.original.get(path);
        let after = capture.final_state.get(path);
        if !identities.insert(normalize_workspace_path_preserving_case(path).to_lowercase()) {
            return Err(invalid(format!("case-colliding backup path {path}")));
        }
        if before == after {
            continue;
        }
        if !path.is_ascii()
            || path.contains(':')
            || path.contains('\\')
            || path.contains('\n')
            || path.contains('\r')
        {
            return Err(invalid(format!(
                "DPK cannot represent {source_kind} path {path:?}"
            )));
        }
        if before
            .into_iter()
            .chain(after)
            .any(|image| image.mode != 0o100644)
        {
            return Err(invalid(format!(
                "DPK cannot transfer mode or special-file changes at {path}"
            )));
        }
        let original = before.and_then(|image| image.bytes.as_deref());
        let changed = after.and_then(|image| image.bytes.as_deref());
        if let (Some(before), Some(after)) = (original, changed) {
            if is_text(before) != is_text(after) {
                return Err(invalid(format!(
                    "DPK cannot transfer a text/binary type change at {path}"
                )));
            }
        }
        let file_type = if original.or(changed).is_some_and(is_text) {
            DpkFileType::Text
        } else {
            DpkFileType::Binary
        };
        let action = match (before, after) {
            (None, Some(_)) => DpkAction::Add,
            (Some(_), None) => DpkAction::Delete,
            (Some(_), Some(_)) => DpkAction::Edit,
            (None, None) => unreachable!("candidate path has an endpoint"),
        };
        let orig = if action == DpkAction::Delete && file_type == DpkFileType::Binary {
            None
        } else {
            original.map(<[u8]>::to_vec)
        };
        records.push(DpkRecord::new(
            u32::try_from(records.len()).map_err(failed)?,
            action,
            file_type,
            format!("//depot/{path}"),
            u32::from(before.is_some()),
            path.clone(),
            DpkPayloads::new(orig, changed.map(<[u8]>::to_vec), None),
        ));
    }
    Ok(records)
}

fn publish(
    output: &Path,
    manifest: &DpkManifest,
    check: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let temporary = output.with_file_name(format!(".soda-pack-{}.tmp", Uuid::new_v4()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(failed)?;
    let result = (|| {
        let mut buffered =
            write_archive_to_writer(std::io::BufWriter::new(file), manifest).map_err(failed)?;
        buffered.flush().map_err(failed)?;
        let file = buffered.into_inner().map_err(failed)?;
        file.sync_all().map_err(failed)?;
        drop(file);
        if !verify_archive_matches_manifest(&temporary, manifest).map_err(failed)? {
            return Err(invalid(
                "DPK verification did not preserve its manifest and payloads",
            ));
        }

        check()?;
        fs::hard_link(&temporary, output).map_err(|error| {
            failed(format!(
                "could not publish backup atomically without overwriting {}: {error}",
                output.display()
            ))
        })?;
        Ok(())
    })();
    let cleanup = fs::remove_file(&temporary);
    match (result, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(error)) => Err(failed(format!(
            "backup published at {}; temporary cleanup failed: {error}",
            output.display()
        ))),
        (Err(error), Err(cleanup)) => Err(failed(format!(
            "{error}; temporary cleanup failed: {cleanup}"
        ))),
    }
}

#[cfg(test)]
mod tests;
