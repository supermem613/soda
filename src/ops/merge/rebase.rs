use super::*;
use crate::sidequest_registry::{
    read_global_sidequests, try_mutate_global_sidequests, SidequestEntry, SidequestMutateError,
};
use crate::transaction_markers::{ReplayPhase, SidequestReplay};

fn failed(error: impl fmt::Display) -> MergeError {
    MergeError::Failed(error.to_string())
}

fn validate_child(context: &WorkspaceContext, entry: &SidequestEntry) -> Result<(), MergeError> {
    let repo = &context.repository;
    let binding = stream::read_binding(context, &timestamp_now()?, false).map_err(failed)?;
    if entry.state != "active"
        || entry.landing.is_some()
        || entry.entry_id.is_none()
        || entry.mode() != crate::config::IntegrationMode::Rebase
        || binding.name != entry.stream
        || binding.remote.is_some()
        || binding.remote_branch.is_some()
        || binding.last_pushed_tip.is_some()
        || binding.target_ref.is_some()
        || !repo.info().detached
        || repo.info().git_dir == repo.info().common_git_dir
        || context.worktree != entry.wt_name
        || fs::canonicalize(&context.repo_root).map_err(failed)?
            != fs::canonicalize(&entry.path).map_err(failed)?
    {
        return Err(failed(
            "rebase requires the registered active unpublished sidequest",
        ));
    }
    let identity = crate::workspace_init::try_repo_identity_for_repository(repo).map_err(failed)?;
    if !identity.is_some_and(|id| {
        entry
            .repo_identity
            .as_deref()
            .is_some_and(|saved| crate::workspace_init::same_repo_identity(saved, id.as_str()))
    }) {
        return Err(failed("sidequest repository identity changed"));
    }
    Ok(())
}

pub(crate) fn preflight(
    context: &WorkspaceContext,
    entry: &SidequestEntry,
    expected: Oid,
) -> Result<(), MergeError> {
    validate_child(context, entry)?;
    assert_no_active_merge(context)?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let (conflicts, _) =
        conflicts::read_conflict_store(&paths.conflicts_path(&context.worktree)).map_err(failed)?;
    if !conflicts.conflicts.is_empty()
        || paths.unsubmit_transaction_path(&context.worktree).exists()
    {
        return Err(failed("another sidequest transaction is in progress"));
    }
    let repo = &context.repository;
    if repo.head_commit()? != expected
        || repo.resolve_reference_oid(&format!("{STREAM_REF_PREFIX}{}", entry.stream))? != expected
    {
        return Err(failed(format!(
            "sidequest HEAD does not match stream {}",
            entry.stream
        )));
    }
    let pending = context.store.read(timestamp_now()?).map_err(failed)?;
    if pending.changelists.values().any(|cl| !cl.files.is_empty())
        || !repo.staged_index_paths()?.is_empty()
        || !repo.changes_blocking_update(None)?.is_empty()
    {
        return Err(failed(format!(
            "sidequest {} has uncommitted changes",
            entry.name
        )));
    }
    Ok(())
}

pub(crate) fn sources(
    repo: &GitRepository,
    onto: Oid,
    original: Oid,
) -> Result<Vec<Oid>, MergeError> {
    let mut commits = repo.commit_range(onto, original)?;
    commits.reverse();
    for &id in &commits {
        check_source(repo, id)?.map_err(|(_, message)| failed(message))?;
    }
    Ok(commits)
}

/// Checks that a replay can keep everything in this commit. The inner error has a reason code.
pub(crate) fn check_source(
    repo: &GitRepository,
    id: Oid,
) -> Result<Result<(), (&'static str, String)>, MergeError> {
    let source = repo.replay_source(id)?;
    let [parent] = source.parent_oids.as_slice() else {
        return Ok(Err((
            "merge-commit",
            format!("cannot rebase merge or root commit {id}"),
        )));
    };
    if repo.commit_tree_id(id)? == repo.commit_tree_id(*parent)? {
        return Ok(Err((
            "empty-commit",
            format!("cannot rebase empty commit {id}"),
        )));
    }
    Ok(Ok(()))
}

