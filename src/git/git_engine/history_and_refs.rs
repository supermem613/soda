use super::*;

use sha2::{Digest, Sha256};

fn outgoing_blob_hashes(bytes: &[u8], crlf_buf: &mut Vec<u8>) -> (String, Option<String>) {
    let sha256 = digest_to_hex(&Sha256::digest(bytes));
    let crlf_sha256 = if !bytes.contains(&b'\r')
        && bytes.contains(&b'\n')
        && std::str::from_utf8(bytes).is_ok()
    {
        crlf_buf.clear();
        crlf_buf.reserve(bytes.len() + (bytes.len() / 32));
        let mut start = 0;
        for (index, &byte) in bytes.iter().enumerate() {
            if byte == b'\n' {
                crlf_buf.extend_from_slice(&bytes[start..index]);
                crlf_buf.extend_from_slice(b"\r\n");
                start = index + 1;
            }
        }
        crlf_buf.extend_from_slice(&bytes[start..]);
        Some(digest_to_hex(&Sha256::digest(crlf_buf.as_slice())))
    } else {
        None
    };
    (sha256, crlf_sha256)
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct OutgoingCommitFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: &'static str,
    pub blob_oid: Option<Oid>,
    pub sha256: Option<String>,
    pub crlf_sha256: Option<String>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct OutgoingCommitRecord {
    pub oid: Oid,
    pub parents: Vec<Oid>,
    pub subject: String,
    pub files: Vec<OutgoingCommitFile>,
}

impl GitRepository {
    /// The committer time in seconds since the Unix epoch.
    pub fn commit_time(&self, commit: Oid) -> Result<i64, GitRepositoryError> {
        self._repository
            .find_commit(commit)
            .map(|commit| commit.time().seconds())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub fn commit_subject(&self, commit: Oid) -> Result<String, GitRepositoryError> {
        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        commit_summary(&commit)
    }

    pub fn list_references(&self, prefix: &str) -> Result<Vec<GitReference>, GitRepositoryError> {
        if prefix.is_empty() {
            return Err(empty_reference_input_error(
                "EmptyReferencePrefix",
                "reference prefix must not be empty",
            ));
        }

        let references = self
            ._repository
            .references()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut result = Vec::new();
        for reference in references {
            let reference =
                reference.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let name = reference_name(&reference)?;
            if name.starts_with(prefix) {
                result.push(reference_value(&reference, name)?);
            }
        }
        result.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(result)
    }

    pub fn remote_branches_containing(
        &self,
        commit: Oid,
    ) -> Result<Vec<String>, GitRepositoryError> {
        let object = self
            ._repository
            .find_object(commit, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(commit)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(commit));
        }

        let references = self
            ._repository
            .references_glob("refs/remotes/*")
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut result = Vec::new();
        for reference in references {
            let reference =
                reference.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let name = reference_name(&reference)?;
            let Some(target) = reference.target() else {
                continue;
            };
            if target == commit
                || self
                    ._repository
                    .graph_descendant_of(target, commit)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
            {
                result.push(name);
            }
        }
        result.sort();
        Ok(result)
    }

    pub fn merge_base(&self, left: Oid, right: Oid) -> Result<Oid, GitRepositoryError> {
        self.commit_start(left)?;
        self.commit_start(right)?;
        self._repository
            .merge_base(left, right)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub fn merge_commits(
        &self,
        base: Oid,
        ours: Oid,
        theirs: Oid,
    ) -> Result<GitMergeResult, GitRepositoryError> {
        let base_tree = self
            .commit_start(base)?
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let ours_tree = self
            .commit_start(ours)?
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let theirs_tree = self
            .commit_start(theirs)?
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        // WHY: diff_tree_to_tree skips unchanged subtrees in O(changed paths), avoiding
        // three full list_tree walks and (for disjoint edits) full 3-way merge_trees + write_tree_to.
        let (ours_changes, ours_simple) =
            collect_tree_merge_changes(&self._repository, &base_tree, &ours_tree)?;
        let (theirs_changes, theirs_simple) =
            collect_tree_merge_changes(&self._repository, &base_tree, &theirs_tree)?;
        let mut touched_paths = BTreeSet::new();
        touched_paths.extend(ours_changes.keys().cloned());
        touched_paths.extend(theirs_changes.keys().cloned());

        if ours_simple
            && theirs_simple
            && merge_changes_are_disjoint(&ours_changes, &theirs_changes)
        {
            let partial_tree = if theirs_changes.is_empty() {
                ours_tree.id()
            } else if ours_changes.is_empty() {
                theirs_tree.id()
            } else {
                let mut builder = git2::build::TreeUpdateBuilder::new();
                for (path, change) in &theirs_changes {
                    match change {
                        Some((oid, mode)) => {
                            builder.upsert(path, *oid, *mode);
                        }
                        None => {
                            builder.remove(path);
                        }
                    }
                }
                builder
                    .create_updated(&self._repository, &ours_tree)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?
            };
            let mut writes = Vec::with_capacity(touched_paths.len());
            for path in &touched_paths {
                let change = ours_changes
                    .get(path)
                    .or_else(|| theirs_changes.get(path))
                    .copied()
                    .flatten();
                match change {
                    Some((oid, mode)) => writes.push(GitMergeWrite {
                        path: path.clone(),
                        oid: Some(oid),
                        bytes: Some(self.read_blob(oid)?),
                        mode: Some(merge_filemode_bits(mode)),
                    }),
                    None => writes.push(GitMergeWrite {
                        path: path.clone(),
                        oid: None,
                        bytes: None,
                        mode: None,
                    }),
                }
            }
            return Ok(GitMergeResult {
                partial_tree,
                writes,
                conflicts: Vec::new(),
                touched_paths: touched_paths.into_iter().collect(),
            });
        }

        let options = MergeOptions::new();
        let mut merge_index = self
            ._repository
            .merge_trees(&base_tree, &ours_tree, &theirs_tree, Some(&options))
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;

        let conflict_specs = merge_index
            .conflicts()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?
            .map(|conflict| {
                let conflict =
                    conflict.map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                let path = conflict
                    .our
                    .as_ref()
                    .or(conflict.their.as_ref())
                    .or(conflict.ancestor.as_ref())
                    .ok_or_else(|| {
                        GitRepositoryError::Index(GitErrorDetails {
                            code: "MalformedConflict".to_owned(),
                            message: "libgit2 returned a conflict without an index path".to_owned(),
                        })
                    })?
                    .path
                    .as_slice();
                let path = std::str::from_utf8(path)
                    .map(str::to_owned)
                    .map_err(|_| GitRepositoryError::NonUtf8Path)?;
                Ok((path, conflict.ancestor, conflict.our, conflict.their))
            })
            .collect::<Result<Vec<_>, GitRepositoryError>>()?;

        let conflict_paths = conflict_specs
            .iter()
            .map(|(path, _, _, _)| path.clone())
            .collect::<BTreeSet<_>>();
        let mut conflicts = Vec::new();
        for (path, ancestor, our, their) in &conflict_specs {
            let base_side = merge_index_side(self, ancestor.as_ref())?;
            let ours_side = merge_index_side(self, our.as_ref())?;
            let theirs_side = merge_index_side(self, their.as_ref())?;
            conflicts.push(GitMergeConflict {
                path: path.clone(),
                marker_bytes: merge_marker_bytes(
                    ours_side.bytes.as_deref(),
                    theirs_side.bytes.as_deref(),
                ),
                base: base_side,
                ours: ours_side,
                theirs: theirs_side,
            });
        }

        let mut writes = Vec::with_capacity(touched_paths.len());
        for path in &touched_paths {
            if conflict_paths.contains(path) {
                continue;
            }
            if let Some(entry) = merge_index.get_path(Path::new(path), 0) {
                writes.push(GitMergeWrite {
                    path: path.clone(),
                    oid: Some(entry.id),
                    bytes: Some(self.read_blob(entry.id)?),
                    mode: Some(entry.mode as i32),
                });
            } else {
                writes.push(GitMergeWrite {
                    path: path.clone(),
                    oid: None,
                    bytes: None,
                    mode: None,
                });
            }
        }

        if !conflicts.is_empty() {
            let mut partial_index = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            partial_index
                .read_tree(&ours_tree)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for entry in merge_index.iter() {
                let stage = ((entry.flags >> 12) & 0x3) as i32;
                if stage == 0 {
                    partial_index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            for path in &touched_paths {
                if conflict_paths.contains(path) {
                    continue;
                }
                if merge_index.get_path(Path::new(path), 0).is_none() {
                    partial_index
                        .remove_path(Path::new(path))
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            for conflict in &conflicts {
                if conflict.theirs.oid.is_none() {
                    partial_index
                        .remove_path(Path::new(&conflict.path))
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            let partial_tree = partial_index
                .write_tree_to(&self._repository)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            return Ok(GitMergeResult {
                partial_tree,
                writes,
                conflicts,
                touched_paths: touched_paths.into_iter().collect(),
            });
        }

        let partial_tree = merge_index
            .write_tree_to(&self._repository)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(GitMergeResult {
            partial_tree,
            writes,
            conflicts,
            touched_paths: touched_paths.into_iter().collect(),
        })
    }

    pub fn is_ancestor(&self, ancestor: Oid, descendant: Oid) -> Result<bool, GitRepositoryError> {
        self.commit_start(ancestor)?;
        self.commit_start(descendant)?;
        if ancestor == descendant {
            return Ok(true);
        }
        self._repository
            .graph_descendant_of(descendant, ancestor)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub fn ahead_behind(
        &self,
        local: Oid,
        upstream: Oid,
    ) -> Result<(usize, usize), GitRepositoryError> {
        self.commit_start(local)?;
        self.commit_start(upstream)?;
        if local == upstream {
            return Ok((0, 0));
        }
        self._repository
            .graph_ahead_behind(local, upstream)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub fn rev_list_count(&self, from: Oid, to: Oid) -> Result<usize, GitRepositoryError> {
        let _sample = crate::perf::sample("git:walk-history");
        self.commit_start(from)?;
        self.commit_start(to)?;
        if from == to {
            return Ok(0);
        }

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .hide(from)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(to)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk.try_fold(0, |count, oid| {
            oid.map(|_| count + 1)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))
        })
    }

    pub fn commit_range(&self, from: Oid, to: Oid) -> Result<Vec<Oid>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:walk-history");
        self.commit_start(from)?;
        self.commit_start(to)?;
        if from == to {
            return Ok(Vec::new());
        }

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .hide(from)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(to)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .map(|oid| oid.map_err(|error| GitRepositoryError::Reference(error_details(error))))
            .collect()
    }

    pub fn list_tags(&self, pattern: Option<&str>) -> Result<Vec<String>, GitRepositoryError> {
        let glob = match pattern {
            Some(pattern) => format!("refs/tags/{pattern}"),
            None => "refs/tags/*".to_owned(),
        };
        let references = self
            ._repository
            .references_glob(&glob)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut result = Vec::new();
        for reference in references {
            let reference =
                reference.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let name = reference_name(&reference)?;
            if let Some(short_name) = name.strip_prefix("refs/tags/") {
                result.push(short_name.to_owned());
            }
        }
        result.sort();
        Ok(result)
    }

    pub fn resolve_reference(&self, name: &str) -> Result<GitReference, GitRepositoryError> {
        if name.is_empty() {
            return Err(empty_reference_input_error(
                "EmptyReferenceName",
                "reference name must not be empty",
            ));
        }

        let reference = self._repository.find_reference(name).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_reference_error(name)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        let reference_name = reference_name(&reference)?;
        reference_value(&reference, reference_name)
    }

    /// Resolve a ref without loading its object, so recovery can inspect damaged object storage.
    pub fn resolve_reference_oid(&self, name: &str) -> Result<Oid, GitRepositoryError> {
        if name.is_empty() {
            return Err(empty_reference_input_error(
                "EmptyReferenceName",
                "reference name must not be empty",
            ));
        }
        self._repository.refname_to_id(name).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_reference_error(name)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })
    }

    pub fn delete_reference(
        &self,
        name: &str,
        expected_old: Option<Oid>,
    ) -> Result<(), GitRepositoryError> {
        let reference_name = cas_reference_name(name)?;
        let mut reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if let Some(expected_old) = expected_old {
            if reference.target() != Some(expected_old) {
                return Err(stale_reference_error(&reference_name));
            }
        }
        reference
            .delete()
            .map_err(|error| map_reference_cas_error(&reference_name, error))?;
        Ok(())
    }

    pub fn delete_reference_deref(
        &self,
        name: &str,
        expected_old: Option<Oid>,
    ) -> Result<(), GitRepositoryError> {
        let validated_name = cas_reference_name(name)?;
        let reference = self
            ._repository
            .find_reference(&validated_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&validated_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let mut direct_reference = reference
            .resolve()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let direct_name = reference_name(&direct_reference)?;
        if let Some(expected_old) = expected_old {
            if direct_reference.target() != Some(expected_old) {
                return Err(stale_reference_error(&direct_name));
            }
        }
        direct_reference
            .delete()
            .map_err(|error| map_reference_cas_error(&direct_name, error))?;
        Ok(())
    }

    pub fn list_commits(
        &self,
        start: Option<Oid>,
        limit: usize,
    ) -> Result<Vec<GitCommit>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:walk-history");
        if limit == 0 {
            return Ok(Vec::new());
        }

        let start = match start {
            Some(start) => start,
            None => {
                let head = self._repository.head().map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_commit_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?;
                head.target().ok_or_else(unborn_commit_head_error)?
            }
        };
        let object = self._repository.find_object(start, None).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_commit_start_error(start)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(start));
        }

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(start)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        revwalk
            .take(limit)
            .map(|result| {
                let oid =
                    result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                let commit = self
                    ._repository
                    .find_commit(oid)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                commit_value(&commit)
            })
            .collect()
    }

    pub(crate) fn file_history(
        &self,
        path: &str,
        limit: usize,
        search: Option<&str>,
        range: Option<std::ops::Range<usize>>,
    ) -> Result<Vec<GitFileHistoryRevision>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:walk-history");
        if search == Some("") {
            return Err(file_history_error("search text must not be empty"));
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        if range.is_none() {
            let mut batch = self.file_histories_batch(&[path.to_owned()], limit, search)?;
            return Ok(batch.pop().unwrap_or_default());
        }
        let head = self.head_commit()?;
        let line_mode = range.is_some();
        let mut selections = BTreeMap::from([(
            head,
            vec![FileHistorySelection {
                path: path.to_owned(),
                ranges: range.map(|range| vec![range]),
            }],
        )]);
        let mut walk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        walk.set_sorting(if line_mode {
            Sort::TOPOLOGICAL
        } else {
            Sort::TIME
        })
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        walk.push(head)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut revisions = Vec::new();
        for oid in walk {
            let oid = oid.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let Some(selected) = selections.remove(&oid) else {
                continue;
            };
            let selected = merge_file_history_selections(selected);
            let commit = self.commit_start(oid)?;
            let mut parents = Vec::new();
            if commit.parent_count() == 0 {
                parents.push(self.file_history_parent(&commit, None, &selected, search)?);
            } else {
                for parent in commit.parents() {
                    parents.push(self.file_history_parent(
                        &commit,
                        Some(&parent),
                        &selected,
                        search,
                    )?);
                }
            }
            // An unchanged parent is the ancestry of the selected content, not
            // an instruction to visit unrelated changes on every merge side.
            let unchanged = parents.iter().position(|parent| !parent.changed);
            let changed = unchanged.is_none();
            let patches = if line_mode && commit.parent_count() <= 1 && changed {
                parents[0].patches.concat()
            } else {
                String::new()
            };
            for (index, parent) in parents.into_iter().enumerate() {
                if unchanged.is_some_and(|selected| selected != index) {
                    continue;
                }
                if let Some(oid) = parent.oid {
                    selections.entry(oid).or_default().extend(parent.selections);
                }
            }
            if changed && (line_mode || commit.parent_count() <= 1) {
                revisions.push(GitFileHistoryRevision {
                    commit: commit_value(&commit)?,
                    diff: patches,
                });
                if revisions.len() == limit {
                    break;
                }
            }
        }
        Ok(revisions)
    }

    pub(super) fn file_history_parent(
        &self,
        commit: &git2::Commit<'_>,
        parent: Option<&git2::Commit<'_>>,
        selected: &[FileHistorySelection],
        search: Option<&str>,
    ) -> Result<FileHistoryParent, GitRepositoryError> {
        let new_tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let old_tree = parent
            .map(git2::Commit::tree)
            .transpose()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut options = DiffOptions::new();
        options
            .context_lines(0)
            .force_text(true)
            .include_typechange(true);
        let mut diff = self
            ._repository
            .diff_tree_to_tree(old_tree.as_ref(), Some(&new_tree), Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        diff.find_similar(None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut result = FileHistoryParent {
            oid: parent.map(git2::Commit::id),
            selections: Vec::new(),
            changed: false,
            patches: Vec::new(),
        };
        for selection in selected {
            let delta = diff.deltas().enumerate().find(|(_, delta)| {
                delta.new_file().path().and_then(Path::to_str) == Some(&selection.path)
                    || (delta.status() == git2::Delta::Deleted
                        && delta.old_file().path().and_then(Path::to_str) == Some(&selection.path))
            });
            let old_path = match delta.as_ref() {
                Some((_, delta)) if delta.status() == git2::Delta::Added => None,
                Some((_, delta)) => diff_path(delta.old_file().path())?,
                None => Some(selection.path.clone()),
            };
            let old_oid = match (parent, old_path.as_ref()) {
                (Some(parent), Some(path)) => self.lookup_blob_at(parent.id(), path)?,
                _ => None,
            };
            let new_oid = self.lookup_blob_at(commit.id(), &selection.path)?;
            match &selection.ranges {
                None => {
                    let changed = if let Some(search) = search {
                        let old = old_oid.map(|oid| self.read_blob(oid)).transpose()?;
                        let new = new_oid.map(|oid| self.read_blob(oid)).transpose()?;
                        literal_occurrences(old.as_deref().unwrap_or(&[]), search.as_bytes())
                            != literal_occurrences(new.as_deref().unwrap_or(&[]), search.as_bytes())
                    } else {
                        delta.is_some()
                    };
                    result.changed |= changed;
                    result.selections.push(FileHistorySelection {
                        path: old_path.unwrap_or_else(|| selection.path.clone()),
                        ranges: None,
                    });
                }
                Some(ranges) => {
                    let hunks = match delta.as_ref() {
                        Some((index, _)) => match git2::Patch::from_diff(&diff, *index)
                            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                        {
                            Some(patch) => file_history_hunks(&patch)?,
                            None => {
                                return Err(file_history_error("native line patch unavailable"))
                            }
                        },
                        None => Vec::new(),
                    };
                    let mut old_ranges = Vec::new();
                    let mut rendered = String::new();
                    for range in ranges {
                        let old_range = map_file_history_range(range, &hunks)?;
                        let changed = hunks.iter().any(|hunk| {
                            if hunk.new.is_empty() {
                                range.start < hunk.new.start && hunk.new.start < range.end
                            } else {
                                range.start < hunk.new.end && hunk.new.start < range.end
                            }
                        });
                        result.changed |= changed;
                        if changed {
                            let (index, _) = delta.as_ref().ok_or_else(|| {
                                file_history_error("changed range has no native delta")
                            })?;
                            let mut patch = git2::Patch::from_diff(&diff, *index)
                                .map_err(|error| {
                                    GitRepositoryError::Reference(error_details(error))
                                })?
                                .ok_or_else(|| {
                                    file_history_error("native line patch unavailable")
                                })?;
                            let old = old_oid.map(|oid| self.read_blob(oid)).transpose()?;
                            let new = new_oid
                                .ok_or_else(|| file_history_error("selected file has no blob"))
                                .and_then(|oid| self.read_blob(oid))?;
                            let (header, body) = render_file_history_range(
                                &mut patch,
                                old.as_deref().unwrap_or(&[]),
                                &new,
                                &old_range,
                                range,
                            )?;
                            if rendered.is_empty() {
                                rendered.push_str(&header);
                            }
                            rendered.push_str(&body);
                        }
                        if old_oid.is_some() && !old_range.is_empty() {
                            old_ranges.push(old_range);
                        }
                    }
                    if !rendered.is_empty() {
                        result.patches.push(rendered);
                    }
                    if !old_ranges.is_empty() {
                        result.selections.push(FileHistorySelection {
                            path: old_path
                                .ok_or_else(|| file_history_error("missing ancestor path"))?,
                            ranges: Some(old_ranges),
                        });
                    }
                }
            }
        }
        Ok(result)
    }

    pub fn list_commits_between(
        &self,
        base: Oid,
        tip: Oid,
    ) -> Result<Vec<GitCommit>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:walk-history");
        self.commit_start(base)?;
        self.commit_start(tip)?;
        if base == tip {
            return Ok(Vec::new());
        }

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .hide(base)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(tip)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        revwalk
            .map(|result| {
                let oid =
                    result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                let commit = self
                    ._repository
                    .find_commit(oid)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                commit_value(&commit)
            })
            .collect()
    }

    pub fn list_outgoing_commits_full_history(
        &self,
        base: Option<Oid>,
        tip: Oid,
    ) -> Result<Vec<OutgoingCommitRecord>, GitRepositoryError> {
        self.list_outgoing_commits_full_history_filtered(base, tip, None, None)
    }

    pub fn list_outgoing_commits_full_history_filtered(
        &self,
        bases: impl IntoIterator<Item = Oid>,
        tip: Oid,
        max_commits: Option<usize>,
        path_filter: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<Vec<OutgoingCommitRecord>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:walk-history");
        self.commit_start(tip)?;
        if max_commits == Some(0) {
            return Ok(Vec::new());
        }

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(tip)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for base in bases {
            self.commit_start(base)?;
            if base == tip {
                return Ok(Vec::new());
            }
            revwalk
                .hide(base)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        }

        let mut records = Vec::new();
        let mut blob_hash_cache: std::collections::HashMap<Oid, (String, Option<String>)> =
            std::collections::HashMap::new();
        let mut crlf_buf = Vec::new();
        for oid_result in revwalk {
            let oid =
                oid_result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let commit = self
                ._repository
                .find_commit(oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let commit_tree = commit
                .tree()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let parent_tree = if commit.parent_count() == 0 {
                None
            } else {
                let parent = commit
                    .parent(0)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                Some(
                    parent
                        .tree()
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?,
                )
            };
            let mut options = DiffOptions::new();
            options.context_lines(0).include_typechange(true);
            let mut diff = self
                ._repository
                .diff_tree_to_tree(parent_tree.as_ref(), Some(&commit_tree), Some(&mut options))
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let (mut has_added, mut has_deleted) = (false, false);
            for delta in diff.deltas() {
                match delta.status() {
                    git2::Delta::Added => has_added = true,
                    git2::Delta::Deleted => has_deleted = true,
                    _ => {}
                }
                if has_added && has_deleted {
                    break;
                }
            }
            if has_added && has_deleted {
                diff.find_similar(None)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            }

            let mut files = Vec::new();
            for delta in diff.deltas() {
                let status = match delta.status() {
                    git2::Delta::Added => "added",
                    git2::Delta::Modified => "modified",
                    git2::Delta::Deleted => "deleted",
                    git2::Delta::Renamed => "renamed",
                    git2::Delta::Copied => "copied",
                    git2::Delta::Typechange => "typechange",
                    _ => continue,
                };
                let file_path = |file: git2::DiffFile<'_>| {
                    file.path()
                        .and_then(Path::to_str)
                        .map(str::to_owned)
                        .ok_or(GitRepositoryError::NonUtf8Path)
                };
                let path = file_path(if status == "deleted" {
                    delta.old_file()
                } else {
                    delta.new_file()
                })?;
                let old_path = (status == "renamed")
                    .then(|| file_path(delta.old_file()))
                    .transpose()?;
                if let Some(matches) = path_filter {
                    if !matches(&path) && !old_path.as_deref().is_some_and(matches) {
                        continue;
                    }
                }

                let (blob_oid, sha256, crlf_sha256) = if status == "deleted" {
                    (None, None, None)
                } else {
                    let oid = delta.new_file().id();
                    if oid == Oid::ZERO_SHA1 {
                        (None, None, None)
                    } else {
                        let (sha256, crlf_sha256) = if let Some(cached) = blob_hash_cache.get(&oid)
                        {
                            cached.clone()
                        } else {
                            let blob = self._repository.find_blob(oid).map_err(|error| {
                                GitRepositoryError::Reference(error_details(error))
                            })?;
                            let computed = outgoing_blob_hashes(blob.content(), &mut crlf_buf);
                            blob_hash_cache.insert(oid, computed.clone());
                            computed
                        };
                        (Some(oid), Some(sha256), crlf_sha256)
                    }
                };
                files.push(OutgoingCommitFile {
                    path,
                    old_path,
                    status,
                    blob_oid,
                    sha256,
                    crlf_sha256,
                });
            }
            if path_filter.is_some() && files.is_empty() {
                continue;
            }
            records.push(OutgoingCommitRecord {
                oid,
                parents: commit.parent_ids().collect(),
                subject: commit.summary().ok().flatten().unwrap_or("").to_owned(),
                files,
            });
            if let Some(limit) = max_commits {
                if records.len() >= limit {
                    break;
                }
            }
        }
        Ok(records)
    }

    pub fn head_commit(&self) -> Result<Oid, GitRepositoryError> {
        let head = self._repository.head().map_err(|error| {
            if error.code() == ErrorCode::UnbornBranch {
                unborn_commit_head_error()
            } else {
                GitRepositoryError::Head(error_details(error))
            }
        })?;
        let head = head.target().ok_or_else(unborn_commit_head_error)?;
        self.commit_start(head).map(|_| head)
    }

    pub fn reword_head_commit(&self, description: &str) -> Result<Oid, GitRepositoryError> {
        let head = self.head_commit()?;

        for entry in self.raw_worktree_status()? {
            if entry.conflicted
                || (!entry.ignored && (!entry.staged.is_empty() || !entry.worktree.is_empty()))
            {
                return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                    code: "DirtyWorktree".to_owned(),
                    message: "cannot reword HEAD: worktree is dirty".to_owned(),
                }));
            }
        }

        if description.as_bytes().contains(&0) {
            return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "InvalidCommitMessage".to_owned(),
                message: "commit message contains a NUL byte".to_owned(),
            }));
        }

        self.require_commit_allowed()?;

        let object = self
            ._repository
            .find_object(head, None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "InvalidCommitObject".to_owned(),
                message: "HEAD object is not a commit".to_owned(),
            }));
        }
        let odb = self
            ._repository
            .odb()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let raw = odb
            .read(head)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let separator = raw
            .data()
            .windows(2)
            .position(|window| window == b"\n\n")
            .ok_or_else(|| {
                GitRepositoryError::InvalidInput(GitErrorDetails {
                    code: "InvalidCommitObject".to_owned(),
                    message: "HEAD commit has no header/message separator".to_owned(),
                })
            })?;

        let mut rewritten = raw.data()[..separator + 2].to_vec();
        rewritten.extend_from_slice(description.as_bytes());
        let new_head = odb
            .write(git2::ObjectType::Commit, &rewritten)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let head_reference = self
            ._repository
            .find_reference("HEAD")
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let resolved = head_reference
            .resolve()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let direct_name = reference_name(&resolved)?;
        self.update_reference_cas(&direct_name, new_head, Some(head))?;

        Ok(new_head)
    }

    pub fn optional_head_commit(&self) -> Result<Option<Oid>, GitRepositoryError> {
        match self.head_commit() {
            Ok(head) => Ok(Some(head)),
            Err(GitRepositoryError::Reference(details)) if details.code == "UnbornHead" => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn resolve_commitish(&self, name: &str) -> Result<Oid, GitRepositoryError> {
        if name.trim().is_empty() {
            return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "EmptyCommitish".to_owned(),
                message: "commit-ish must not be empty".to_owned(),
            }));
        }
        let object = self
            ._repository
            .revparse_single(name)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        match object.kind() {
            Some(git2::ObjectType::Commit) => Ok(object.id()),
            Some(git2::ObjectType::Tag) => object
                .peel(git2::ObjectType::Commit)
                .map(|commit| commit.id())
                .map_err(|error| GitRepositoryError::Reference(error_details(error))),
            Some(kind) => Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "InvalidCommitish".to_owned(),
                message: format!("commit-ish resolves to {kind:?}, not a commit"),
            })),
            None => Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "UnknownCommitish".to_owned(),
                message: format!("commit-ish object kind is unavailable: {name}"),
            })),
        }
    }

    pub fn commit_parents(&self, commit: Oid) -> Result<Vec<Oid>, GitRepositoryError> {
        let commit = self.commit_start(commit)?;
        Ok(commit.parent_ids().collect())
    }

    pub fn commit_tree_id(&self, commit: Oid) -> Result<Oid, GitRepositoryError> {
        Ok(self.commit_start(commit)?.tree_id())
    }

    pub fn read_head_file_mode<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<GitFileMode, GitRepositoryError> {
        let head = self.head_commit()?;
        self.read_file_mode_at(head, path)
    }

    pub fn read_file_mode_at<P: AsRef<Path>>(
        &self,
        commit: Oid,
        path: P,
    ) -> Result<GitFileMode, GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let Some(entry) = self.tree_path(commit, path)? else {
            return Ok(GitFileMode::Missing);
        };
        git_tree_file_mode(entry.mode)
    }

    pub fn first_commit(&self) -> Result<Option<Oid>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:walk-history");
        let head = self._repository.head().map_err(|error| {
            if error.code() == ErrorCode::UnbornBranch {
                unborn_commit_head_error()
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        let head = head.target().ok_or_else(unborn_commit_head_error)?;
        self.commit_start(head)?;

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(head)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let mut root = None;
        for result in revwalk {
            let oid =
                result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let commit = self
                ._repository
                .find_commit(oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            if commit.parent_count() == 0 {
                root = Some(oid);
            }
        }

        Ok(root)
    }

    pub fn count_commits(&self, start: Option<Oid>) -> Result<usize, GitRepositoryError> {
        let _sample = crate::perf::sample("git:walk-history");
        let start = match start {
            Some(start) => start,
            None => {
                let head = self._repository.head().map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_commit_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?;
                head.target().ok_or_else(unborn_commit_head_error)?
            }
        };
        self.commit_start(start)?;

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(start)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk.try_fold(0, |count, oid| {
            oid.map(|_| count + 1)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))
        })
    }

    pub fn blame<P: AsRef<Path>>(
        &self,
        path: P,
        revision: Option<Oid>,
    ) -> Result<Vec<GitBlameEntry>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:blame");
        let path = path.as_ref();
        let path_string = path
            .to_str()
            .ok_or(GitRepositoryError::NonUtf8Path)?
            .to_owned();
        let revision = match revision {
            Some(revision) => revision,
            None => self
                ._repository
                .head()
                .map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_blame_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?
                .target()
                .ok_or_else(unborn_blame_head_error)?,
        };
        let object = self
            ._repository
            .find_object(revision, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(revision)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(revision));
        }

        let commit = self
            ._repository
            .find_commit(revision)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let entry = match tree.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(missing_blame_path_error(&path_string));
            }
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        };
        if entry.kind() != Some(git2::ObjectType::Blob) {
            return Err(non_blob_object_error(entry.id()));
        }
        let blob = self
            ._repository
            .find_blob(entry.id())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut options = git2::BlameOptions::new();
        options.newest_commit(revision);
        let blame = self
            ._repository
            .blame_file(path, Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let blame = blame
            .blame_buffer(blob.content())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = Vec::new();
        for hunk in blame.iter() {
            let commit = self
                ._repository
                .find_commit(hunk.final_commit_id())
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let author = signature_value(hunk.final_commit_id(), "author", &commit.author())?;
            let summary = commit_summary(&commit)?;
            for line in hunk.final_start_line()..hunk.final_start_line() + hunk.lines_in_hunk() {
                entries.push(GitBlameEntry {
                    line,
                    commit: hunk.final_commit_id(),
                    author: author.clone(),
                    summary: summary.clone(),
                });
            }
        }
        Ok(entries)
    }

    pub fn blame_buffer<P: AsRef<Path>>(
        &self,
        path: P,
        revision: Option<Oid>,
        content: &[u8],
    ) -> Result<Vec<GitBlameEntry>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:blame");
        let path = path.as_ref();
        let path_string = path
            .to_str()
            .ok_or(GitRepositoryError::NonUtf8Path)?
            .to_owned();
        let revision = match revision {
            Some(revision) => revision,
            None => self
                ._repository
                .head()
                .map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_blame_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?
                .target()
                .ok_or_else(unborn_blame_head_error)?,
        };
        let object = self
            ._repository
            .find_object(revision, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(revision)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(revision));
        }

        let commit = self
            ._repository
            .find_commit(revision)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let entry = match tree.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(missing_blame_path_error(&path_string));
            }
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        };
        if entry.kind() != Some(git2::ObjectType::Blob) {
            return Err(non_blob_object_error(entry.id()));
        }
        let mut options = git2::BlameOptions::new();
        options.newest_commit(revision);
        let blame = self
            ._repository
            .blame_file(path, Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let blame = blame
            .blame_buffer(content)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = Vec::new();
        for hunk in blame.iter() {
            let (author, summary) = if hunk.final_commit_id().is_zero() {
                (
                    GitSignature::default(),
                    hunk.summary()
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                        .unwrap_or_default()
                        .to_owned(),
                )
            } else {
                let commit = self
                    ._repository
                    .find_commit(hunk.final_commit_id())
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                let author_signature = commit.author();
                let author = signature_value(hunk.final_commit_id(), "author", &author_signature)?;
                let summary = commit_summary(&commit)?;
                (author, summary)
            };
            for line in hunk.final_start_line()..hunk.final_start_line() + hunk.lines_in_hunk() {
                entries.push(GitBlameEntry {
                    line,
                    commit: hunk.final_commit_id(),
                    author: author.clone(),
                    summary: summary.clone(),
                });
            }
        }
        Ok(entries)
    }

    pub fn list_tree_prefix(
        &self,
        commit: Oid,
        prefix: Option<&str>,
        direct_children_only: bool,
    ) -> Result<Vec<GitTreeEntry>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:list-tree");
        let object = self
            ._repository
            .find_object(commit, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(commit)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(commit));
        }

        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let root_tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let clean_prefix = prefix
            .map(|value| value.trim_matches('/'))
            .filter(|value| !value.is_empty());

        let (walk_prefix, subtree) = match clean_prefix {
            None => (String::new(), root_tree),
            Some(prefix_path) => match root_tree.get_path(Path::new(prefix_path)) {
                Ok(entry) if entry.kind() == Some(git2::ObjectType::Tree) => {
                    let subtree = self
                        ._repository
                        .find_tree(entry.id())
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    (format!("{prefix_path}/"), subtree)
                }
                Ok(entry) => {
                    return Ok(vec![GitTreeEntry {
                        path: prefix_path.to_owned(),
                        oid: entry.id(),
                        mode: entry.filemode(),
                        kind: entry.kind(),
                    }]);
                }
                Err(error) if error.code() == ErrorCode::NotFound => return Ok(Vec::new()),
                Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
            },
        };

        let mut entries = Vec::new();
        if direct_children_only {
            for entry in subtree.iter() {
                let name = entry.name().map_err(|_| GitRepositoryError::NonUtf8Path)?;
                entries.push(GitTreeEntry {
                    path: format!("{walk_prefix}{name}"),
                    oid: entry.id(),
                    mode: entry.filemode(),
                    kind: entry.kind(),
                });
            }
        } else {
            let mut path_error = None;
            let walk_result = subtree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
                let name = match entry.name() {
                    Ok(name) => name,
                    Err(_) => {
                        path_error = Some(GitRepositoryError::NonUtf8Path);
                        return git2::TreeWalkResult::Abort;
                    }
                };
                entries.push(GitTreeEntry {
                    path: format!("{walk_prefix}{root}{name}"),
                    oid: entry.id(),
                    mode: entry.filemode(),
                    kind: entry.kind(),
                });
                git2::TreeWalkResult::Ok
            });
            if let Some(error) = path_error {
                return Err(error);
            }
            walk_result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        }
        entries.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(entries)
    }

    pub fn tree_contains_paths(
        &self,
        commit: Oid,
        paths: &[&str],
    ) -> Result<BTreeSet<String>, GitRepositoryError> {
        let mut found = BTreeSet::new();
        if paths.is_empty() {
            return Ok(found);
        }
        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for path in paths {
            match tree.get_path(Path::new(path)) {
                Ok(entry) if entry.kind() == Some(git2::ObjectType::Blob) => {
                    found.insert((*path).to_owned());
                }
                Ok(_) => {}
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
            }
        }
        Ok(found)
    }

    pub(crate) fn file_histories_batch(
        &self,
        paths: &[String],
        limit: usize,
        search: Option<&str>,
    ) -> Result<Vec<Vec<GitFileHistoryRevision>>, GitRepositoryError> {
        let _sample = crate::perf::sample("git:walk-history");
        if search == Some("") {
            return Err(file_history_error("search text must not be empty"));
        }
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        if limit == 0 {
            return Ok((0..paths.len()).map(|_| Vec::new()).collect());
        }

        let mut unique_paths: Vec<&str> = Vec::new();
        let mut unique_index: BTreeMap<&str, usize> = BTreeMap::new();
        let mut path_to_unique: Vec<usize> = Vec::with_capacity(paths.len());
        for path in paths {
            let index = if let Some(&existing) = unique_index.get(path.as_str()) {
                existing
            } else {
                let next = unique_paths.len();
                unique_paths.push(path.as_str());
                unique_index.insert(path.as_str(), next);
                next
            };
            path_to_unique.push(index);
        }

        let head = self.head_commit()?;
        let mut active_commits: BTreeMap<Oid, Vec<(usize, Vec<String>)>> = BTreeMap::from([(
            head,
            unique_paths
                .iter()
                .enumerate()
                .map(|(index, path)| (index, vec![(*path).to_owned()]))
                .collect(),
        )]);
        let mut walk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        walk.set_sorting(Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        walk.push(head)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let mut revisions: Vec<Vec<GitFileHistoryRevision>> =
            (0..unique_paths.len()).map(|_| Vec::new()).collect();
        let mut remaining_targets = unique_paths.len();

        for oid in walk {
            if remaining_targets == 0 {
                break;
            }
            let oid = oid.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let Some(raw_entries) = active_commits.remove(&oid) else {
                continue;
            };
            let mut merged_targets: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
            for (target_index, target_paths) in raw_entries {
                if revisions[target_index].len() >= limit {
                    continue;
                }
                merged_targets
                    .entry(target_index)
                    .or_default()
                    .extend(target_paths);
            }
            if merged_targets.is_empty() {
                continue;
            }

            let commit = self.commit_start(oid)?;
            let new_tree = commit
                .tree()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let parent_commits: Vec<git2::Commit<'_>> = commit.parents().collect();
            let mut parent_trees: Vec<git2::Tree<'_>> = Vec::with_capacity(parent_commits.len());
            for parent in &parent_commits {
                parent_trees.push(
                    parent
                        .tree()
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?,
                );
            }

            let mut new_cache = TreeDirCache::new(&self._repository, &new_tree);
            let mut parent_caches: Vec<TreeDirCache<'_>> = parent_trees
                .iter()
                .map(|tree| TreeDirCache::new(&self._repository, tree))
                .collect();
            let mut parent_diffs: Vec<Option<git2::Diff<'_>>> =
                (0..parent_trees.len()).map(|_| None).collect();
            let mut root_diff: Option<git2::Diff<'_>> = None;
            let mut commit_val: Option<GitCommit> = None;

            for (target_index, target_paths) in merged_targets {
                let mut parent_results: Vec<(Option<Oid>, bool, Vec<String>)> =
                    Vec::with_capacity(parent_commits.len().max(1));

                if parent_commits.is_empty() {
                    let mut changed = false;
                    let mut next_paths = Vec::with_capacity(target_paths.len());
                    for sel_path in &target_paths {
                        let new_meta = new_cache.entry_meta(sel_path)?;
                        match new_meta {
                            None => {
                                next_paths.push(sel_path.clone());
                            }
                            Some((new_oid, _, Some(git2::ObjectType::Blob))) => {
                                let path_changed = if let Some(needle) = search {
                                    let bytes = self.read_blob(new_oid)?;
                                    literal_occurrences(&bytes, needle.as_bytes()) != 0
                                } else {
                                    true
                                };
                                changed |= path_changed;
                                next_paths.push(sel_path.clone());
                            }
                            Some(_) => {
                                let diff = get_or_build_history_diff(
                                    &self._repository,
                                    &mut root_diff,
                                    None,
                                    &new_tree,
                                )?;
                                let (path_changed, next_path) = self.eval_history_diff_fallback(
                                    diff,
                                    commit.id(),
                                    None,
                                    sel_path,
                                    search,
                                )?;
                                changed |= path_changed;
                                next_paths.push(next_path);
                            }
                        }
                    }
                    parent_results.push((None, changed, next_paths));
                } else {
                    for (parent_index, parent_commit) in parent_commits.iter().enumerate() {
                        let parent_oid = parent_commit.id();
                        let same_root_tree = parent_trees[parent_index].id() == new_tree.id();
                        let mut changed = false;
                        let mut next_paths = Vec::with_capacity(target_paths.len());

                        for sel_path in &target_paths {
                            if same_root_tree {
                                next_paths.push(sel_path.clone());
                                continue;
                            }
                            let dir = sel_path.rsplit_once('/').map_or("", |(dir, _)| dir);
                            let old_dir_oid = parent_caches[parent_index].dir_oid(dir)?;
                            let new_dir_oid = new_cache.dir_oid(dir)?;
                            if old_dir_oid == new_dir_oid {
                                next_paths.push(sel_path.clone());
                                continue;
                            }

                            let old_meta = parent_caches[parent_index].entry_meta(sel_path)?;
                            let new_meta = new_cache.entry_meta(sel_path)?;
                            if old_meta == new_meta {
                                next_paths.push(sel_path.clone());
                                continue;
                            }

                            if let (
                                Some((old_oid, _, Some(git2::ObjectType::Blob))),
                                Some((new_oid, _, Some(git2::ObjectType::Blob))),
                            ) = (old_meta, new_meta)
                            {
                                let path_changed = if let Some(needle) = search {
                                    let old_bytes = self.read_blob(old_oid)?;
                                    let new_bytes = self.read_blob(new_oid)?;
                                    literal_occurrences(&old_bytes, needle.as_bytes())
                                        != literal_occurrences(&new_bytes, needle.as_bytes())
                                } else {
                                    true
                                };
                                changed |= path_changed;
                                next_paths.push(sel_path.clone());
                                continue;
                            }

                            let diff = get_or_build_history_diff(
                                &self._repository,
                                &mut parent_diffs[parent_index],
                                Some(&parent_trees[parent_index]),
                                &new_tree,
                            )?;
                            let (path_changed, next_path) = self.eval_history_diff_fallback(
                                diff,
                                commit.id(),
                                Some(parent_oid),
                                sel_path,
                                search,
                            )?;
                            changed |= path_changed;
                            next_paths.push(next_path);
                        }
                        parent_results.push((Some(parent_oid), changed, next_paths));
                    }
                }

                // An unchanged parent is the ancestry of the selected content, not
                // an instruction to visit unrelated changes on every merge side.
                let unchanged = parent_results.iter().position(|(_, changed, _)| !*changed);
                let changed = unchanged.is_none();
                for (index, (parent_oid, _, next_paths)) in parent_results.into_iter().enumerate() {
                    if unchanged.is_some_and(|selected| selected != index) {
                        continue;
                    }
                    if let Some(parent_oid) = parent_oid {
                        active_commits
                            .entry(parent_oid)
                            .or_default()
                            .push((target_index, next_paths));
                    }
                }
                if changed && commit.parent_count() <= 1 {
                    let value = match commit_val.as_ref() {
                        Some(existing) => existing.clone(),
                        None => {
                            let built = commit_value(&commit)?;
                            commit_val = Some(built.clone());
                            built
                        }
                    };
                    revisions[target_index].push(GitFileHistoryRevision {
                        commit: value,
                        diff: String::new(),
                    });
                    if revisions[target_index].len() == limit {
                        remaining_targets -= 1;
                    }
                }
            }
        }

        Ok(path_to_unique
            .into_iter()
            .map(|index| {
                revisions[index]
                    .iter()
                    .map(|revision| GitFileHistoryRevision {
                        commit: revision.commit.clone(),
                        diff: revision.diff.clone(),
                    })
                    .collect()
            })
            .collect())
    }

    fn eval_history_diff_fallback(
        &self,
        diff: &git2::Diff<'_>,
        commit_oid: Oid,
        parent_oid: Option<Oid>,
        sel_path: &str,
        search: Option<&str>,
    ) -> Result<(bool, String), GitRepositoryError> {
        let delta = diff.deltas().find(|delta| {
            delta.new_file().path().and_then(Path::to_str) == Some(sel_path)
                || (delta.status() == git2::Delta::Deleted
                    && delta.old_file().path().and_then(Path::to_str) == Some(sel_path))
        });
        let old_path = match delta.as_ref() {
            Some(delta) if delta.status() == git2::Delta::Added => None,
            Some(delta) => diff_path(delta.old_file().path())?,
            None => Some(sel_path.to_owned()),
        };
        let changed = if let Some(needle) = search {
            let old_oid = match (parent_oid, old_path.as_ref()) {
                (Some(parent_oid), Some(path)) => self.lookup_blob_at(parent_oid, path)?,
                _ => None,
            };
            let new_oid = self.lookup_blob_at(commit_oid, sel_path)?;
            let old = old_oid.map(|oid| self.read_blob(oid)).transpose()?;
            let new = new_oid.map(|oid| self.read_blob(oid)).transpose()?;
            literal_occurrences(old.as_deref().unwrap_or(&[]), needle.as_bytes())
                != literal_occurrences(new.as_deref().unwrap_or(&[]), needle.as_bytes())
        } else {
            delta.is_some()
        };
        Ok((changed, old_path.unwrap_or_else(|| sel_path.to_owned())))
    }

    pub(crate) fn tree_has_directory(
        &self,
        commit: Oid,
        path: &str,
    ) -> Result<bool, GitRepositoryError> {
        let clean = path.trim_matches('/');
        if clean.is_empty() {
            return Ok(true);
        }
        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        match tree.get_path(Path::new(clean)) {
            Ok(entry) => Ok(entry.kind() == Some(git2::ObjectType::Tree)),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
            Err(error) => Err(GitRepositoryError::Reference(error_details(error))),
        }
    }

    pub(crate) fn tree_prefix_has_case_collision(
        &self,
        commit: Oid,
        prefix: &str,
    ) -> Result<bool, GitRepositoryError> {
        let clean = prefix.trim_matches('/');
        if clean.is_empty() {
            return Ok(false);
        }
        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut current = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for component in clean.split('/') {
            let folded = component.to_lowercase();
            let mut match_count = 0usize;
            let mut next_tree_oid = None;
            for entry in current.iter() {
                let Ok(name) = entry.name() else {
                    continue;
                };
                if name.to_lowercase() == folded {
                    match_count += 1;
                    if match_count > 1 {
                        return Ok(true);
                    }
                    if entry.kind() == Some(git2::ObjectType::Tree) {
                        next_tree_oid = Some(entry.id());
                    }
                }
            }
            if let Some(oid) = next_tree_oid {
                current = self
                    ._repository
                    .find_tree(oid)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            } else {
                break;
            }
        }
        Ok(false)
    }
}

