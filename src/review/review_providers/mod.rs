use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use git2::{Delta, ObjectType, Oid};
use serde_json::{json, Map, Value};

use crate::conflicts::read_carried_conflicts;
use crate::diff::chunk_record;
use crate::dpk_diff;
use crate::git_engine::{
    rel_repo_path, ChangeKind, GitDiffEntry, GitRepository, GitRepositoryError,
};
use crate::resolution_cache::decode_base64;
use crate::review_conflict_chunks::{chunks_of, ConflictChunk};
use crate::review_records::VdiffRecord;
use crate::review_source::{ResolvedReviewSource, ReviewSourceKind};
use crate::sidecar::{self, OpenedFile, PendingState};
use crate::sidequest_registry;
use crate::workspace::{
    classify_workspace_file, default_pending_state, normalize_workspace_path,
    normalize_workspace_path_preserving_case, DEFAULT_CHANGELIST,
};
use crate::workspace_ops::chunks_for_file;
use crate::workspace_paths::WorkspacePaths;

fn record(value: VdiffRecord) -> VdiffRecord {
    value
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReviewDiffOptions {
    pub c: Option<String>,
    pub stream: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewProviderOptions {
    pub repo_root: PathBuf,
    pub home_dir: PathBuf,
    pub workspace_dir: PathBuf,
    pub wt_name: String,
    pub active_diff_options: ReviewDiffOptions,
    pub resolved_source: Option<ResolvedReviewSource>,
    pub committed_preview_mode: bool,
    pub ellipsis_alias: bool,
    pub history_depth: usize,
}

impl ReviewProviderOptions {
    pub fn for_repository(
        repo_root: impl Into<PathBuf>,
        home_dir: impl Into<PathBuf>,
        wt_name: impl Into<String>,
    ) -> Self {
        let repo_root = repo_root.into();
        Self {
            workspace_dir: repo_root.join(".sd"),
            home_dir: home_dir.into(),
            repo_root,
            wt_name: wt_name.into(),
            active_diff_options: ReviewDiffOptions::default(),
            resolved_source: None,
            committed_preview_mode: false,
            ellipsis_alias: false,
            history_depth: 25,
        }
    }
}

#[derive(Debug)]
pub enum ReviewProviderError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for ReviewProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ReviewProviderError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VdiffSource {
    pub id: String,
    pub label: String,
    pub date: Option<String>,
    pub user: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlameRecord {
    pub line: usize,
    pub sha: String,
    pub author: String,
    pub email: String,
    pub date: String,
    pub summary: String,
}

#[derive(Clone, Debug)]
pub struct ReviewProviders {
    options: ReviewProviderOptions,
}

struct DiffEntriesOptions<'a> {
    revision: Option<Oid>,
    requested_path: Option<&'a str>,
    changelist: Option<&'a str>,
    read_only: bool,
    manifest_only: bool,
}

pub fn create_review_providers(options: ReviewProviderOptions) -> ReviewProviders {
    ReviewProviders { options }
}

pub fn create_vdiff_providers(options: ReviewProviderOptions) -> ReviewProviders {
    create_review_providers(options)
}

impl ReviewProviders {
    pub fn repo_root(&self) -> &Path {
        &self.options.repo_root
    }

    pub fn workspace_dir(&self) -> &Path {
        &self.options.workspace_dir
    }

    pub fn pending_path(&self) -> PathBuf {
        WorkspacePaths::new(&self.options.workspace_dir).pending_path(&self.options.wt_name)
    }

    pub fn git_dirs(&self) -> Result<(PathBuf, PathBuf), ReviewProviderError> {
        let repository = self.repository()?;
        let info = repository.info();
        Ok((info.git_dir.clone(), info.common_git_dir.clone()))
    }

    pub fn get_bundle(&self) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let repository = self.repository()?;
        self.get_bundle_with_repository(&repository)
    }

    pub(crate) fn get_bundle_with_repository(
        &self,
        repository: &GitRepository,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let mut records = if self.source_is_dpk() {
            self.dpk_records()?
        } else {
            self.source_records_with_repository(repository, None, false)?
        };
        records.extend(self.merge_records_with_repository(repository, None)?);
        self.decorate_records_with_repository(repository, records)
    }

    pub fn get_manifest(&self) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let repository = self.repository()?;
        self.get_manifest_with_repository(&repository)
    }

    pub(crate) fn get_manifest_with_repository(
        &self,
        repository: &GitRepository,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        if self.options.committed_preview_mode {
            return self.get_bundle_with_repository(repository);
        }
        if self.options.active_diff_options.stream.is_some()
            || matches!(
                self.options
                    .resolved_source
                    .as_ref()
                    .map(|source| &source.kind),
                Some(ReviewSourceKind::Stream)
            )
        {
            let mut records = self.source_records_with_repository(repository, None, true)?;
            records.retain(|record| {
                record.get("kind") == Some(&Value::String("meta".to_owned()))
                    || record.get("kind") == Some(&Value::String("file".to_owned()))
            });
            return self.decorate_records_with_repository(repository, records);
        }

        let pending = self.read_pending_with_repository(repository)?;
        let head = repository
            .head_commit()
            .map(|oid| oid.to_string())
            .unwrap_or_default();
        let mut meta = Map::new();
        meta.insert("kind".to_owned(), Value::String("meta".to_owned()));
        meta.insert("head".to_owned(), Value::String(head));
        let mut records = vec![record(meta)];
        records.extend(manifest_file_records(&pending, &self.options.repo_root));
        records.extend(self.merge_records_with_repository(repository, Some(&pending))?);
        self.decorate_records_with_repository(repository, records)
    }

    pub fn get_file(
        &self,
        file_path: &str,
        changelist: &str,
    ) -> Result<Option<Vec<VdiffRecord>>, ReviewProviderError> {
        if self.options.committed_preview_mode {
            return Ok(None);
        }
        let requested_path = self.repository_relative(file_path)?;
        let records = if changelist.is_empty() || self.options.active_diff_options.stream.is_some()
        {
            self.source_records(Some(&requested_path), false)?
        } else {
            let mut selected = self.clone();
            selected.options.active_diff_options.c = Some(changelist.to_owned());
            selected.source_records(Some(&requested_path), false)?
        };
        let file = records.into_iter().find(|record| {
            record.get("kind") == Some(&Value::String("file".to_owned()))
                && record
                    .get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|path| same_review_path(path, &requested_path))
                && (changelist.is_empty()
                    || record
                        .get("cl")
                        .and_then(Value::as_str)
                        .is_none_or(|cl| cl == changelist))
        });
        let Some(file) = file else {
            return Ok(Some(Vec::new()));
        };
        Ok(Some(self.decorate_records(vec![file])?))
    }

    pub fn get_blame(
        &self,
        file_path: &str,
        changelist: &str,
        side: &str,
    ) -> Result<Option<Vec<BlameRecord>>, ReviewProviderError> {
        if self.options.committed_preview_mode {
            return Ok(None);
        }
        let files = self.get_file(file_path, changelist)?;
        let requested_path = self.repository_relative(file_path)?;
        let record = files
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|record| {
                record.get("kind") == Some(&Value::String("file".to_owned()))
                    && record
                        .get("path")
                        .and_then(Value::as_str)
                        .is_some_and(|path| path == requested_path)
            })
            .ok_or_else(|| {
                ReviewProviderError::Failed(format!(
                    "vdiff blame is unavailable for {file_path} in {changelist}"
                ))
            })?;
        let content = select_blame_content(record, side).ok_or_else(|| {
            ReviewProviderError::Failed(format!(
                "vdiff blame is unsupported for {side} side of {file_path}"
            ))
        })?;
        let repository = self.repository()?;
        let revision = self.blame_revision(&repository, changelist)?;
        let entries = repository
            .blame_buffer(Path::new(&requested_path), revision, content.as_bytes())
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        Ok(Some(
            entries
                .into_iter()
                .map(|entry| BlameRecord {
                    line: entry.line,
                    sha: entry.commit.to_string(),
                    author: entry.author.name,
                    email: entry.author.email,
                    date: iso_date(entry.author.timestamp_seconds),
                    summary: entry.summary,
                })
                .collect(),
        ))
    }

    pub fn get_sources(&self) -> Result<Option<Vec<VdiffSource>>, ReviewProviderError> {
        if !self.options.ellipsis_alias {
            return Ok(None);
        }
        let repository = self.repository()?;
        self.get_sources_with_repository(&repository)
    }

    pub(crate) fn get_sources_with_repository(
        &self,
        repository: &GitRepository,
    ) -> Result<Option<Vec<VdiffSource>>, ReviewProviderError> {
        if !self.options.ellipsis_alias {
            return Ok(None);
        }
        let commits = match repository.list_commits(None, self.options.history_depth) {
            Ok(commits) => commits,
            Err(GitRepositoryError::Reference(details)) if details.code == "UnbornHead" => {
                return Ok(Some(Vec::new()));
            }
            Err(error) => return Err(ReviewProviderError::Failed(error.to_string())),
        };
        Ok(Some(
            commits
                .into_iter()
                .map(|commit| VdiffSource {
                    id: commit.oid.to_string(),
                    label: commit.summary,
                    date: Some(iso_date(commit.author.timestamp_seconds)),
                    user: Some(commit.author.name),
                })
                .collect(),
        ))
    }

    pub fn native_blame(
        &self,
        path: &str,
        changelist: &str,
        history_oid: Option<&str>,
        old: bool,
        content: &str,
    ) -> Result<Vec<BlameRecord>, ReviewProviderError> {
        if self.source_is_dpk() {
            return Err(ReviewProviderError::Invalid(
                "soda: offline DPK has no repository attribution.".to_owned(),
            ));
        }
        if content.is_empty() {
            return Ok(Vec::new());
        }
        let repository = self.repository()?;
        let failure = |error: GitRepositoryError| ReviewProviderError::Failed(error.to_string());
        let mut revision = match history_oid {
            Some(oid) => Some(repository.resolve_commitish(oid).map_err(failure)?),
            None => self.blame_revision(&repository, changelist)?,
        };
        if self.options.active_diff_options.stream.is_some() {
            let stream = self.stream_name()?;
            let tip = if stream == "default" {
                repository.head_commit().map_err(failure)?
            } else {
                repository
                    .resolve_commitish(&stream)
                    .or_else(|_| repository.resolve_commitish(&format!("refs/sd/streams/{stream}")))
                    .or_else(|_| repository.resolve_commitish(&format!("refs/heads/{stream}")))
                    .map_err(failure)?
            };
            revision = if old {
                self.stream_base(&repository, &stream, tip)?
            } else {
                Some(tip)
            };
        } else if old {
            if let Some(commit) = revision {
                revision = repository
                    .commit_parents(commit)
                    .map_err(failure)?
                    .first()
                    .copied();
                if revision.is_none() {
                    return Err(ReviewProviderError::Invalid(
                        "soda: root commit has no old-side attribution.".to_owned(),
                    ));
                }
            }
        }
        let path = self.repository_relative(path)?;
        if old && revision.is_none() && self.options.active_diff_options.stream.is_none() {
            let head = repository.head_commit().map_err(failure)?;
            let base = repository
                .lookup_blob_at(head, Path::new(&path))
                .map_err(failure)?
                .map(|oid| repository.read_blob(oid).map_err(failure))
                .transpose()?;
            if base.as_deref() != Some(content.as_bytes()) {
                return Err(ReviewProviderError::Invalid(
                    "soda: opened base attribution is unavailable because its committed provenance does not match HEAD.".to_owned(),
                ));
            }
            revision = Some(head);
        }
        repository
            .blame_buffer(Path::new(&path), revision, content.as_bytes())
            .map_err(failure)
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|entry| BlameRecord {
                        line: entry.line,
                        sha: entry.commit.to_string(),
                        author: entry.author.name,
                        email: entry.author.email,
                        date: iso_date(entry.author.timestamp_seconds),
                        summary: entry.summary,
                    })
                    .collect()
            })
    }

    pub fn get_source(&self, id: &str) -> Result<Option<Vec<VdiffRecord>>, ReviewProviderError> {
        if !self.options.ellipsis_alias {
            return Ok(None);
        }
        let repository = self.repository()?;
        repository
            .resolve_commitish(id)
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        let mut options = self.clone();
        options.options.active_diff_options = ReviewDiffOptions {
            c: Some(id.to_owned()),
            stream: None,
        };
        options.options.resolved_source = Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Commit,
            id: id.to_owned(),
            stream: None,
            c: Some(id.to_owned()),
            dpk_path: None,
        });
        options
            .source_records(None, false)
            .and_then(|records| options.decorate_records(records))
            .map(Some)
    }

    pub fn native_history_records(
        &self,
        oid: &str,
        requested_path: Option<&str>,
        manifest_only: bool,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        if !self.options.ellipsis_alias {
            return Err(ReviewProviderError::Invalid(
                "soda: native history source requires a history working set.".to_owned(),
            ));
        }
        let sources = self.get_sources()?.unwrap_or_default();
        if !sources.iter().any(|source| source.id == oid) {
            return Err(ReviewProviderError::Invalid(format!(
                "soda: native vdiff has no advertised history source '{oid}'."
            )));
        }
        self.native_history_load(oid, requested_path, manifest_only)
    }

    pub fn native_history_load(
        &self,
        oid: &str,
        requested_path: Option<&str>,
        manifest_only: bool,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let commit = Oid::from_str(oid).map_err(|error| {
            ReviewProviderError::Invalid(format!(
                "soda: native vdiff history source '{oid}' is not a full oid: {error}"
            ))
        })?;
        let repository = self.repository()?;
        let records = self.commit_records(&repository, commit, requested_path, manifest_only)?;
        self.decorate_records(records)
    }

    fn source_records(
        &self,
        requested_path: Option<&str>,
        manifest_only: bool,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        if let Some(source) = &self.options.resolved_source {
            if source.kind == ReviewSourceKind::Dpk {
                return self.dpk_records();
            }
        }
        let repository = self.repository()?;
        self.source_records_with_repository(&repository, requested_path, manifest_only)
    }

    fn source_records_with_repository(
        &self,
        repository: &GitRepository,
        requested_path: Option<&str>,
        manifest_only: bool,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        if let Some(source) = &self.options.resolved_source {
            if source.kind == ReviewSourceKind::Dpk {
                return self.dpk_records();
            }
        }
        if self.options.active_diff_options.stream.is_some()
            || matches!(
                self.options
                    .resolved_source
                    .as_ref()
                    .map(|source| &source.kind),
                Some(ReviewSourceKind::Stream)
            )
        {
            return self.stream_records_with_repository(repository, requested_path, manifest_only);
        }

        let source = self.options.resolved_source.as_ref();
        let selected_cl = self.options.active_diff_options.c.as_deref().or_else(|| {
            source.and_then(|source| match source.kind {
                ReviewSourceKind::Changelist => Some(source.id.as_str()),
                _ => source.c.as_deref(),
            })
        });

        if let Some(cl) = selected_cl {
            let source_is_selected_changelist = source.is_some_and(|source| {
                source.kind == ReviewSourceKind::Changelist && source.id == cl
            });
            // WHY: Auto-discovered files only populate default, so named CLs and commits can read raw pending.json.
            let pending = if cl == DEFAULT_CHANGELIST {
                self.read_pending_with_repository(repository)?
            } else {
                self.read_pending_raw()?
            };
            if source_is_selected_changelist || pending.changelists.contains_key(cl) {
                let mut records = pending_records(
                    repository,
                    &pending,
                    cl,
                    requested_path,
                    &self.options.repo_root,
                    manifest_only,
                )?;
                if manifest_only {
                    records.retain(|record| {
                        record.get("kind") == Some(&Value::String("file".to_owned()))
                    });
                } else {
                    records = with_meta(records, repository.head_commit().ok());
                }
                return Ok(records);
            }
            let commit = repository
                .resolve_commitish(cl)
                .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
            return self.commit_records(repository, commit, requested_path, manifest_only);
        }

        let entries = repository
            .diff_commit_to_worktree(
                repository
                    .head_commit()
                    .map_err(|error| ReviewProviderError::Failed(error.to_string()))?,
            )
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        let records = self.diff_entries(
            repository,
            &entries,
            DiffEntriesOptions {
                revision: None,
                requested_path,
                changelist: Some(DEFAULT_CHANGELIST),
                read_only: false,
                manifest_only,
            },
        )?;
        if source.is_none() && !manifest_only {
            let pending = self.read_pending_raw()?;
            let mut expanded = Vec::with_capacity(records.len());
            for file_record in records {
                let chunk_path = (file_record.get("kind")
                    == Some(&Value::String("file".to_owned()))
                    && file_record.get("action") == Some(&Value::String("edit".to_owned()))
                    && file_record.get("type") == Some(&Value::String("text".to_owned())))
                .then(|| {
                    file_record
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .flatten();
                expanded.push(file_record);
                let Some(path) = chunk_path else {
                    continue;
                };
                let head_bytes = repository
                    .read_head_worktree_form(Path::new(&path))
                    .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
                let work_bytes = repository
                    .read_worktree_bytes(Path::new(&path))
                    .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
                let (Some(head_bytes), Some(work_bytes)) = (head_bytes, work_bytes) else {
                    continue;
                };
                let depot_path = pending
                    .changelists
                    .values()
                    .flat_map(|changelist| changelist.files.iter())
                    .find(|file| repo_relative_opened_path(file, &self.options.repo_root) == path)
                    .map(|file| file.depot_path.clone())
                    .unwrap_or_else(|| format!("//depot/{path}"));
                for view in chunks_for_file(
                    &pending,
                    &depot_path,
                    &head_bytes,
                    &work_bytes,
                    DEFAULT_CHANGELIST,
                ) {
                    expanded.push(record(
                        chunk_record(&path, &view)
                            .as_object()
                            .cloned()
                            .unwrap_or_default(),
                    ));
                }
            }
            Ok(expanded)
        } else {
            Ok(records)
        }
    }

    fn commit_records(
        &self,
        repository: &GitRepository,
        commit: Oid,
        requested_path: Option<&str>,
        manifest_only: bool,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let entries = repository
            .diff_commit_from_first_parent(commit)
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        let changelist = commit.to_string();
        self.diff_entries(
            repository,
            &entries,
            DiffEntriesOptions {
                revision: Some(commit),
                requested_path,
                changelist: Some(&changelist),
                read_only: true,
                manifest_only,
            },
        )
    }

    fn stream_records_with_repository(
        &self,
        repository: &GitRepository,
        requested_path: Option<&str>,
        manifest_only: bool,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let stream_name = self.stream_name()?;
        let head = repository
            .head_commit()
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        let tip = if stream_name == "default" {
            head
        } else {
            repository
                .resolve_commitish(&stream_name)
                .or_else(|_| {
                    repository.resolve_commitish(&format!("refs/sd/streams/{stream_name}"))
                })
                .or_else(|_| repository.resolve_commitish(&format!("refs/heads/{stream_name}")))
                .unwrap_or(head)
        };
        let default_tip = Some(head);
        let base = self.stream_base(repository, &stream_name, tip)?;
        let entries = match base {
            Some(base) if base == tip => Vec::new(),
            Some(base) => repository
                .diff_commits(base, tip)
                .map_err(|error| ReviewProviderError::Failed(error.to_string()))?,
            None => repository
                .list_tree(tip)
                .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
                .into_iter()
                .filter(|entry| entry.kind == Some(ObjectType::Blob))
                .map(|entry| GitDiffEntry {
                    status: Delta::Added,
                    old_path: None,
                    new_path: Some(entry.path),
                    old_oid: None,
                    new_oid: Some(entry.oid),
                })
                .collect(),
        };
        let records = self.diff_entries(
            repository,
            &entries,
            DiffEntriesOptions {
                revision: Some(tip),
                requested_path,
                changelist: Some(DEFAULT_CHANGELIST),
                read_only: true,
                manifest_only,
            },
        )?;
        if self.should_overlay_pending(repository, &stream_name, tip, default_tip)? {
            self.overlay_pending_stream_records(
                repository,
                records,
                base,
                requested_path,
                manifest_only,
            )
        } else {
            Ok(records)
        }
    }

    fn diff_entries(
        &self,
        repository: &GitRepository,
        entries: &[GitDiffEntry],
        options: DiffEntriesOptions<'_>,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let DiffEntriesOptions {
            revision,
            requested_path,
            changelist,
            read_only,
            manifest_only,
        } = options;
        let mut records = Vec::new();
        for entry in entries {
            let path = entry
                .new_path
                .as_deref()
                .or(entry.old_path.as_deref())
                .unwrap_or_default();
            if requested_path.is_some_and(|requested| requested != path) {
                continue;
            }
            if is_workspace_path(path) {
                continue;
            }
            if manifest_only {
                records.push(record(
                    json!({
                        "kind": "file",
                        "path": path,
                        "action": action_for(entry),
                        "cl": changelist,
                        "type": "unknown",
                        "readOnly": read_only,
                    })
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
                ));
                continue;
            }
            let old_bytes = match (revision, entry.old_path.as_deref()) {
                (Some(_), Some(path)) => {
                    let oid = entry.old_oid.ok_or_else(|| {
                        ReviewProviderError::Failed(format!(
                            "committed delta has no old blob for {path}"
                        ))
                    })?;
                    Some(
                        repository
                            .read_blob(oid)
                            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?,
                    )
                }
                (None, Some(path)) => match entry.old_oid {
                    Some(oid) => match repository.read_blob(oid) {
                        Ok(bytes) => Some(bytes),
                        Err(_) => repository
                            .read_blob_at_head(path)
                            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?,
                    },
                    None => repository
                        .read_blob_at_head(path)
                        .map_err(|error| ReviewProviderError::Failed(error.to_string()))?,
                },
                _ => None,
            };
            let new_bytes = match (revision, entry.new_path.as_deref()) {
                (Some(revision), Some(path)) => match entry.new_oid {
                    // WHY: Committed deltas carry the target blob OID, avoiding per-file tree lookups.
                    Some(oid) => match repository.read_blob(oid) {
                        Ok(bytes) => Some(bytes),
                        Err(_) => repository
                            .read_blobs_at_batch(revision, &[PathBuf::from(path)])
                            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
                            .remove(Path::new(path))
                            .flatten(),
                    },
                    None => repository
                        .read_blobs_at_batch(revision, &[PathBuf::from(path)])
                        .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
                        .remove(Path::new(path))
                        .flatten(),
                },
                (None, Some(path)) => repository
                    .read_worktree_bytes(path)
                    .map_err(|error| ReviewProviderError::Failed(error.to_string()))?,
                _ => None,
            };
            let file = render_file_record(path, entry, old_bytes, new_bytes, changelist, read_only);
            records.push(file);
        }
        let head = revision.or_else(|| repository.head_commit().ok());
        let mut records = if manifest_only {
            records
        } else {
            with_meta(records, head)
        };
        sort_records(&mut records);
        Ok(records)
    }

    fn dpk_records(&self) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let path = self
            .options
            .resolved_source
            .as_ref()
            .and_then(|source| source.dpk_path.as_deref())
            .ok_or_else(|| ReviewProviderError::Invalid("DPK source path is missing".to_owned()))?;
        let value = dpk_diff::render(Path::new(path), &self.options.repo_root)
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        let Value::Array(records) = value else {
            return Err(ReviewProviderError::Failed(
                "DPK renderer returned a non-array result".to_owned(),
            ));
        };
        Ok(records
            .into_iter()
            .filter_map(|value| match value {
                Value::Object(record) => Some(record),
                _ => None,
            })
            .collect())
    }

    fn merge_records_with_repository(
        &self,
        repository: &GitRepository,
        existing_pending: Option<&PendingState>,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let paths = WorkspacePaths::new(&self.options.workspace_dir);
        let conflicts_path = paths.conflicts_path(&self.options.wt_name);
        let conflicts = read_carried_conflicts(&conflicts_path)
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        if conflicts.is_empty() {
            return Ok(Vec::new());
        }
        let owned_pending = match existing_pending {
            Some(_) => None,
            None => Some(self.read_pending_with_repository(repository)?),
        };
        let pending = existing_pending
            .or(owned_pending.as_ref())
            .ok_or_else(|| ReviewProviderError::Failed("pending state is missing".to_owned()))?;
        let mut records = Vec::new();
        for conflict in conflicts {
            let owners = conflict_owners(pending, &conflict.path);
            let result = repository
                .read_worktree_bytes(&conflict.path)
                .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
                .and_then(|bytes| String::from_utf8(bytes).ok());
            let current_ref = conflict.current_ref.as_ref().map(|side| side.r#ref.clone());
            let current_name = conflict.current_ref.as_ref().map(|side| side.name.clone());
            let other_ref = conflict.other_ref.as_ref().map(|side| side.r#ref.clone());
            let other_name = conflict.other_ref.as_ref().map(|side| side.name.clone());
            let base_bytes = decode_conflict_side(conflict.base.as_deref())?;
            let current_bytes = decode_conflict_side(conflict.ours.as_deref())?;
            let other_bytes = decode_conflict_side(conflict.theirs.as_deref())?;
            let chunks = chunks_of(
                base_bytes.as_deref(),
                current_bytes.as_deref(),
                other_bytes.as_deref(),
            )
            .map_err(ReviewProviderError::Failed)?;
            let conflict_chunks = chunks
                .chunks
                .iter()
                .filter(|chunk| matches!(chunk, ConflictChunk::Conflict { .. }))
                .collect::<Vec<_>>();
            let unresolved = conflict_chunks
                .iter()
                .filter(|chunk| match chunk {
                    ConflictChunk::Conflict { id, .. } => !conflict
                        .decisions
                        .as_ref()
                        .is_some_and(|decisions| decisions.contains_key(id)),
                    ConflictChunk::Stable { .. } => false,
                })
                .count();
            records.push(record(
                json!({
                    "kind": "merge",
                    "path": conflict.path,
                    "cl": owners,
                    "currentRef": current_ref,
                    "currentName": current_name,
                    "otherRef": other_ref,
                    "otherName": other_name,
                    "base": side_text(base_bytes.as_deref()),
                    "current": side_text(current_bytes.as_deref()),
                    "other": side_text(other_bytes.as_deref()),
                    "result": result,
                    "total": conflict_chunks.len(),
                    "unresolved": unresolved,
                })
                .as_object()
                .cloned()
                .unwrap_or_default(),
            ));
            for (ordinal, chunk) in conflict_chunks.into_iter().enumerate() {
                let ConflictChunk::Conflict {
                    id,
                    base,
                    ours,
                    theirs,
                } = chunk
                else {
                    continue;
                };
                let decision = conflict
                    .decisions
                    .as_ref()
                    .and_then(|decisions| decisions.get(id));
                let accepted = match decision.map(|decision| decision.r#ref.as_str()) {
                    Some("base") => Some("base".to_owned()),
                    Some("ours") => conflict.current_ref.as_ref().map(|side| side.r#ref.clone()),
                    Some("theirs") => conflict.other_ref.as_ref().map(|side| side.r#ref.clone()),
                    Some(other) => {
                        return Err(ReviewProviderError::Invalid(format!(
                            "invalid conflict chunk decision ref {other:?} for {}",
                            conflict.path
                        )))
                    }
                    None => None,
                };
                records.push(record(
                    json!({
                        "kind": "mergeChunk",
                        "path": conflict.path,
                        "chunk": id,
                        "ordinal": ordinal,
                        "currentRef": conflict.current_ref.as_ref().map(|side| side.r#ref.clone()),
                        "currentName": conflict.current_ref.as_ref().map(|side| side.name.clone()),
                        "otherRef": conflict.other_ref.as_ref().map(|side| side.r#ref.clone()),
                        "otherName": conflict.other_ref.as_ref().map(|side| side.name.clone()),
                        "base": side_text(base.as_deref()),
                        "current": side_text(ours.as_deref()),
                        "other": side_text(theirs.as_deref()),
                        "status": if decision.is_some() { "resolved" } else { "unresolved" },
                        "accepted": accepted,
                    })
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
                ));
            }
        }
        Ok(records)
    }

    fn decorate_records(
        &self,
        records: Vec<VdiffRecord>,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let repository = self.repository()?;
        self.decorate_records_with_repository(&repository, records)
    }

    fn decorate_records_with_repository(
        &self,
        repository: &GitRepository,
        mut records: Vec<VdiffRecord>,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        enrich_meta(&mut records, repository, &self.options)?;
        if let Some(source) = &self.options.resolved_source {
            apply_source_meta(&mut records, source);
        }
        sort_records(&mut records);
        Ok(records)
    }

    fn repository(&self) -> Result<GitRepository, ReviewProviderError> {
        GitRepository::discover(&self.options.repo_root)
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))
    }

    fn read_pending_raw(&self) -> Result<PendingState, ReviewProviderError> {
        let paths = WorkspacePaths::new(&self.options.workspace_dir);
        let (pending, _) = sidecar::read_pending(
            &paths.pending_path(&self.options.wt_name),
            default_pending_state("0"),
        )
        .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        Ok(pending)
    }

    fn read_pending(&self) -> Result<PendingState, ReviewProviderError> {
        let repository = self.repository()?;
        self.read_pending_with_repository(&repository)
    }

    fn read_pending_with_repository(
        &self,
        repository: &GitRepository,
    ) -> Result<PendingState, ReviewProviderError> {
        let mut pending = self.read_pending_raw()?;
        let entries = repository
            .worktree_status()
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        let phantom_candidates: Vec<&str> = entries
            .iter()
            .filter(|entry| {
                entry.staged.is_empty()
                    && entry.worktree.len() == 1
                    && entry.worktree[0] == ChangeKind::Modified
            })
            .map(|entry| entry.path.as_str())
            .collect();
        let phantom_paths: HashSet<String> = if phantom_candidates.is_empty() {
            HashSet::new()
        } else {
            // WHY: Keep candidate entries visible if a locked or unreadable worktree file prevents
            // proving byte-equality so manifest listing succeeds and body reads report the real I/O error.
            crate::reconcile::phantom_dirty_paths_for_candidates(repository, &phantom_candidates)
                .unwrap_or_default()
                .into_iter()
                .map(|path| normalize_workspace_path(&path))
                .collect()
        };
        let mut default_paths = pending
            .changelists
            .get(DEFAULT_CHANGELIST)
            .map(|change| {
                change
                    .files
                    .iter()
                    .map(|file| {
                        normalize_workspace_path(&repo_relative_opened_path(
                            file,
                            &self.options.repo_root,
                        ))
                    })
                    .collect::<HashSet<_>>()
            })
            .unwrap_or_default();
        let mut named_by_path: HashMap<String, Vec<OpenedFile>> = HashMap::new();
        for (name, change) in &pending.changelists {
            if name.as_str() == DEFAULT_CHANGELIST {
                continue;
            }
            for file in &change.files {
                let normalized = normalize_workspace_path(&repo_relative_opened_path(
                    file,
                    &self.options.repo_root,
                ));
                named_by_path
                    .entry(normalized)
                    .or_default()
                    .push(file.clone());
            }
        }
        for entry in entries {
            let path = entry.path.replace('\\', "/");
            let normalized_path = normalize_workspace_path(&path);
            if is_workspace_path(&path)
                || default_paths.contains(&normalized_path)
                || phantom_paths.contains(&normalized_path)
            {
                continue;
            }
            let named_files = named_by_path.get(&normalized_path);
            if let Some(named_files) = named_files {
                let mut visible = false;
                for file in named_files {
                    if crate::workspace_ops::file_has_visible_chunks_for_changelist_from_repository(
                        &pending,
                        DEFAULT_CHANGELIST,
                        file,
                        repository,
                    )
                    .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
                    {
                        visible = true;
                        break;
                    }
                }
                if !visible {
                    continue;
                }
            }
            let has_change = |kind| entry.worktree.contains(&kind) || entry.staged.contains(&kind);
            let action = if has_change(ChangeKind::Renamed) {
                "move"
            } else if has_change(ChangeKind::New) {
                "add"
            } else if has_change(ChangeKind::Deleted) {
                "delete"
            } else {
                "edit"
            };
            let file_type = if action == "delete" {
                "text".to_owned()
            } else {
                classify_workspace_file(self.options.repo_root.join(&path))
                    .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
                    .as_str()
                    .to_owned()
            };
            let depot_path = named_files
                .and_then(|files| files.first())
                .map(|file| file.depot_path.clone())
                .unwrap_or_else(|| format!("//depot/{path}"));
            default_paths.insert(normalized_path);
            pending
                .changelists
                .get_mut(DEFAULT_CHANGELIST)
                .ok_or_else(|| {
                    ReviewProviderError::Failed("default changelist does not exist".to_owned())
                })?
                .files
                .push(OpenedFile {
                    workspace_path: path,
                    depot_path,
                    action: action.to_owned(),
                    file_type,
                    have_rev: if action == "add" { "0" } else { "head" }.to_owned(),
                    opened_at: "0".to_owned(),
                    auto: Some(true),
                    moved_from: None,
                });
        }
        Ok(pending)
    }

    fn repository_relative(&self, file_path: &str) -> Result<String, ReviewProviderError> {
        let path = Path::new(file_path);
        if path.is_absolute() {
            return Ok(rel_repo_path(path, &self.options.repo_root));
        }
        let normalized = file_path.replace('\\', "/");
        if normalized.split('/').any(|part| part == "..") {
            return Err(ReviewProviderError::Invalid(format!(
                "path '{file_path}' must stay inside the repository"
            )));
        }
        Ok(normalized)
    }

    fn source_is_dpk(&self) -> bool {
        self.options
            .resolved_source
            .as_ref()
            .is_some_and(|source| source.kind == ReviewSourceKind::Dpk)
    }

    fn stream_name(&self) -> Result<String, ReviewProviderError> {
        let requested = self
            .options
            .resolved_source
            .as_ref()
            .and_then(|source| source.stream.clone())
            .or_else(|| self.options.active_diff_options.stream.clone())
            .unwrap_or_else(|| "default".to_owned());
        if requested != "." {
            return Ok(requested);
        }

        let parsed = self.read_streams_json()?;
        Ok(parsed
            .get("current")
            .and_then(Value::as_object)
            .and_then(|current| current.get(&self.options.wt_name))
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_owned())
    }

    fn stream_base(
        &self,
        repository: &GitRepository,
        stream_name: &str,
        tip: Oid,
    ) -> Result<Option<Oid>, ReviewProviderError> {
        if stream_name == "default" {
            return Ok(None);
        }

        let registry = sidequest_registry::read_global_sidequests(&self.options.home_dir)
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        if let Some(entry) = registry
            .sidequests
            .values()
            .find(|entry| entry.stream == stream_name && entry.state != "orphaned")
        {
            if !entry.origin_ref.is_empty() {
                if let Ok(origin_tip) = repository.resolve_commitish(&entry.origin_ref) {
                    if let Ok(base) = repository.merge_base(origin_tip, tip) {
                        return Ok(Some(base));
                    }
                }
            }
            if !entry.base_sha.is_empty() {
                return repository
                    .resolve_commitish(&entry.base_sha)
                    .map(Some)
                    .map_err(|error| ReviewProviderError::Failed(error.to_string()));
            }
        }

        let parsed = self.read_streams_json()?;
        let base = parsed
            .get("streams")
            .and_then(Value::as_object)
            .and_then(|streams| streams.get(stream_name))
            .and_then(|stream| stream.get("baseSha"))
            .and_then(Value::as_str);
        if let Some(base) = base {
            return repository
                .resolve_commitish(base)
                .map(Some)
                .map_err(|error| ReviewProviderError::Failed(error.to_string()));
        }

        Ok(None)
    }

    fn read_streams_json(&self) -> Result<Value, ReviewProviderError> {
        let path = self.options.workspace_dir.join("streams.json");
        let value = match fs::read_to_string(&path) {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(json!({})),
            Err(error) => return Err(ReviewProviderError::Failed(error.to_string())),
        };
        serde_json::from_str(&value).map_err(|error| ReviewProviderError::Failed(error.to_string()))
    }

    fn should_overlay_pending(
        &self,
        repository: &GitRepository,
        stream_name: &str,
        stream_tip: Oid,
        current_tip: Option<Oid>,
    ) -> Result<bool, ReviewProviderError> {
        let active_stream = read_current_stream(&self.options);
        Ok(stream_name == active_stream.as_deref().unwrap_or("default")
            || current_tip.is_some_and(|current_tip| current_tip == stream_tip)
            || repository.head_commit().ok() == Some(stream_tip))
    }

    fn overlay_pending_stream_records(
        &self,
        repository: &GitRepository,
        records: Vec<VdiffRecord>,
        base: Option<Oid>,
        requested_path: Option<&str>,
        manifest_only: bool,
    ) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
        let mut meta = Vec::new();
        let mut files = BTreeMap::new();
        for record in records {
            if record.get("kind") == Some(&Value::String("meta".to_owned())) {
                meta.push(record);
            } else if record.get("kind") == Some(&Value::String("file".to_owned())) {
                if let Some(path) = record.get("path").and_then(Value::as_str) {
                    files.insert(path.to_owned(), record);
                }
            }
        }

        let pending = self.read_pending()?;
        for (changelist, change) in pending.changelists {
            for file in change.files {
                let path = repo_relative_opened_path(&file, &self.options.repo_root);
                if requested_path.is_some_and(|requested| !same_review_path(requested, &path)) {
                    continue;
                }
                if manifest_only && base.is_none() {
                    let exists = match fs::symlink_metadata(self.options.repo_root.join(&path)) {
                        Ok(_) => true,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                        Err(error) => {
                            return Err(ReviewProviderError::Failed(format!(
                                "could not inspect worktree file {path}: {error}"
                            )));
                        }
                    };
                    if file.action == "delete" || !exists {
                        files.remove(&path);
                    } else {
                        files.insert(
                            path.clone(),
                            record(
                                json!({
                                    "kind": "file",
                                    "path": path,
                                    "action": "add",
                                    "cl": changelist,
                                    "type": file.file_type,
                                    "readOnly": true,
                                })
                                .as_object()
                                .cloned()
                                .unwrap_or_default(),
                            ),
                        );
                    }
                    continue;
                }
                let old_bytes = match base {
                    Some(base) => read_blob_at_commit_with_case_fallback(repository, base, &path)?,
                    None => None,
                };
                let new_bytes = if file.action == "delete" {
                    None
                } else {
                    repository
                        .read_worktree_bytes(&path)
                        .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
                };
                if old_bytes == new_bytes {
                    files.remove(&path);
                    continue;
                }
                let effective_action = match (old_bytes.is_some(), new_bytes.is_some()) {
                    (false, true) => "add",
                    (true, false) => "delete",
                    _ => "edit",
                };
                let mut effective_file = file.clone();
                effective_file.action = effective_action.to_owned();
                files.insert(
                    path.clone(),
                    render_pending_file(
                        &path,
                        &effective_file,
                        old_bytes,
                        new_bytes,
                        &changelist,
                        true,
                        manifest_only,
                    ),
                );
            }
        }

        let mut output = meta;
        output.extend(files.into_values());
        sort_records(&mut output);
        Ok(output)
    }

    fn blame_revision(
        &self,
        repository: &GitRepository,
        changelist: &str,
    ) -> Result<Option<Oid>, ReviewProviderError> {
        if let Some(source) = &self.options.resolved_source {
            if source.kind == ReviewSourceKind::Commit {
                return repository
                    .resolve_commitish(&source.id)
                    .map(Some)
                    .map_err(|error| ReviewProviderError::Failed(error.to_string()));
            }
        }
        let _ = changelist;
        Ok(None)
    }
}

fn pending_records(
    repository: &GitRepository,
    pending: &PendingState,
    changelist: &str,
    requested_path: Option<&str>,
    repo_root: &Path,
    manifest_only: bool,
) -> Result<Vec<VdiffRecord>, ReviewProviderError> {
    let Some(change) = pending.changelists.get(changelist) else {
        return Ok(Vec::new());
    };
    let mut records = Vec::new();
    for file in &change.files {
        let path = repo_relative_opened_path(file, repo_root);
        if requested_path.is_some_and(|requested| !same_review_path(requested, &path)) {
            continue;
        }
        let old_bytes = read_opened_base(repository, file, &path)?;
        let new_bytes = if file.action == "delete" {
            None
        } else {
            repository
                .read_worktree_bytes(&path)
                .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
        };
        let value = render_pending_file(
            &path,
            file,
            old_bytes,
            new_bytes,
            changelist,
            false,
            manifest_only,
        );
        records.push(value);
    }
    Ok(records)
}

fn render_pending_file(
    path: &str,
    file: &OpenedFile,
    old_bytes: Option<Vec<u8>>,
    new_bytes: Option<Vec<u8>>,
    changelist: &str,
    read_only: bool,
    manifest_only: bool,
) -> VdiffRecord {
    let entry = GitDiffEntry {
        status: match file.action.as_str() {
            "add" => Delta::Added,
            "delete" => Delta::Deleted,
            _ => Delta::Modified,
        },
        old_path: (file.action != "add").then(|| path.to_owned()),
        new_path: (file.action != "delete").then(|| path.to_owned()),
        old_oid: None,
        new_oid: None,
    };
    let mut value = render_file_record(
        path,
        &entry,
        old_bytes,
        new_bytes,
        Some(changelist),
        read_only,
    );
    if manifest_only {
        value.retain(|key, _| {
            matches!(
                key.as_str(),
                "kind" | "path" | "action" | "cl" | "type" | "readOnly"
            )
        });
    }
    value
}

fn same_review_path(left: &str, right: &str) -> bool {
    left == right || normalize_workspace_path(left) == normalize_workspace_path(right)
}

fn read_blob_at_commit_with_case_fallback(
    repository: &GitRepository,
    commit: Oid,
    path: &str,
) -> Result<Option<Vec<u8>>, ReviewProviderError> {
    if let Some(oid) = repository
        .lookup_blob_at(commit, path)
        .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
    {
        return repository
            .read_blob(oid)
            .map(Some)
            .map_err(|error| ReviewProviderError::Failed(error.to_string()));
    }
    // Windows pending records can carry lowercased depot paths when workspace_path is absent or
    // normalized; resolve uniquely by case-insensitive tree lookup when exact git lookup misses.
    #[cfg(windows)]
    {
        let target = normalize_workspace_path(path);
        let entries = repository
            .list_tree(commit)
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?;
        let mut matches = entries.into_iter().filter(|entry| {
            entry.kind == Some(ObjectType::Blob) && normalize_workspace_path(&entry.path) == target
        });
        if let Some(first) = matches.next() {
            if matches.next().is_none() {
                return repository
                    .read_blob(first.oid)
                    .map(Some)
                    .map_err(|error| ReviewProviderError::Failed(error.to_string()));
            }
        }
    }
    Ok(None)
}

fn read_opened_base(
    repository: &GitRepository,
    file: &OpenedFile,
    path: &str,
) -> Result<Option<Vec<u8>>, ReviewProviderError> {
    if file.have_rev == "0" || file.have_rev.is_empty() {
        return Ok(None);
    }
    if file.have_rev.eq_ignore_ascii_case("head") || file.have_rev.eq_ignore_ascii_case("rewind") {
        let Some(head) = repository
            .optional_head_commit()
            .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
        else {
            return Ok(None);
        };
        return read_blob_at_commit_with_case_fallback(repository, head, path);
    }
    let oid = Oid::from_str(&file.have_rev).map_err(|error| {
        ReviewProviderError::Invalid(format!("invalid have-revision {}: {error}", file.have_rev))
    })?;
    if repository
        .object_kind(oid)
        .map_err(|error| ReviewProviderError::Failed(error.to_string()))?
        == ObjectType::Commit
    {
        return read_blob_at_commit_with_case_fallback(repository, oid, path);
    }
    repository
        .read_blob(oid)
        .map(Some)
        .map_err(|error| ReviewProviderError::Failed(error.to_string()))
}

fn render_file_record(
    path: &str,
    entry: &GitDiffEntry,
    old_bytes: Option<Vec<u8>>,
    new_bytes: Option<Vec<u8>>,
    changelist: Option<&str>,
    read_only: bool,
) -> VdiffRecord {
    let old_text = old_bytes.as_deref().and_then(text_content);
    let new_text = new_bytes.as_deref().and_then(text_content);
    let file_type = if old_bytes
        .as_deref()
        .into_iter()
        .chain(new_bytes.as_deref())
        .any(|bytes| bytes.contains(&0) || std::str::from_utf8(bytes).is_err())
    {
        "binary"
    } else {
        "text"
    };
    let action = action_for(entry);
    let diff = if file_type == "text" {
        unified_diff(
            old_text.as_deref().unwrap_or(""),
            new_text.as_deref().unwrap_or(""),
        )
    } else {
        String::new()
    };
    let (additions, deletions) = diff_counts(&diff);
    record(
        json!({
            "kind": "file",
            "path": path,
            "action": action,
            "cl": changelist,
            "oldPath": entry.old_path.as_deref().unwrap_or("/dev/null"),
            "newPath": entry.new_path.as_deref().unwrap_or("/dev/null"),
            "format": "unified",
            "additions": additions,
            "deletions": deletions,
            "diff": diff,
            "type": file_type,
            "oldContent": old_text,
            "newContent": new_text,
            "readOnly": read_only,
        })
        .as_object()
        .cloned()
        .unwrap_or_default(),
    )
}

fn manifest_file_records(pending: &PendingState, repo_root: &Path) -> Vec<VdiffRecord> {
    let mut names: Vec<&String> = pending.changelists.keys().collect();
    names.sort_by_key(|name| (*name != DEFAULT_CHANGELIST, (*name).clone()));
    let mut records = Vec::new();
    for name in names {
        if let Some(changelist) = pending.changelists.get(name) {
            for file in &changelist.files {
                records.push(record(
                    json!({
                        "kind": "file",
                        "path": repo_relative_opened_path(file, repo_root),
                        "action": file.action,
                        "cl": name,
                        "type": file.file_type,
                    })
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
                ));
            }
        }
    }
    records
}

fn repo_relative_opened_path(file: &OpenedFile, repo_root: &Path) -> String {
    if !file.workspace_path.is_empty() {
        let path = Path::new(&file.workspace_path);
        if path.is_absolute() {
            return rel_repo_path(path, repo_root);
        }
        return normalize_workspace_path_preserving_case(&file.workspace_path)
            .trim_start_matches("./")
            .to_owned();
    }
    file.depot_path
        .strip_prefix("//depot/")
        .unwrap_or(&file.depot_path)
        .replace('\\', "/")
}

fn action_for(entry: &GitDiffEntry) -> &'static str {
    match entry.status {
        Delta::Added | Delta::Untracked => "add",
        Delta::Deleted => "delete",
        Delta::Renamed => "rename",
        _ => "edit",
    }
}

fn text_content(bytes: &[u8]) -> Option<String> {
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

fn with_meta(mut records: Vec<VdiffRecord>, head: Option<Oid>) -> Vec<VdiffRecord> {
    let mut meta = Map::new();
    meta.insert("kind".to_owned(), Value::String("meta".to_owned()));
    meta.insert(
        "head".to_owned(),
        Value::String(head.map(|oid| oid.to_string()).unwrap_or_default()),
    );
    records.insert(0, meta);
    records
}

fn enrich_meta(
    records: &mut Vec<VdiffRecord>,
    repository: &GitRepository,
    options: &ReviewProviderOptions,
) -> Result<(), ReviewProviderError> {
    let branch = repository
        .info()
        .head_name
        .as_deref()
        .and_then(|name| name.strip_prefix("refs/heads/"))
        .unwrap_or("(detached)")
        .to_owned();
    let stream = read_current_stream(options).unwrap_or_else(|| "default".to_owned());
    let root = options.repo_root.to_string_lossy().into_owned();
    let mut found = false;
    for item in records.iter_mut() {
        if item.get("kind") == Some(&Value::String("meta".to_owned())) {
            item.insert("root".to_owned(), Value::String(root.clone()));
            item.insert("branch".to_owned(), Value::String(branch.clone()));
            item.insert("stream".to_owned(), Value::String(stream.clone()));
            found = true;
        }
    }
    if !found {
        records.insert(
            0,
            record(
                json!({
                    "kind": "meta",
                    "head": "",
                    "root": root,
                    "branch": branch,
                    "stream": stream,
                })
                .as_object()
                .cloned()
                .unwrap_or_default(),
            ),
        );
    }
    Ok(())
}

fn apply_source_meta(records: &mut Vec<VdiffRecord>, source: &ResolvedReviewSource) {
    let kind = match source.kind {
        ReviewSourceKind::Stream => "stream",
        ReviewSourceKind::Changelist => "changelist",
        ReviewSourceKind::Commit => "commit",
        ReviewSourceKind::Dpk => "dpk",
    };
    let mut meta = Map::new();
    meta.insert("sourceKind".to_owned(), Value::String(kind.to_owned()));
    meta.insert("sourceId".to_owned(), Value::String(source.id.clone()));
    if source.kind == ReviewSourceKind::Stream {
        meta.insert("previewKind".to_owned(), Value::String("stream".to_owned()));
        meta.insert("previewStream".to_owned(), Value::String(source.id.clone()));
    }
    if source.kind == ReviewSourceKind::Commit {
        meta.insert("previewKind".to_owned(), Value::String("commit".to_owned()));
        meta.insert("previewCommit".to_owned(), Value::String(source.id.clone()));
    }
    if let Some(index) = records
        .iter()
        .position(|record| record.get("kind") == Some(&Value::String("meta".to_owned())))
    {
        records[index].extend(meta);
    } else {
        let mut record = Map::new();
        record.insert("kind".to_owned(), Value::String("meta".to_owned()));
        record.extend(meta);
        records.insert(0, record);
    }
}

fn sort_records(records: &mut [VdiffRecord]) {
    records.sort_by(|left, right| {
        let left_kind = left.get("kind").and_then(Value::as_str).unwrap_or_default();
        let right_kind = right
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let left_rank = if left_kind == "meta" {
            0
        } else if left_kind == "file" {
            1
        } else {
            2
        };
        let right_rank = if right_kind == "meta" {
            0
        } else if right_kind == "file" {
            1
        } else {
            2
        };
        left_rank
            .cmp(&right_rank)
            .then_with(|| {
                left.get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .replace('\\', "/")
                    .cmp(
                        &right
                            .get("path")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .replace('\\', "/"),
                    )
            })
            .then_with(|| {
                left.get("cl")
                    .and_then(Value::as_str)
                    .unwrap_or(DEFAULT_CHANGELIST)
                    .cmp(
                        right
                            .get("cl")
                            .and_then(Value::as_str)
                            .unwrap_or(DEFAULT_CHANGELIST),
                    )
            })
    });
}

fn select_blame_content(record: &VdiffRecord, side: &str) -> Option<String> {
    let normalized = side.trim().to_ascii_lowercase();
    let key = match normalized.as_str() {
        "target" | "new" | "current" | "worktree" => "newContent",
        "old" | "base" => "oldContent",
        _ => return None,
    };
    record.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn conflict_owners(pending: &PendingState, path: &str) -> Vec<String> {
    pending
        .changelists
        .iter()
        .filter(|(_, changelist)| {
            changelist.files.iter().any(|file| {
                file.workspace_path == path
                    || file
                        .depot_path
                        .strip_prefix("//depot/")
                        .unwrap_or(&file.depot_path)
                        == path
            })
        })
        .map(|(name, _)| name.clone())
        .collect()
}

fn decode_conflict_side(value: Option<&str>) -> Result<Option<Vec<u8>>, ReviewProviderError> {
    value
        .map(|value| {
            decode_base64(value).map_err(|error| {
                ReviewProviderError::Invalid(format!(
                    "invalid carried conflict side encoding: {error}"
                ))
            })
        })
        .transpose()
}

fn side_text(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(|bytes| String::from_utf8_lossy(bytes).into_owned())
}

fn unified_diff(old: &str, new: &str) -> String {
    let old_lines = diff_lines(old);
    let new_lines = diff_lines(new);
    if old_lines == new_lines {
        return String::new();
    }
    let mut prefix = 0;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix + prefix < old_lines.len()
        && suffix + prefix < new_lines.len()
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old_start = if prefix == old_lines.len() {
        0
    } else {
        prefix + 1
    };
    let new_start = if prefix == new_lines.len() {
        0
    } else {
        prefix + 1
    };
    let old_count = old_lines.len().saturating_sub(prefix + suffix);
    let new_count = new_lines.len().saturating_sub(prefix + suffix);
    let mut output = format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@\n");
    for line in &old_lines[prefix..old_lines.len().saturating_sub(suffix)] {
        output.push('-');
        output.push_str(line);
        output.push('\n');
    }
    for line in &new_lines[prefix..new_lines.len().saturating_sub(suffix)] {
        output.push('+');
        output.push_str(line);
        output.push('\n');
    }
    output.pop();
    output
}

fn diff_lines(text: &str) -> Vec<String> {
    let mut lines = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect::<Vec<_>>();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

fn diff_counts(diff: &str) -> (usize, usize) {
    let mut additions = 0;
    let mut deletions = 0;
    for line in diff.lines() {
        if line.starts_with('+') {
            additions += 1;
        } else if line.starts_with('-') {
            deletions += 1;
        }
    }
    (additions, deletions)
}

fn is_workspace_path(path: &str) -> bool {
    path == ".sd" || path.starts_with(".sd/")
}

fn read_current_stream(options: &ReviewProviderOptions) -> Option<String> {
    let value = fs::read_to_string(options.workspace_dir.join("streams.json")).ok()?;
    let parsed: Value = serde_json::from_str(&value).ok()?;
    parsed
        .get("current")
        .and_then(Value::as_object)
        .and_then(|current| current.get(&options.wt_name))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn iso_date(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z",
        day_seconds / 3_600,
        day_seconds % 3_600 / 60,
        day_seconds % 60
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    let year = year + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

#[cfg(test)]
mod tests;