pub(crate) fn start(
    entry: &SidequestEntry,
    home: &Path,
    original: Oid,
    onto: Oid,
) -> Result<Value, MergeError> {
    let (context, timestamp) = guarded_merge_context(Path::new(&entry.path))?;
    run_locked(&context, || {
        preflight(&context, entry, original)?;
        let repo = &context.repository;
        let base = parse_oid(&entry.base_sha, "sidequest base")?;
        if !repo.is_ancestor(base, original)? || !repo.is_ancestor(base, onto)? {
            return Err(failed("recorded sidequest base is no longer an ancestor"));
        }
        let commits = sources(repo, onto, original)?;
        if onto == base {
            return Ok(json!({"status":"up-to-date", "name":entry.name, "baseSha":entry.base_sha}));
        }
        if !commits.is_empty() {
            repo.require_commit_allowed()?;
        }
        repo.check_ignored_checkout_collisions(onto)?;
        let replay = SidequestReplay {
            entry_id: entry
                .entry_id
                .clone()
                .ok_or_else(|| failed("missing sidequest identity"))?,
            original_base: entry.base_sha.clone(),
            onto: onto.to_string(),
            tip: onto.to_string(),
            commit: None,
            completed: 0,
            phase: ReplayPhase::Applying,
        };
        let tx = MergeTransaction {
            version: MERGE_TRANSACTION_VERSION,
            id: Uuid::new_v4().to_string(),
            origin: "sidequest-rebase".to_owned(),
            mine_commit: original.to_string(),
            other_commit: onto.to_string(),
            base: entry.base_sha.clone(),
            partial_tree: repo.commit_tree_id(onto)?.to_string(),
            conflict_paths: Vec::new(),
            touched_paths: Vec::new(),
            resolution_paths: Vec::new(),
            source_stream: None,
            target_ref: format!("{STREAM_REF_PREFIX}{}", entry.stream),
            sidequest_name: Some(entry.name.clone()),
            publish_remote: None,
            created_at: timestamp,
            replay: Some(replay),
        };
        let mut run = Replay::load(&context, home, tx)?;
        run.save(ReplayPhase::Applying)?;
        run.advance(&commits)
    })
}

pub(super) fn resume(
    context: &WorkspaceContext,
    tx: MergeTransaction,
    abort: bool,
) -> Result<Value, MergeError> {
    let home = crate::config::platform_home_dir().map_err(failed)?;
    validate_transaction_graph(&context.repository, &tx)?;
    let mut run = Replay::load(context, &home, tx)?;
    let commits = sources(&context.repository, run.onto, run.original)?;
    if abort || run.state.phase == ReplayPhase::Aborting {
        run.rollback()?;
        return Ok(
            json!([{"status":"aborted","target":run.tx.target_ref,"restored":run.tx.accepted_paths()}]),
        );
    }
    run.advance(&commits).map(|record| json!([record]))
}

struct Replay<'a> {
    context: &'a WorkspaceContext,
    home: &'a Path,
    entry: SidequestEntry,
    tx: MergeTransaction,
    state: SidequestReplay,
    original: Oid,
    onto: Oid,
    tip: Oid,
    paths: WorkspacePaths,
}

impl<'a> Replay<'a> {
    fn load(
        context: &'a WorkspaceContext,
        home: &'a Path,
        tx: MergeTransaction,
    ) -> Result<Self, MergeError> {
        let state = tx
            .replay
            .clone()
            .ok_or_else(|| failed("missing replay checkpoint"))?;
        let name = tx
            .sidequest_name
            .as_deref()
            .ok_or_else(|| failed("missing sidequest name"))?;
        let entry = read_global_sidequests(home)
            .map_err(failed)?
            .sidequests
            .remove(name)
            .ok_or_else(|| failed("missing sidequest instance"))?;
        validate_child(context, &entry)?;
        if entry.entry_id.as_deref() != Some(&state.entry_id)
            || tx.target_ref != format!("{STREAM_REF_PREFIX}{}", entry.stream)
            || (entry.base_sha != state.original_base
                && !(state.phase == ReplayPhase::Publishing && entry.base_sha == state.onto))
        {
            return Err(failed("sidequest changed during replay"));
        }
        let original = parse_oid(&tx.mine_commit, "original child")?;
        let onto = parse_oid(&state.onto, "pinned origin")?;
        let tip = parse_oid(&state.tip, "replayed tip")?;
        let head = context.repository.head_commit()?;
        if context.repository.resolve_reference_oid(&tx.target_ref)? != head
            || (head != original && !(state.phase == ReplayPhase::Publishing && head == tip))
        {
            return Err(failed("sidequest tip changed during replay"));
        }
        Ok(Self {
            context,
            home,
            entry,
            tx,
            state,
            original,
            onto,
            tip,
            paths: WorkspacePaths::new(context.store.workspace_root()),
        })
    }

    fn save(&mut self, phase: ReplayPhase) -> Result<(), MergeError> {
        self.state.phase = phase;
        self.state.tip = self.tip.to_string();
        self.tx.replay = Some(self.state.clone());
        sidecar::write_json_atomic(
            &self.paths.merge_transaction_path(&self.context.worktree),
            &self.tx,
        )
        .map_err(failed)
    }

