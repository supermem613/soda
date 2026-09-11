use std::collections::BTreeMap;
use std::fmt;

use crate::sidecar::{OpenedFile, PendingChangelist, PendingState, PENDING_VERSION};
use unicode_normalization::UnicodeNormalization;

pub const DEFAULT_CHANGELIST: &str = "default";
pub const DEFAULT_CHANGELIST_NAME: &str = DEFAULT_CHANGELIST;
pub const DEFAULT_CHANGELIST_DESCRIPTION: &str =
    "<created by soda; use 'sd change' to add description>";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChangelistNameError {
    Empty,
    PathLike,
    CommitShaped,
}

impl fmt::Display for ChangelistNameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("changelist name must not be empty"),
            Self::PathLike => formatter.write_str("changelist name must not be path-like"),
            Self::CommitShaped => formatter.write_str(
                "changelist name must not be a 40- or 64-character hexadecimal commit id",
            ),
        }
    }
}

impl std::error::Error for ChangelistNameError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChangelistError {
    InvalidName(ChangelistNameError),
    AlreadyExists,
}

impl fmt::Display for ChangelistError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(error) => error.fmt(formatter),
            Self::AlreadyExists => formatter.write_str("changelist already exists"),
        }
    }
}

impl std::error::Error for ChangelistError {}

pub fn default_pending_state(timestamp: impl Into<String>) -> PendingState {
    let timestamp = timestamp.into();
    let mut changelists = BTreeMap::new();
    changelists.insert(
        DEFAULT_CHANGELIST.to_owned(),
        PendingChangelist {
            description: DEFAULT_CHANGELIST_DESCRIPTION.to_owned(),
            files: Vec::new(),
            created_at: timestamp.clone(),
            updated_at: timestamp,
            blocks: None,
        },
    );

    PendingState {
        version: PENDING_VERSION,
        changelists,
        chunk_ownership: None,
    }
}

pub fn validate_changelist_name(name: &str) -> Result<(), ChangelistNameError> {
    if name.trim().is_empty() {
        return Err(ChangelistNameError::Empty);
    }
    if name.contains('/') || name.contains('\\') {
        return Err(ChangelistNameError::PathLike);
    }
    if (name.len() == 40 || name.len() == 64) && name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ChangelistNameError::CommitShaped);
    }
    let mut characters = name.bytes();
    let Some(first) = characters.next() else {
        return Err(ChangelistNameError::Empty);
    };
    if !first.is_ascii_alphanumeric()
        || !characters
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(ChangelistNameError::PathLike);
    }
    Ok(())
}

pub fn normalize_workspace_path(path: &str) -> String {
    let normalized = normalize_nfc(path).replace('\\', "/");
    #[cfg(windows)]
    {
        normalized.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        normalized
    }
}

pub fn find_opened_file<'a>(
    state: &'a PendingState,
    workspace_path: &str,
) -> Option<&'a OpenedFile> {
    let normalized_path = normalize_workspace_path(workspace_path);
    state
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .find(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
}

pub fn create_changelist(
    state: &mut PendingState,
    name: &str,
    description: &str,
    timestamp: &str,
) -> Result<(), ChangelistError> {
    validate_changelist_name(name).map_err(ChangelistError::InvalidName)?;
    if state.changelists.contains_key(name) {
        return Err(ChangelistError::AlreadyExists);
    }

    state.changelists.insert(
        name.to_owned(),
        PendingChangelist {
            description: description.to_owned(),
            files: Vec::new(),
            created_at: timestamp.to_owned(),
            updated_at: timestamp.to_owned(),
            blocks: None,
        },
    );
    Ok(())
}

pub fn prune_empty_named_changelists(state: &mut PendingState) -> Vec<String> {
    let removed: Vec<String> = state
        .changelists
        .iter()
        .filter(|(name, changelist)| {
            name.as_str() != DEFAULT_CHANGELIST && changelist.files.is_empty()
        })
        .map(|(name, _)| name.clone())
        .collect();

    for name in &removed {
        state.changelists.remove(name);
        remove_chunk_assignments(state, name);
    }
    removed
}

