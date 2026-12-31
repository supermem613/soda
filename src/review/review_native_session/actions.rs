use super::*;

impl NativeReviewSession {
    pub fn apply_merge_transaction_action(
        &mut self,
        action: NativeFileAction,
    ) -> NativeActionResult {
        if !self.supports_actions() {
            return NativeActionResult::Refused(
                "soda: merge transaction controls require a live working-set review.".to_owned(),
            );
        }
        let Some(options) = self.action_options.clone() else {
            return NativeActionResult::Refused(
                "soda: captured review source is read-only.".to_owned(),
            );
        };
        let (expected_id, is_continue) = match action {
            NativeFileAction::ContinueMerge { transaction_id } => (transaction_id, true),
            NativeFileAction::AbortMerge { transaction_id } => (transaction_id, false),
            _ => {
                return NativeActionResult::Refused(
                    "soda: expected ContinueMerge or AbortMerge action.".to_owned(),
                );
            }
        };
        let live_tx = match crate::merge::inspect_active_transaction(
            &options.workspace_dir,
            &options.wt_name,
        ) {
            Ok(Some(tx)) => tx,
            Ok(None) => {
                return NativeActionResult::Refused(
                    "soda: no active merge transaction is in progress.".to_owned(),
                );
            }
            Err(error) => return NativeActionResult::Failed(error.to_string()),
        };
        if live_tx.id != expected_id {
            return NativeActionResult::Refused(
                "soda: active merge transaction changed; refresh and retry.".to_owned(),
            );
        }
        if is_continue {
            let conflicts = match crate::conflicts::read_carried_conflicts(
                &crate::workspace_paths::WorkspacePaths::new(&options.workspace_dir)
                    .conflicts_path(&options.wt_name),
            ) {
                Ok(conflicts) => conflicts,
                Err(error) => return NativeActionResult::Failed(error.to_string()),
            };
            if !conflicts.is_empty() {
                return NativeActionResult::Refused(format!(
                    "soda: cannot continue merge; {} unresolved conflict(s) remain.",
                    conflicts.len()
                ));
            }
        }
        let result = if is_continue {
            crate::merge::run_continue_guarded(&options.repo_root, &expected_id)
        } else {
            crate::merge::run_abort_guarded(&options.repo_root, &expected_id)
        };
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                return match error {
                    crate::merge::MergeError::Invalid(message) => {
                        NativeActionResult::Refused(format!("soda: {message}"))
                    }
                    crate::merge::MergeError::Failed(message)
                        if message.contains("no merge in progress")
                            || message.contains("unresolved conflicts remain")
                            || message.contains("unresolved index stages remain")
                            || message.contains("conflict markers remain") =>
                    {
                        NativeActionResult::Refused(format!("soda: {message}"))
                    }
                    crate::merge::MergeError::Failed(message) => {
                        NativeActionResult::Failed(message)
                    }
                }
            }
        };
        let message = if is_continue {
            let mut message = format!("Continued merge transaction for {}.", live_tx.target_ref);
            if let Some(next) = value[0]["next"].as_str() {
                message.push_str(&format!(" The result is not published. Run '{next}'."));
            }
            message
        } else {
            format!("Aborted merge transaction for {}.", live_tx.target_ref)
        };
        match self.refresh() {
            Ok(_) => NativeActionResult::Applied(message),
            Err(error) => NativeActionResult::AppliedRefreshError(format!(
                "{message} Native refresh failed: {error}"
            )),
        }
    }

    pub fn apply_file_action(
        &mut self,
        expected: &NativeActionContext,
        action: NativeFileAction,
    ) -> NativeActionResult {
        if matches!(
            &action,
            NativeFileAction::ContinueMerge { .. } | NativeFileAction::AbortMerge { .. }
        ) {
            let current = match self.inspect_file_actions() {
                Ok(current) => current,
                Err(error) => return NativeActionResult::Refused(error.to_string()),
            };
            if &current != expected {
                return NativeActionResult::Refused(
                    "soda: native action target changed. Refresh and confirm the current target."
                        .to_owned(),
                );
            }
            return self.apply_merge_transaction_action(action);
        }
        let current = match self.inspect_file_actions() {
            Ok(current) => current,
            Err(error) => return NativeActionResult::Refused(error.to_string()),
        };
        if &current != expected {
            return NativeActionResult::Refused(
                "soda: native action target changed. Refresh and confirm the current target."
                    .to_owned(),
            );
        }
        let resolution = matches!(
            action,
            NativeFileAction::ResolveFile { .. }
                | NativeFileAction::ResolveChunk { .. }
                | NativeFileAction::ApplyStagedResolution { .. }
        );
        if !current.merge_references.is_empty()
            && !resolution
            && action != NativeFileAction::Inspect
        {
            return NativeActionResult::Refused(
                "soda: a conflicted native file requires a merge resolution action.".to_owned(),
            );
        }
        if let NativeFileAction::ApplyStagedResolution {
            guard,
            resolved_bytes,
            resolved_chunks,
            provenance,
        } = action
        {
            let Some(live_staged) = current.staged_conflict.as_ref() else {
                return NativeActionResult::Refused(
                    "soda: no active conflict is available for staged resolution.".to_owned(),
                );
            };
            if live_staged.guard != guard {
                return NativeActionResult::Refused(
                    "soda: staged conflict draft is stale; refresh and re-stage before applying."
                        .to_owned(),
                );
            }
            let Some(options) = self.action_options.clone() else {
                return NativeActionResult::Refused(
                    "soda: captured review source is read-only.".to_owned(),
                );
            };
            let input = crate::resolve::StagedResolutionInput {
                file: current.file.clone(),
                guard: crate::resolve::StagedConflictGuard {
                    conflict_fingerprint: guard.conflict_fingerprint,
                    decisions_fingerprint: guard.decisions_fingerprint,
                    expected_worktree_sha256: guard.expected_worktree_sha256,
                    expected_unresolved_chunks: guard.expected_unresolved_chunks,
                },
                resolved_bytes,
                resolved_chunks,
                provenance,
            };
            if let Err(error) = crate::resolve::apply_staged_resolution(&options.repo_root, &input)
            {
                return match error {
                    crate::resolve::ResolveError::Invalid(message) => {
                        NativeActionResult::Refused(message)
                    }
                    crate::resolve::ResolveError::Failed(message) => {
                        NativeActionResult::Failed(message)
                    }
                };
            }
            let applied = format!("Staged conflict resolution applied for {}.", current.file);
            return match self.refresh() {
                Ok(_) => NativeActionResult::Applied(applied),
                Err(error) => NativeActionResult::AppliedRefreshError(format!(
                    "{applied} Review refresh failed: {error}"
                )),
            };
        }
        if let NativeFileAction::RevertChunk {
            old_start,
            old_end,
            new_start,
            new_end,
        } = action
        {
            let patched = match splice_chunk_revert(
                &current.old_content,
                &current.new_content,
                old_start,
                old_end,
                new_start,
                new_end,
            ) {
                Ok(patched) => patched,
                Err(message) => return NativeActionResult::Refused(message),
            };
            let Some(options) = self.action_options.clone() else {
                return NativeActionResult::Refused(
                    "soda: captured review source is read-only.".to_owned(),
                );
            };
            let app = crate::review_app::ReviewApp::new(
                options,
                ReviewActiveSource::PendingChangelist(current.changelist),
            );
            let result = if patched == current.old_content {
                app.apply(&json!({ "action": "revert", "files": [current.file] }))
            } else {
                app.revert_chunk(&current.file, &current.new_content, &patched)
            };
            if let Err(error) = result {
                return NativeActionResult::Failed(error);
            }
            let applied = "Chunk revert applied.".to_owned();
            return match self.refresh() {
                Ok(_) => NativeActionResult::Applied(applied),
                Err(error) => NativeActionResult::AppliedRefreshError(format!(
                    "{applied} Review refresh failed: {error}"
                )),
            };
        }
        let (payload, applied) = match action {
            NativeFileAction::Inspect => return NativeActionResult::Available(Box::new(current)),
            NativeFileAction::Assign { changelist, files } => {
                let mut target_files = Vec::new();
                for candidate in files {
                    if !target_files.contains(&candidate) {
                        target_files.push(candidate);
                    }
                }
                if target_files.is_empty() {
                    target_files.push(current.file.clone());
                }
                let missing = target_files.iter().any(|candidate| {
                    candidate != &current.file
                        && !current
                            .assignable_files
                            .iter()
                            .any(|entry| &entry.path == candidate)
                });
                if missing {
                    return NativeActionResult::Refused(
                        "soda: one or more selected files are no longer in the review working set. Refresh before acting."
                            .to_owned(),
                    );
                }
                let applied = if target_files.len() == 1 {
                    format!("File assignment to [{changelist}] applied.")
                } else {
                    format!("Assigned {} files to [{changelist}].", target_files.len())
                };
                (
                    json!({ "action": "assign", "cl": changelist, "files": target_files }),
                    applied,
                )
            }
            NativeFileAction::Revert => (
                json!({ "action": "revert", "files": [current.file] }),
                "File revert applied.".to_owned(),
            ),
            NativeFileAction::RevertChunk { .. } => {
                unreachable!("chunk revert handled above")
            }
            NativeFileAction::Chunk { changelist, line } => (
                json!({ "action": "chunk", "file": current.file, "cl": changelist, "line": line }),
                format!("Chunk assignment at worktree line {line} to [{changelist}] applied."),
            ),
            NativeFileAction::RevertChangelist => (
                json!({ "action": "revertCl", "cl": current.changelist }),
                format!("Changelist [{}] revert applied.", current.changelist),
            ),
            NativeFileAction::SubmitChangelist => (
                json!({ "action": "submitCl", "cl": current.changelist }),
                format!("Changelist [{}] submit applied.", current.changelist),
            ),
            NativeFileAction::ResolveFile { reference } => {
                if !current
                    .merge_references
                    .iter()
                    .any(|side| side.reference == reference)
                {
                    return NativeActionResult::Refused(
                        "soda: selected native merge reference is unavailable.".to_owned(),
                    );
                }
                (
                    json!({"action":"resolveTakeRef","path":current.file,"ref":reference}),
                    format!("File reference [{reference}] resolution applied."),
                )
            }
            NativeFileAction::ResolveChunk { reference, chunk } => {
                if !current.merge_chunks.iter().any(|entry| {
                    entry.id == chunk && entry.sides.iter().any(|side| side.reference == reference)
                }) {
                    return NativeActionResult::Refused(
                        "soda: selected native canonical chunk or reference is unavailable."
                            .to_owned(),
                    );
                }
                (
                    json!({"action":"resolveTakeChunk","path":current.file,"ref":reference,"chunk":chunk}),
                    format!("Chunk [{chunk}] reference [{reference}] resolution applied."),
                )
            }
            NativeFileAction::ApplyStagedResolution { .. }
            | NativeFileAction::ContinueMerge { .. }
            | NativeFileAction::AbortMerge { .. } => {
                unreachable!("staged and merge transaction actions handled above")
            }
        };
        let Some(options) = self.action_options.clone() else {
            return NativeActionResult::Refused(
                "soda: captured review source is read-only.".to_owned(),
            );
        };
        let app = crate::review_app::ReviewApp::new(
            options,
            ReviewActiveSource::PendingChangelist(current.changelist),
        );
        if let Err(error) = app.apply(&payload) {
            return NativeActionResult::Failed(error);
        }
        match self.refresh() {
            Ok(_) => NativeActionResult::Applied(applied),
            Err(error) => NativeActionResult::AppliedRefreshError(format!(
                "{applied} Review refresh failed: {error}"
            )),
        }
    }

    pub fn repo_root(&self) -> Option<&Path> {
        self.providers.as_ref().map(ReviewProviders::repo_root)
    }

    pub fn workspace_dir(&self) -> Option<&Path> {
        self.providers.as_ref().map(ReviewProviders::workspace_dir)
    }

    pub fn pending_path(&self) -> Option<PathBuf> {
        self.providers.as_ref().map(ReviewProviders::pending_path)
    }

    pub fn git_dirs(&self) -> Result<(PathBuf, PathBuf), NativeReviewSessionError> {
        self.providers
            .as_ref()
            .ok_or_else(|| {
                NativeReviewSessionError::new("soda: captured native vdiff has no live providers.")
            })?
            .git_dirs()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))
    }

    pub fn snapshot(&self) -> NativeReviewSnapshot {
        NativeReviewSnapshot {
            generation: self.generation,
            binding_revision: self.binding_revision,
            inventory_revision: self.inventory_revision,
            live: self.live.snapshot(),
            session_id: None,
            capabilities: Vec::new(),
            files: self.files.clone(),
            sources: self.sources.clone(),
            selected: self.selected.clone(),
            loading: self.loading,
            error: self.error.clone(),
            bound_history_oid: self.bound_history_oid.clone(),
            source_identity: self.source_identity.clone(),
            pending_history_oid: self.pending_history_oid.clone(),
            history_selector: self.history_selector,
        }
    }

    pub fn refresh_history_catalogue(&mut self) -> Result<bool, NativeReviewSessionError> {
        if !self.history_selector {
            return Ok(false);
        }
        let providers = self.providers.as_ref().ok_or_else(|| {
            NativeReviewSessionError::new("captured native vdiff has no history catalogue")
        })?;
        let sources = providers
            .get_sources()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
            .unwrap_or_default();
        if sources == self.sources {
            return Ok(false);
        }
        self.sources = sources;
        Ok(true)
    }

    pub fn hydrate_selected(
        &self,
        generation: u64,
    ) -> Result<Option<Value>, NativeReviewSessionError> {
        if generation != self.generation {
            return Ok(None);
        }
        let Some((path, cl)) = self.selected.as_ref() else {
            return Ok(None);
        };
        self.read_file_body(path, cl)
    }

    pub(super) fn read_file_body(
        &self,
        path: &str,
        cl: &str,
    ) -> Result<Option<Value>, NativeReviewSessionError> {
        if matches!(self.source_identity, SourceIdentity::Sidequest { .. }) {
            return Ok(file_record(&self.records, path, cl)
                .cloned()
                .map(Value::Object));
        }
        let Some(providers) = self.providers.as_ref() else {
            return Ok(None);
        };
        if self.bound_history_oid.as_deref() == Some(cl) {
            if let Some((oid, accepted_path, body)) = self.accepted_selected_body.as_ref() {
                if oid == cl && accepted_path == path {
                    return Ok(Some(Value::Object(body.clone())));
                }
            }
            let records = providers
                .native_history_load(cl, Some(path), false)
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
            if let Some(mut record) = records.into_iter().find(|record| {
                record.get("kind") == Some(&Value::String("file".to_owned()))
                    && record.get("path").and_then(Value::as_str) == Some(path)
            }) {
                fill_missing_history_text(&mut record);
                return Ok(Some(Value::Object(record)));
            }
            return Ok(file_record(&self.records, path, cl)
                .cloned()
                .map(Value::Object));
        }
        if self.bound_history_oid.is_none() && self.source_identity == SourceIdentity::WorkingSet {
            if let Some((accepted_cl, accepted_path, body)) = self.accepted_selected_body.as_ref() {
                if accepted_cl == cl && accepted_path == path {
                    return Ok(Some(Value::Object(body.clone())));
                }
            }
        }
        if let Some(records) = providers
            .get_file(path, cl)
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
        {
            if let Some(record) = records
                .into_iter()
                .find(|record| record.get("kind") == Some(&Value::String("file".to_owned())))
            {
                return Ok(Some(Value::Object(record)));
            }
        }
        Ok(file_record(&self.records, path, cl)
            .cloned()
            .map(Value::Object))
    }

    pub fn select_file(&mut self, path: &str, cl: Option<&str>) -> bool {
        let selected = self
            .files
            .iter()
            .find(|file| file.path == path && cl.is_none_or(|changelist| file.cl == changelist));
        if let Some(file) = selected {
            self.selected = Some((file.path.clone(), file.cl.clone()));
            true
        } else {
            false
        }
    }

    pub fn select_sidequest_source(&mut self, name: &str) -> Result<(), NativeReviewSessionError> {
        let identity = SourceIdentity::Sidequest {
            name: name.to_owned(),
        };
        if !self.history_selector
            || !self
                .sources
                .iter()
                .any(|source| SourceIdentity::from_catalogue_id(&source.id) == identity)
        {
            return Err(NativeReviewSessionError::new(format!(
                "sidequest {name} is not available"
            )));
        }
        let providers = self
            .providers
            .as_ref()
            .ok_or_else(|| NativeReviewSessionError::new("no live source"))?;
        let records = providers
            .sidequest_records(name)
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?;
        self.advance_source_request()?;
        self.prepared_restore = Some(PreparedWorkingSet {
            records,
            selected_body: None,
            binding_revision: self.binding_revision,
            inventory_revision: self.inventory_revision,
        });
        self.commit_prepared_source(identity)
    }

    pub fn select_history_source(&mut self, oid: &str) -> Result<(), NativeReviewSessionError> {
        self.request_history_source(oid)?;
        self.authorize_pending_history_source()
    }

    pub fn request_history_source(&mut self, oid: &str) -> Result<(), NativeReviewSessionError> {
        self.advertised_history_oid(oid)?;
        self.advance_source_request()?;
        self.pending_history_oid = Some(oid.to_owned());
        self.prepared_restore = None;
        self.prepared_refresh = None;
        Ok(())
    }

    pub fn request_working_set_source(&mut self) -> Result<(), NativeReviewSessionError> {
        self.advance_source_request()
    }

    fn advance_source_request(&mut self) -> Result<(), NativeReviewSessionError> {
        self.source_request_revision = self
            .source_request_revision
            .checked_add(1)
            .ok_or_else(|| NativeReviewSessionError::new("source request revision exhausted"))?;
        Ok(())
    }

    pub fn source_owner_matches(
        &self,
        identity: &SourceIdentity,
        binding_revision: u64,
        inventory_revision: u64,
    ) -> bool {
        *identity != SourceIdentity::Unspecified
            && identity == &self.source_identity
            && binding_revision == self.binding_revision
            && inventory_revision == self.inventory_revision
    }

    pub fn prepared_history_oid(&self) -> Option<&str> {
        self.prepared_history
            .as_ref()
            .map(|prepared| prepared.oid.as_str())
    }

    pub fn select_source_file(
        &mut self,
        source_id: Option<&str>,
        path: &str,
        cl: Option<&str>,
        generation: u64,
    ) -> Result<(), NativeReviewSessionError> {
        let identity = source_id
            .map(|oid| SourceIdentity::History {
                oid: oid.to_owned(),
            })
            .unwrap_or(SourceIdentity::Unspecified);
        let binding_revision = self.binding_revision;
        let inventory_revision = self.inventory_revision;
        self.select_source_file_with_identity(
            identity,
            path,
            cl,
            binding_revision,
            inventory_revision,
            generation,
        )?;
        Ok(())
    }

    pub fn select_source_file_with_identity(
        &mut self,
        source_identity: SourceIdentity,
        path: &str,
        cl: Option<&str>,
        binding_revision: u64,
        inventory_revision: u64,
        generation: u64,
    ) -> Result<SourceSelectionOutcome, NativeReviewSessionError> {
        if generation == 0 {
            return Err(NativeReviewSessionError::new(
                "live viewer requires a generation-bound snapshot",
            ));
        }
        if source_identity == SourceIdentity::Unspecified
            || source_identity != self.source_identity
            || binding_revision != self.binding_revision
            || inventory_revision != self.inventory_revision
            || generation < self.generation
        {
            return Ok(SourceSelectionOutcome::Superseded);
        }
        if !self.select_file(path, cl) {
            return Err(NativeReviewSessionError::new(format!(
                "soda: native vdiff has no open file '{path}'."
            )));
        }
        self.generation = generation;
        self.prepared_history = None;
        self.prepared_restore = None;
        self.prepared_refresh = None;
        Ok(SourceSelectionOutcome::Applied)
    }

    pub fn prepare_pending_history_source(&mut self) -> Result<(), NativeReviewSessionError> {
        if self.prepared_history.as_ref().is_some_and(|prepared| {
            Some(prepared.oid.as_str()) != self.pending_history_oid.as_deref()
                || prepared.binding_revision != self.binding_revision
                || prepared.inventory_revision != self.inventory_revision
        }) {
            self.prepared_history = None;
        }
        if self.prepared_history.is_some() {
            return Ok(());
        }
        let Some(oid) = self.pending_history_oid.clone() else {
            return Ok(());
        };
        let prepared = (|| {
            let providers = self.providers.as_ref().ok_or_else(|| {
                NativeReviewSessionError::new("soda: captured native vdiff has no live providers.")
            })?;
            let records = load_history_records(providers, &oid)?;
            let (selected_path, selected_body) = prepare_history_selected_body(
                providers,
                &oid,
                &records,
                self.selected.as_ref().map(|(path, _)| path.as_str()),
            )?;
            Ok::<_, NativeReviewSessionError>(PreparedHistory {
                oid: oid.clone(),
                records,
                selected_path,
                selected_body,
                binding_revision: self.binding_revision,
                inventory_revision: self.inventory_revision,
            })
        })();
        match prepared {
            Ok(prepared) => {
                self.prepared_history = Some(prepared);
                self.prepared_restore = None;
                self.prepared_refresh = None;
            }
            Err(error) => {
                self.error = Some(error.to_string());
                self.pending_history_oid = None;
                self.loading = false;
                return Err(error);
            }
        }
        Ok(())
    }

    pub fn commit_prepared_history_source(&mut self) -> Result<(), NativeReviewSessionError> {
        let Some(prepared) = self.prepared_history.take() else {
            return Ok(());
        };
        if prepared.binding_revision != self.binding_revision
            || prepared.inventory_revision != self.inventory_revision
        {
            self.prepared_history = Some(prepared);
            return Err(NativeReviewSessionError::new(
                "soda: native vdiff history candidate was superseded before commit.",
            ));
        }
        let next_generation = self.generation.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer requires a generation-bound snapshot")
        })?;
        let next_binding_revision = self.binding_revision.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer source binding revision exhausted")
        })?;
        let next_inventory_revision = self.inventory_revision.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer inventory revision exhausted")
        })?;
        self.generation = next_generation;
        self.binding_revision = next_binding_revision;
        self.inventory_revision = next_inventory_revision;
        self.accepted_selected_body = Some((
            prepared.oid.clone(),
            prepared.selected_path.clone(),
            prepared.selected_body.clone(),
        ));
        self.selected = (!prepared.selected_path.is_empty())
            .then(|| (prepared.selected_path.clone(), prepared.oid.clone()));
        self.adopt_bound_history_state(&prepared.oid, prepared.records);
        self.source_identity = SourceIdentity::History {
            oid: prepared.oid.clone(),
        };
        if self.pending_history_oid.as_deref() == Some(prepared.oid.as_str()) {
            self.pending_history_oid = None;
        }
        self.prepared_restore = None;
        self.prepared_refresh = None;
        self.loading = false;
        self.error = None;
        Ok(())
    }

    pub fn authorize_pending_history_source(&mut self) -> Result<(), NativeReviewSessionError> {
        self.prepare_pending_history_source()?;
        self.commit_prepared_history_source()
    }

    pub fn restore_history_working_set(&mut self) -> Result<(), NativeReviewSessionError> {
        self.prepare_restore_working_set()?;
        self.commit_prepared_working_set()
    }

    pub fn prepare_restore_working_set(&mut self) -> Result<(), NativeReviewSessionError> {
        let Some(providers) = self.providers.as_ref() else {
            return Err(NativeReviewSessionError::new(
                "soda: captured native vdiff has no live providers.",
            ));
        };
        let records = load_manifest(providers)?;
        let selected_body = prepare_working_set_selected_body(
            providers,
            &records,
            self.selected
                .as_ref()
                .map(|(path, cl)| (path.as_str(), cl.as_str())),
        )?;
        self.prepared_restore = Some(PreparedWorkingSet {
            records,
            selected_body,
            binding_revision: self.binding_revision,
            inventory_revision: self.inventory_revision,
        });
        self.prepared_history = None;
        self.prepared_refresh = None;
        Ok(())
    }

    pub fn commit_prepared_working_set(&mut self) -> Result<(), NativeReviewSessionError> {
        self.commit_prepared_source(SourceIdentity::WorkingSet)
    }

    fn commit_prepared_source(
        &mut self,
        identity: SourceIdentity,
    ) -> Result<(), NativeReviewSessionError> {
        let Some(prepared) = self.prepared_restore.take() else {
            return Ok(());
        };
        if prepared.binding_revision != self.binding_revision
            || prepared.inventory_revision != self.inventory_revision
        {
            self.prepared_restore = Some(prepared);
            return Err(NativeReviewSessionError::new(
                "soda: native vdiff working-set candidate was superseded before commit.",
            ));
        }
        let next_generation = self.generation.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer requires a generation-bound snapshot")
        })?;
        let next_binding_revision = self.binding_revision.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer source binding revision exhausted")
        })?;
        let next_inventory_revision = self.inventory_revision.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer inventory revision exhausted")
        })?;
        self.generation = next_generation;
        self.binding_revision = next_binding_revision;
        self.inventory_revision = next_inventory_revision;
        self.pending_history_oid = None;
        self.prepared_history = None;
        self.prepared_refresh = None;
        self.bound_history_oid = None;
        self.source_identity = identity;
        self.records = prepared.records;
        self.files = inventory_files(&self.records);
        self.install_selected_body(typed_selected_body(prepared.selected_body));
        self.loading = false;
        self.error = None;
        Ok(())
    }

    fn advertised_history_oid(&self, oid: &str) -> Result<(), NativeReviewSessionError> {
        let Some(providers) = self.providers.as_ref() else {
            return Err(NativeReviewSessionError::new(
                "soda: captured native vdiff has no live providers.",
            ));
        };
        let sources = providers
            .get_sources()
            .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
            .unwrap_or_default();
        if sources.iter().any(|source| {
            source.id == oid
                && matches!(
                    SourceIdentity::from_catalogue_id(oid),
                    SourceIdentity::History { .. }
                )
        }) {
            Ok(())
        } else {
            Err(NativeReviewSessionError::new(format!(
                "soda: native vdiff has no advertised history source '{oid}'."
            )))
        }
    }

    pub fn select_generation(
        &mut self,
        path: &str,
        cl: Option<&str>,
        generation: u64,
    ) -> Result<(), NativeReviewSessionError> {
        if generation == 0 {
            return Err(NativeReviewSessionError::new(
                "live viewer requires a generation-bound snapshot",
            ));
        }
        if generation < self.generation {
            return Ok(());
        }
        if !self.select_file(path, cl) {
            return Err(NativeReviewSessionError::new(format!(
                "soda: native vdiff has no open file '{path}'."
            )));
        }
        self.generation = generation;
        self.prepared_history = None;
        self.prepared_restore = None;
        self.prepared_refresh = None;
        Ok(())
    }

    pub fn refresh(&mut self) -> Result<NativeReviewSnapshot, NativeReviewSessionError> {
        self.prepare_refresh()?;
        self.commit_prepared_refresh()?;
        Ok(self.snapshot())
    }

    pub fn prepare_refresh(&mut self) -> Result<(), NativeReviewSessionError> {
        let Some(providers) = self.providers.as_ref() else {
            return Err(NativeReviewSessionError::new(
                "soda: captured native vdiff has no live providers.",
            ));
        };
        self.live.begin_refresh();
        self.loading = true;
        self.error = None;
        let prepared = (|| {
            let history_oid = self.bound_history_oid.clone();
            let records = match history_oid.as_deref() {
                Some(oid) => load_history_records(providers, oid)?,
                None if matches!(self.source_identity, SourceIdentity::Sidequest { .. }) => {
                    self.reload_sidequest()?
                }
                None => load_manifest(providers)?,
            };
            let sources = providers
                .get_sources()
                .map_err(|error| NativeReviewSessionError::new(error.to_string()))?
                .unwrap_or_default();
            let selected_body = if let Some(oid) = history_oid.as_deref() {
                let (path, body) = prepare_history_selected_body(
                    providers,
                    oid,
                    &records,
                    self.selected.as_ref().map(|(path, _)| path.as_str()),
                )?;
                Some((path, oid.to_owned(), body))
            } else if matches!(self.source_identity, SourceIdentity::Sidequest { .. }) {
                None
            } else {
                prepare_working_set_selected_body(
                    providers,
                    &records,
                    self.selected
                        .as_ref()
                        .map(|(path, cl)| (path.as_str(), cl.as_str())),
                )?
            };
            Ok::<_, NativeReviewSessionError>(PreparedRefresh {
                history_oid,
                records,
                sources,
                selected_body,
                binding_revision: self.binding_revision,
                inventory_revision: self.inventory_revision,
            })
        })();
        match prepared {
            Ok(prepared) => {
                self.prepared_refresh = Some(prepared);
                self.prepared_history = None;
                self.prepared_restore = None;
                Ok(())
            }
            Err(error) => {
                self.loading = false;
                self.error = Some(error.to_string());
                self.live.end_refresh_error(error.to_string());
                Err(error)
            }
        }
    }

    pub fn commit_prepared_refresh(&mut self) -> Result<(), NativeReviewSessionError> {
        let Some(prepared) = self.prepared_refresh.take() else {
            return Ok(());
        };
        if prepared.binding_revision != self.binding_revision
            || prepared.inventory_revision != self.inventory_revision
        {
            self.prepared_refresh = Some(prepared);
            return Err(NativeReviewSessionError::new(
                "soda: native vdiff refresh candidate was superseded before commit.",
            ));
        }
        let selected_body = prepared
            .selected_body
            .as_ref()
            .map(|(path, cl, body)| (cl.clone(), path.clone(), body.clone()));
        // Journal and directory notifications can request a refresh without
        // changing any source bytes. Preserve the exact owner in that case,
        // whether viewing the working set or a bound history commit.
        if prepared.history_oid == self.bound_history_oid
            && prepared.records == self.records
            && prepared.sources == self.sources
            && selected_body == self.accepted_selected_body
            && self.error.is_none()
        {
            self.loading = false;
            self.live.end_refresh_ok(unix_millis()?);
            return Ok(());
        }
        let next_generation = self.generation.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer requires a generation-bound snapshot")
        })?;
        let next_inventory_revision = self.inventory_revision.checked_add(1).ok_or_else(|| {
            NativeReviewSessionError::new("live viewer inventory revision exhausted")
        })?;
        let refreshed_at = unix_millis()?;
        self.generation = next_generation;
        self.inventory_revision = next_inventory_revision;
        if let Some(oid) = prepared.history_oid.as_deref() {
            if let Some((path, _cl, body)) = prepared.selected_body {
                self.accepted_selected_body = Some((oid.to_owned(), path.clone(), body));
                self.selected = (!path.is_empty()).then(|| (path, oid.to_owned()));
            } else {
                self.accepted_selected_body = None;
            }
            self.adopt_bound_history_state(oid, prepared.records);
            self.source_identity = SourceIdentity::History {
                oid: oid.to_owned(),
            };
        } else {
            self.records = prepared.records;
            self.files = inventory_files(&self.records);
            self.install_selected_body(typed_selected_body(prepared.selected_body));
        }
        self.sources = prepared.sources;
        self.loading = false;
        self.error = None;
        self.live.end_refresh_ok(refreshed_at);
        self.prepared_history = None;
        self.prepared_restore = None;
        Ok(())
    }

    pub fn close(self) -> Result<(), NativeReviewSessionError> {
        Ok(())
    }

    pub(super) fn install_selected_body(
        &mut self,
        selected_body: Option<(String, String, VdiffRecord)>,
    ) {
        if let Some((path, cl, body)) = selected_body {
            if self
                .files
                .iter()
                .any(|file| file.path == path && file.cl == cl)
            {
                self.selected = Some((path.clone(), cl.clone()));
                self.accepted_selected_body = Some((cl, path, body));
                return;
            }
        }
        self.selected = self
            .selected
            .as_ref()
            .and_then(|selected| {
                self.files
                    .iter()
                    .any(|file| file.path == selected.0 && file.cl == selected.1)
                    .then(|| selected.clone())
            })
            .or_else(|| {
                self.files
                    .first()
                    .map(|file| (file.path.clone(), file.cl.clone()))
            });
        self.accepted_selected_body = None;
    }

    fn adopt_bound_history_state(&mut self, oid: &str, records: Vec<VdiffRecord>) {
        self.records = records;
        self.files = inventory_files(&self.records);
        self.selected = self
            .selected
            .as_ref()
            .and_then(|(path, _)| {
                self.files
                    .iter()
                    .any(|file| file.path == *path && file.cl == oid)
                    .then(|| (path.clone(), oid.to_owned()))
            })
            .or_else(|| {
                self.files
                    .first()
                    .map(|file| (file.path.clone(), file.cl.clone()))
            });
        self.bound_history_oid = Some(oid.to_owned());
    }
}
