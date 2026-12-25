use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use git2::ObjectType;

use crate::dpk_transform::DpkOpsError;
use crate::git_engine::GitFileMode;
use crate::workspace::normalize_workspace_path;

pub(super) struct PackPathResolver<'repo> {
    repository: &'repo git2::Repository,
    head_tree: Option<git2::Tree<'repo>>,
    head_matches: BTreeMap<String, BTreeSet<String>>,
    index_matches: BTreeMap<String, BTreeSet<String>>,
}

impl<'repo> PackPathResolver<'repo> {
    pub(super) fn build(
        repository: &'repo git2::Repository,
        requested_paths: &[String],
    ) -> Result<Self, DpkOpsError> {
        let _sample = crate::perf::sample("git:list-tree");
        let mut requested_identities = BTreeSet::new();
        let mut requested_prefixes = BTreeSet::new();
        for requested in requested_paths {
            let identity = normalize_workspace_path(requested);
            let mut prefix = identity.as_str();
            requested_prefixes.insert(prefix.to_owned());
            while let Some((parent, _)) = prefix.rsplit_once('/') {
                if !requested_prefixes.insert(parent.to_owned()) {
                    break;
                }
                prefix = parent;
            }
            requested_identities.insert(identity);
        }

        let head_tree = match repository.head() {
            Ok(head) => Some(
                head.peel_to_commit()
                    .and_then(|commit| commit.tree())
                    .map_err(|error| DpkOpsError::Failed(error.to_string()))?,
            ),
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => None,
            Err(error) => return Err(DpkOpsError::Failed(error.to_string())),
        };
        let mut head_matches: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        if let Some(tree) = head_tree.as_ref() {
            tree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
                let Ok(name) = entry.name() else {
                    return git2::TreeWalkResult::Ok;
                };
                let path = format!("{root}{name}");
                let normalized = normalize_workspace_path(&path);
                if requested_identities.contains(&normalized) {
                    head_matches
                        .entry(normalized.clone())
                        .or_default()
                        .insert(path);
                }
                if entry.kind() == Some(ObjectType::Tree)
                    && !requested_prefixes.contains(&normalized)
                {
                    return git2::TreeWalkResult::Skip;
                }
                git2::TreeWalkResult::Ok
            })
            .map_err(|error| DpkOpsError::Failed(error.to_string()))?;
        }

        let mut index_matches: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let index = repository
            .index()
            .map_err(|error| DpkOpsError::Failed(error.to_string()))?;
        for entry in index.iter() {
            if let Ok(path) = String::from_utf8(entry.path) {
                let normalized = normalize_workspace_path(&path);
                if requested_identities.contains(&normalized) {
                    index_matches.entry(normalized).or_default().insert(path);
                }
            }
        }

        Ok(Self {
            repository,
            head_tree,
            head_matches,
            index_matches,
        })
    }

    pub(super) fn resolve(&self, requested_path: &str) -> Result<String, DpkOpsError> {
        let identity = normalize_workspace_path(requested_path);
        let head = self.head_matches.get(&identity);
        let index = self.index_matches.get(&identity);
        if head.is_some_and(|matches| matches.len() > 1) {
            return Err(DpkOpsError::Invalid(format!(
                "ambiguous HEAD paths match {requested_path}"
            )));
        }
        if index.is_some_and(|matches| matches.len() > 1) {
            return Err(DpkOpsError::Invalid(format!(
                "ambiguous index paths match {requested_path}"
            )));
        }
        Ok(head
            .and_then(|matches| matches.iter().next())
            .cloned()
            .unwrap_or_else(|| requested_path.to_owned()))
    }

    pub(super) fn head_mode_and_blob(
        &self,
        rel_path: &str,
    ) -> Result<(GitFileMode, Option<Vec<u8>>), DpkOpsError> {
        let Some(tree) = self.head_tree.as_ref() else {
            return Ok((GitFileMode::Missing, None));
        };
        let entry = match tree.get_path(Path::new(rel_path)) {
            Ok(entry) => entry,
            Err(error) if error.code() == git2::ErrorCode::NotFound => {
                return Ok((GitFileMode::Missing, None));
            }
            Err(error) => return Err(DpkOpsError::Failed(error.to_string())),
        };
        let mode = match entry.filemode() {
            0o100644 => GitFileMode::Regular,
            0o100755 => GitFileMode::Executable,
            0o120000 => GitFileMode::Symlink,
            0o040000 | 0o160000 => GitFileMode::Directory,
            _ => GitFileMode::Regular,
        };
        let blob = if entry.kind() == Some(ObjectType::Blob) {
            let object = self
                .repository
                .find_blob(entry.id())
                .map_err(|error| DpkOpsError::Failed(error.to_string()))?;
            Some(object.content().to_vec())
        } else {
            None
        };
        Ok((mode, blob))
    }
}