struct TreeDirCache<'repo> {
    repo: &'repo git2::Repository,
    root: &'repo git2::Tree<'repo>,
    dirs: BTreeMap<String, Option<git2::Tree<'repo>>>,
}

impl<'repo> TreeDirCache<'repo> {
    fn new(repo: &'repo git2::Repository, root: &'repo git2::Tree<'repo>) -> Self {
        Self {
            repo,
            root,
            dirs: BTreeMap::new(),
        }
    }

    fn dir_tree<'a>(
        &'a mut self,
        dir: &str,
    ) -> Result<Option<&'a git2::Tree<'repo>>, GitRepositoryError> {
        if dir.is_empty() {
            return Ok(Some(self.root));
        }
        if !self.dirs.contains_key(dir) {
            let loaded = match self.root.get_path(Path::new(dir)) {
                Ok(entry) if entry.kind() == Some(git2::ObjectType::Tree) => Some(
                    self.repo
                        .find_tree(entry.id())
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?,
                ),
                Ok(_) => None,
                Err(error) if error.code() == ErrorCode::NotFound => None,
                Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
            };
            self.dirs.insert(dir.to_owned(), loaded);
        }
        Ok(self.dirs.get(dir).and_then(Option::as_ref))
    }

    fn dir_oid(&mut self, dir: &str) -> Result<Option<Oid>, GitRepositoryError> {
        Ok(self.dir_tree(dir)?.map(git2::Tree::id))
    }

    fn entry_meta(
        &mut self,
        path: &str,
    ) -> Result<Option<(Oid, i32, Option<git2::ObjectType>)>, GitRepositoryError> {
        let (dir, name) = match path.rsplit_once('/') {
            Some((dir, name)) => (dir, name),
            None => ("", path),
        };
        let Some(tree) = self.dir_tree(dir)? else {
            return Ok(None);
        };
        Ok(tree
            .get_name(name)
            .map(|entry| (entry.id(), entry.filemode(), entry.kind())))
    }
}

fn get_or_build_history_diff<'repo, 'a>(
    repo: &'repo git2::Repository,
    slot: &'a mut Option<git2::Diff<'repo>>,
    old_tree: Option<&git2::Tree<'repo>>,
    new_tree: &git2::Tree<'repo>,
) -> Result<&'a git2::Diff<'repo>, GitRepositoryError> {
    if slot.is_none() {
        let mut options = DiffOptions::new();
        options
            .context_lines(0)
            .force_text(true)
            .include_typechange(true);
        let mut diff = repo
            .diff_tree_to_tree(old_tree, Some(new_tree), Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        diff.find_similar(None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        *slot = Some(diff);
    }
    slot.as_ref()
        .ok_or_else(|| file_history_error("native history diff unavailable"))
}
