use super::*;

impl GitRepository {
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
        if search == Some("") {
            return Err(file_history_error("search text must not be empty"));
        }
        if limit == 0 {
            return Ok(Vec::new());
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