pub fn drain_changelist(state: &mut PendingState, name: &str) -> Vec<OpenedFile> {
    let files = if name == DEFAULT_CHANGELIST {
        state
            .changelists
            .get_mut(DEFAULT_CHANGELIST)
            .map(|changelist| std::mem::take(&mut changelist.files))
            .unwrap_or_default()
    } else {
        state
            .changelists
            .remove(name)
            .map(|changelist| changelist.files)
            .unwrap_or_default()
    };
    remove_chunk_assignments(state, name);
    files
}

fn remove_chunk_assignments(state: &mut PendingState, changelist_name: &str) {
    let Some(chunk_ownership) = state.chunk_ownership.as_mut() else {
        return;
    };

    for assignments in chunk_ownership.values_mut() {
        assignments.retain(|assignment| assignment.cl != changelist_name);
    }
    chunk_ownership.retain(|_, assignments| !assignments.is_empty());
    if chunk_ownership.is_empty() {
        state.chunk_ownership = None;
    }
}

fn normalize_nfc(value: &str) -> String {
    value.nfc().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::ChunkAssignment;
    use crate::test_support::Required;

    fn opened_file(workspace_path: &str) -> OpenedFile {
        OpenedFile {
            workspace_path: workspace_path.to_owned(),
            depot_path: format!("//depot/{workspace_path}"),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "1".to_owned(),
            opened_at: "2026-01-02T03:04:05.000Z".to_owned(),
            auto: None,
        }
    }

    #[test]
    fn changelist_names_reject_empty_path_like_and_commit_shaped_values() {
        assert_eq!(
            validate_changelist_name(""),
            Err(ChangelistNameError::Empty)
        );
        assert_eq!(
            validate_changelist_name("feature/fix"),
            Err(ChangelistNameError::PathLike)
        );
        assert_eq!(
            validate_changelist_name(r"feature\fix"),
            Err(ChangelistNameError::PathLike)
        );
        assert_eq!(
            validate_changelist_name(&"a".repeat(40)),
            Err(ChangelistNameError::CommitShaped)
        );
        assert_eq!(
            validate_changelist_name(&"B".repeat(64)),
            Err(ChangelistNameError::CommitShaped)
        );
        assert!(validate_changelist_name("feature-fix_1").is_ok());
    }

    #[test]
    fn default_state_has_the_sidecar_shape_and_timestamp() {
        let state = default_pending_state("2026-01-02T03:04:05.000Z");
        assert_eq!(state.version, PENDING_VERSION);
        assert_eq!(state.chunk_ownership, None);

        let default = state
            .changelists
            .get(DEFAULT_CHANGELIST)
            .required("default changelist");
        assert_eq!(default.description, DEFAULT_CHANGELIST_DESCRIPTION);
        assert!(default.files.is_empty());
        assert_eq!(default.created_at, "2026-01-02T03:04:05.000Z");
        assert_eq!(default.updated_at, "2026-01-02T03:04:05.000Z");
        assert_eq!(default.blocks, None);
    }

    #[test]
    fn lookup_normalizes_separators_and_nfc() {
        let mut state = default_pending_state("now");
        state
            .changelists
            .get_mut(DEFAULT_CHANGELIST)
            .required("default changelist")
            .files
            .push(opened_file("src/cafe\u{301}.rs"));

        let file = find_opened_file(&state, r"src\caf\u{e9}.rs".replace(r"\u{e9}", "é").as_str())
            .required("normalized opened file");
        assert_eq!(file.workspace_path, "src/cafe\u{301}.rs");
    }

    #[cfg(windows)]
    #[test]
    fn lookup_normalizes_case_on_windows() {
        let mut state = default_pending_state("now");
        state
            .changelists
            .get_mut(DEFAULT_CHANGELIST)
            .required("default changelist")
            .files
            .push(opened_file("src/Cafe.rs"));

        let file = find_opened_file(&state, r"SRC\cAFE.RS").required("case-normalized opened file");
        assert_eq!(file.workspace_path, "src/Cafe.rs");
    }

    #[test]
    fn creation_validates_and_preserves_the_requested_shape() {
        let mut state = default_pending_state("initial");
        create_changelist(&mut state, "feature-fix", "Fix the feature", "created")
            .required("create changelist");

        let changelist = state
            .changelists
            .get("feature-fix")
            .required("new changelist");
        assert_eq!(changelist.description, "Fix the feature");
        assert!(changelist.files.is_empty());
        assert_eq!(changelist.created_at, "created");
        assert_eq!(changelist.updated_at, "created");
        assert_eq!(changelist.blocks, None);
        assert_eq!(
            create_changelist(&mut state, "feature-fix", "duplicate", "later"),
            Err(ChangelistError::AlreadyExists)
        );
    }

    #[test]
    fn pruning_removes_empty_named_lists_and_their_chunk_assignments() {
        let mut state = default_pending_state("now");
        create_changelist(&mut state, "empty", "Empty", "now").required("empty changelist");
        create_changelist(&mut state, "used", "Used", "now").required("used changelist");
        state
            .changelists
            .get_mut("used")
            .required("used changelist")
            .files
            .push(opened_file("src/used.rs"));
        state.chunk_ownership = Some(BTreeMap::from([
            (
                "src/empty.rs".to_owned(),
                vec![ChunkAssignment {
                    head_start: 1,
                    head_lines: 2,
                    cl: "empty".to_owned(),
                    sig: None,
                }],
            ),
            (
                "src/used.rs".to_owned(),
                vec![ChunkAssignment {
                    head_start: 3,
                    head_lines: 1,
                    cl: "used".to_owned(),
                    sig: None,
                }],
            ),
        ]));

        assert_eq!(
            prune_empty_named_changelists(&mut state),
            vec!["empty".to_owned()]
        );
        assert!(state.changelists.contains_key(DEFAULT_CHANGELIST));
        assert!(!state.changelists.contains_key("empty"));
        assert!(state.changelists.contains_key("used"));
        let ownership = state.chunk_ownership.required("remaining ownership");
        assert!(!ownership.contains_key("src/empty.rs"));
        assert!(ownership.contains_key("src/used.rs"));
    }

    #[test]
    fn draining_removes_named_files_and_keeps_default() {
        let mut state = default_pending_state("now");
        state
            .changelists
            .get_mut(DEFAULT_CHANGELIST)
            .required("default changelist")
            .files
            .push(opened_file("src/default.rs"));
        create_changelist(&mut state, "feature", "Feature", "now").required("feature changelist");
        state
            .changelists
            .get_mut("feature")
            .required("feature changelist")
            .files
            .push(opened_file("src/feature.rs"));
        state.chunk_ownership = Some(BTreeMap::from([(
            "src/feature.rs".to_owned(),
            vec![ChunkAssignment {
                head_start: 1,
                head_lines: 1,
                cl: "feature".to_owned(),
                sig: None,
            }],
        )]));

        let drained = drain_changelist(&mut state, "feature");
        assert_eq!(drained, vec![opened_file("src/feature.rs")]);
        assert!(state.changelists.contains_key(DEFAULT_CHANGELIST));
        assert!(!state.changelists.contains_key("feature"));
        assert_eq!(state.chunk_ownership, None);

        let default_files = drain_changelist(&mut state, DEFAULT_CHANGELIST);
        assert_eq!(default_files, vec![opened_file("src/default.rs")]);
        assert!(state.changelists.contains_key(DEFAULT_CHANGELIST));
    }
}