    fn pin(&self, oid: Oid) -> Result<(), MergeError> {
        let name = format!("refs/worktree/soda-replay/{}/{oid}", self.tx.id);
        let repo = &self.context.repository;
        match repo.resolve_reference(&name) {
            Ok(reference) if reference.target == Some(oid) => Ok(()),
            Err(e) if e.is_missing_reference() => repo
                .update_reference_cas(&name, oid, None)
                .map(|_| ())
                .map_err(failed),
            _ => Err(failed("sidequest recovery reference changed")),
        }
    }

    fn clear(&self) -> Result<(), MergeError> {
        let repo = &self.context.repository;
        for reference in
            repo.list_references(&format!("refs/worktree/soda-replay/{}/", self.tx.id))?
        {
            repo.delete_reference(&reference.name, reference.target)?;
        }
        let wt = &self.context.worktree;
        clear_state(&self.paths, wt, &self.paths.merge_transaction_path(wt))
    }

    fn restore(&self) -> Result<(), MergeError> {
        let repo = &self.context.repository;
        for path in self.tx.accepted_paths() {
            if repo.tree_path(self.original, Path::new(&path))?.is_some() {
                repo.restore_worktree_paths_at(self.original, &[path])?;
            } else {
                remove_worktree_path(&self.context.repo_root.join(path))?;
            }
        }
        conflicts::write_conflict_store(
            &self.paths.conflicts_path(&self.context.worktree),
            Vec::new(),
        )
        .map_err(failed)
    }

    fn rollback(&mut self) -> Result<(), MergeError> {
        if self.context.repository.head_commit()? != self.original {
            return Err(failed(
                "replayed checkout already published; use sd continue to finish recovery",
            ));
        }
        self.save(ReplayPhase::Aborting)?;
        self.restore()?;
        self.clear()
    }

    fn advance(&mut self, commits: &[Oid]) -> Result<Value, MergeError> {
        let repo = &self.context.repository;
        self.pin(self.original)?;
        self.pin(self.onto)?;
        if self.state.completed > commits.len()
            || (self.state.phase == ReplayPhase::Publishing
                && self.state.completed != commits.len())
            || repo.commit_range(self.onto, self.tip)?.len() != self.state.completed
        {
            return Err(failed("replay progress does not match the pinned stack"));
        }
        if self.state.phase == ReplayPhase::Restoring {
            self.restore()?;
            self.next_step()?;
        }
        while let Some(&id) = commits.get(self.state.completed) {
            let source = repo.replay_source(id)?;
            let [parent] = source.parent_oids.as_slice() else {
                return Err(failed(format!("invalid replay source {id}")));
            };
            let merge = repo.merge_commits(*parent, self.tip, id)?;
            let tree = if self.state.phase == ReplayPhase::Resolving {
                if self.state.commit != Some(id.to_string())
                    || self.tx.partial_tree != merge.partial_tree.to_string()
                {
                    return Err(failed("replay input changed while resolving conflicts"));
                }
                self.resolved_tree(merge.partial_tree)?
            } else if !merge.conflicts.is_empty() {
                return self.pause(id, *parent, merge);
            } else {
                merge.partial_tree
            };
            if tree == repo.commit_tree_id(self.tip)? {
                self.rollback()?;
                return Err(failed(format!(
                    "replay of {id} at step {} became empty; restored original sidequest",
                    self.state.completed + 1
                )));
            }
            self.tip = repo.commit_object(
                tree,
                &[self.tip],
                &source.message,
                &source.author,
                &source.committer,
            )?;
            self.pin(self.tip)?;
            self.state.completed += 1;
            if self.state.phase == ReplayPhase::Resolving {
                self.save(ReplayPhase::Restoring)?;
                self.restore()?;
            }
            self.next_step()?;
        }
        self.publish()
    }

    fn next_step(&mut self) -> Result<(), MergeError> {
        self.tx.conflict_paths.clear();
        self.tx.resolution_paths.clear();
        self.tx.touched_paths.clear();
        self.save(ReplayPhase::Applying)
    }

    fn check_conflict_paths(&self, id: Oid, merge: &GitMergeResult) -> Result<(), MergeError> {
        let repo = &self.context.repository;
        repo.ensure_clean_worktree_for_checkout(id)?;
        // Status omits ignored files. A delete/modify marker can occupy a path
        // absent from both the replayed commit and the original child tip.
        for conflict in &merge.conflicts {
            let path = &conflict.path;
            if repo.tree_path(self.original, path)?.is_some() {
                continue;
            }
            match fs::symlink_metadata(self.context.repo_root.join(path)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(failed(format!("cannot inspect {path}: {error}"))),
                Ok(_) => {
                    return Err(failed(format!(
                        "local path blocks conflict markers: {path}"
                    )))
                }
            }
        }
        Ok(())
    }

