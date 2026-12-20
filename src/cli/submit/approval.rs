use super::*;
use git2::Oid;
use sha2::{Digest, Sha256};

pub(super) fn failed(error: impl std::fmt::Display) -> CliCommandError {
    CliCommandError::Failed(error.to_string())
}

pub(super) fn mismatch() -> CliCommandError {
    failed("submit approval mismatch; review 'sd submit -p -n -f <file|->' again")
}

fn digest(bytes: &[u8]) -> String {
    crate::git_engine::digest_to_hex(&Sha256::digest(bytes))
}

pub(super) struct Scope {
    files: BTreeMap<String, Value>,
    included: BTreeSet<String>,
    refused: bool,
}

pub(super) fn scope(
    context: &WorkspaceContext,
    state: &PendingState,
    paths: &[String],
) -> Result<Scope, CliCommandError> {
    let mut scope = Scope {
        files: BTreeMap::new(),
        included: BTreeSet::new(),
        refused: false,
    };
    let mut opened = BTreeMap::new();
    let mut owners = BTreeMap::<_, BTreeSet<_>>::new();
    for (name, change) in &state.changelists {
        for file in &change.files {
            let path = git_relative_path(&context.repo_root, &file.workspace_path);
            let before = file
                .moved_from
                .as_deref()
                .map(|p| git_relative_path(&context.repo_root, p));
            for member in std::iter::once(&path).chain(before.iter()) {
                let key = normalize_workspace_path(member);
                owners.entry(key.clone()).or_default().insert(name.as_str());
                opened.insert(key, (file, path.clone(), before.clone()));
            }
        }
    }
    for (path, assignments) in state.chunk_ownership.iter().flatten() {
        let key = normalize_workspace_path(path.strip_prefix("//depot/").unwrap_or(path));
        owners
            .entry(key)
            .or_default()
            .extend(assignments.iter().map(|a| a.cl.as_str()));
    }
    let requested = paths.iter().collect::<BTreeSet<_>>();
    // An opened edit can already match HEAD, including after clean filters.
    let edits = opened
        .values()
        .filter(|(file, path, _)| file.action == "edit" && requested.contains(path))
        .map(|(_, path, _)| path.as_str())
        .collect::<Vec<_>>();
    let unchanged =
        crate::reconcile::phantom_dirty_paths_for_candidates(&context.repository, &edits)
            .map_err(failed)?;
    for path in paths {
        let key = normalize_workspace_path(path);
        let mut names = owners.get(&key).cloned().unwrap_or_default();
        let mut row = json!({"path": path});
        let status = if let Some((file, after, before)) = opened.get(&key) {
            row["action"] = json!(file.action);
            row["destination"] = json!(after);
            row["source"] = json!(before);
            // A move has two exact Git names even on a case-insensitive worktree.
            let complete = requested.contains(after)
                && before.as_ref().is_none_or(|old| requested.contains(old));
            for member in std::iter::once(after).chain(before.iter()) {
                if let Some(other) = owners.get(&normalize_workspace_path(member)) {
                    names.extend(other);
                }
            }
            if !complete || (path != after && Some(path) != before.as_ref()) {
                row["reason"] = json!("incomplete move or non-exact path");
                "refused"
            } else if names.iter().any(|name| *name != DEFAULT_CHANGELIST) {
                row["reason"] = json!("named changelist ownership");
                "refused"
            } else if unchanged.contains(path) {
                "unchanged"
            } else {
                scope.included.insert(after.clone());
                "included"
            }
        } else if !names.is_empty() {
            "refused"
        } else if context.repository.is_path_ignored(path).map_err(failed)? {
            "ignored"
        } else if context
            .repository
            .read_head_file_mode(path)
            .map_err(failed)?
            != crate::git_engine::GitFileMode::Missing
        {
            "unchanged"
        } else {
            row["reason"] = json!("not a submit file");
            "refused"
        };
        scope.refused |= status == "refused";
        row["status"] = json!(status);
        row["owners"] = json!(names);
        scope.files.insert(path.clone(), row);
    }
    Ok(scope)
}

impl Scope {
    pub(super) fn ready(&self) -> bool {
        !self.refused && !self.included.is_empty()
    }

    pub(super) fn includes(&self, path: &str) -> bool {
        self.included.contains(path)
    }

    pub(super) fn record(
        &mut self,
        path: &Path,
        mode: i32,
        raw: &[u8],
        clean: &[u8],
    ) -> Result<(), CliCommandError> {
        let row = self
            .files
            .get_mut(path.to_str().ok_or_else(mismatch)?)
            .ok_or_else(mismatch)?;
        row["mode"] = json!(mode);
        row["worktreeSha256"] = json!(digest(raw));
        row["sha256"] = json!(digest(clean));
        Ok(())
    }

    pub(super) fn report(
        self,
        context: &WorkspaceContext,
        head: Option<Oid>,
        destination: Option<&crate::remote_sync::PrefetchedRemoteTip>,
        endpoint_id: Option<&str>,
        tree: Option<Oid>,
    ) -> Result<Value, CliCommandError> {
        let remote = destination.ok_or_else(mismatch)?;
        let head = head.ok_or_else(mismatch)?;
        if context.repository.optional_head_commit().map_err(failed)? != Some(head) {
            return Err(failed("source HEAD mismatch during approval"));
        }
        let mut result = json!({
            "head": head.to_string(),
            "tree": tree.map(|oid| oid.to_string()),
            "remote": remote.remote,
            "remoteBranch": remote.branch,
            "destinationExists": remote.tip.is_some(),
            "remoteTip": remote.tip.map(|oid| oid.to_string()),
            "pushEndpointId": endpoint_id,
            "files": self.files.into_values().collect::<Vec<_>>(),
        });
        let token = tree.map(|_| digest(result.to_string().as_bytes()));
        result["approvalToken"] = json!(token);
        result["pushEndpoint"] = json!(remote.display_url());
        let (ahead, behind) = match remote.tip {
            Some(tip) => context.repository.ahead_behind(head, tip).map_err(failed)?,
            None => (
                crate::remote_sync::commit_count_from_root(context, head).map_err(failed)?,
                0,
            ),
        };
        result["ahead"] = json!(ahead);
        result["behind"] = json!(behind);
        Ok(result)
    }
}