    fn pause(
        &mut self,
        id: Oid,
        parent: Oid,
        mut merge: GitMergeResult,
    ) -> Result<Value, MergeError> {
        // Check before recording paths that replay (and abort) can replace.
        if self.state.phase == ReplayPhase::Applying {
            self.check_conflict_paths(id, &merge).map_err(|error| {
                failed(format!(
                    "{error}; save local edits outside the worktree, restore the affected paths and retry `sd continue`, or use `sd abort`"
                ))
            })?;
        }
        // Your commit is always mine, although a replay puts it on top of the origin.
        merge
            .conflicts
            .iter_mut()
            .for_each(GitMergeConflict::swap_sides);
        let side = |oid: Oid, name: &str| SideRef {
            r#ref: oid.to_string(),
            name: name.to_owned(),
            kind: "commit".to_owned(),
            location: "local".to_owned(),
            commit: oid.to_string(),
            extra: BTreeMap::new(),
        };
        let mut records = merge
            .conflicts
            .iter()
            .map(|conflict| {
                conflict_record(
                    conflict,
                    side(id, &self.entry.name),
                    side(self.tip, "origin"),
                    String::new(),
                    "sidequest-refresh",
                    &self.tx.created_at,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.tx.base = parent.to_string();
        self.state.commit = Some(id.to_string());
        self.tx.partial_tree = merge.partial_tree.to_string();
        self.tx.conflict_paths = records.iter().map(|row| row.path.clone()).collect();
        self.tx.touched_paths = merge.touched_paths;
        self.save(ReplayPhase::Presenting)?;
        for (conflict, record) in merge.conflicts.iter().zip(&mut records) {
            materialize_write(
                &self.context.repo_root,
                &conflict.path,
                Some(&conflict.marker_bytes),
                conflict.mine.mode.or(conflict.other.mode),
            )?;
            record.view_flushed = Some(true);
        }
        conflicts::write_conflict_store(
            &self.paths.conflicts_path(&self.context.worktree),
            records,
        )
        .map_err(failed)?;
        self.save(ReplayPhase::Resolving)?;
        Ok(
            json!({"status":"conflicted", "name":self.entry.name, "step":self.state.completed+1,
            "commit":id.to_string(),"onto":self.state.onto,"conflicts":self.tx.conflict_paths}),
        )
    }

    fn resolved_tree(&self, partial: Oid) -> Result<Oid, MergeError> {
        let repo = &self.context.repository;
        let (store, existed) =
            conflicts::read_conflict_store(&self.paths.conflicts_path(&self.context.worktree))
                .map_err(failed)?;
        validate_transaction_state(repo, &self.tx, &store)?;
        if !existed || !store.conflicts.is_empty() || !repo.conflicted_index_paths()?.is_empty() {
            return Err(failed(
                "cannot continue; unresolved sidequest rebase conflicts remain",
            ));
        }
        let accepted = self.tx.accepted_paths();
        for path in &accepted {
            validate_resolution_mode(repo, path)?;
            if repo
                .read_worktree_bytes(Path::new(path))?
                .as_deref()
                .is_some_and(conflicts::contains_conflict_marker)
            {
                return Err(failed(format!(
                    "cannot continue; conflict markers remain in {path}"
                )));
            }
        }
        Ok(repo.replay_resolution_tree(partial, &accepted)?)
    }

    fn publish(&mut self) -> Result<Value, MergeError> {
        let repo = &self.context.repository;
        self.save(ReplayPhase::Publishing)?;
        if repo.head_commit()? == self.original {
            repo.check_ignored_checkout_collisions(self.tip)?;
            repo.checkout_reference_cas(&self.tx.target_ref, self.original, self.tip, false)?;
        }
        if repo.head_commit()? != self.tip
            || repo.resolve_reference_oid(&self.tx.target_ref)? != self.tip
        {
            return Err(failed("cannot verify replayed checkout"));
        }
        stream::record_rebased_head(
            self.context,
            &timestamp_now()?,
            &self.entry.stream,
            self.original,
            self.tip,
        )
        .map_err(failed)?;
        try_mutate_global_sidequests(self.home, |registry| {
            let current = registry
                .sidequests
                .get_mut(&self.entry.name)
                .filter(|row| row.same_instance(&self.entry) && row.base_sha == self.entry.base_sha)
                .ok_or_else(|| failed("sidequest changed before recording refresh"))?;
            current.base_sha.clone_from(&self.state.onto);
            Ok::<_, MergeError>(())
        })
        .map_err(|error| match error {
            SidequestMutateError::Store(error) => failed(error),
            SidequestMutateError::Rejected(error) => error,
        })?;
        self.clear()?;
        Ok(
            json!({"status":"refreshed","name":self.entry.name,"baseSha":self.state.onto,
            "tip":self.state.tip,"replayed":self.state.completed}),
        )
    }
}
