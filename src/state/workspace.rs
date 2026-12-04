use indexmap::IndexMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use crate::sidecar::{OpenedFile, PendingChangelist, PendingState, PENDING_VERSION};
pub use crate::workspace_paths::{
    fold_workspace_path_for_case_comparison, normalize_workspace_path_preserving_case,
};

pub const DEFAULT_CHANGELIST: &str = "default";
pub const DEFAULT_CHANGELIST_NAME: &str = DEFAULT_CHANGELIST;
pub const DEFAULT_CHANGELIST_DESCRIPTION: &str =
    "<created by soda; use 'sd change' to add description>";
pub const FILE_TYPE_SAMPLE_BYTES: usize = 64 * 1024;
pub(crate) const UNTRACK_ACTION: &str = "untrack";

const KNOWN_BINARY_EXTENSIONS: &[&str] = &[
    "7z", "a", "avi", "bin", "bmp", "class", "dll", "dylib", "eot", "exe", "flac", "gif", "gz",
    "ico", "jar", "jpeg", "jpg", "m4a", "mkv", "mov", "mp3", "mp4", "o", "obj", "otf", "pdf",
    "png", "rar", "so", "tar", "tif", "tiff", "ttf", "wav", "webm", "webp", "woff", "woff2", "xz",
    "zip",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceFileType {
    Text,
    Binary,
    Symlink,
}

impl WorkspaceFileType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Binary => "binary",
            Self::Symlink => "symlink",
        }
    }
}

impl fmt::Display for WorkspaceFileType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

pub fn classify_workspace_bytes(path: impl AsRef<Path>, bytes: &[u8]) -> WorkspaceFileType {
    let sample = &bytes[..bytes.len().min(FILE_TYPE_SAMPLE_BYTES)];
    if sample.contains(&0) || std::str::from_utf8(sample).is_err() {
        return WorkspaceFileType::Binary;
    }

    if path
        .as_ref()
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            KNOWN_BINARY_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
    {
        return WorkspaceFileType::Binary;
    }

    WorkspaceFileType::Text
}

pub fn classify_workspace_file(path: impl AsRef<Path>) -> io::Result<WorkspaceFileType> {
    let path = path.as_ref();
    if fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Ok(WorkspaceFileType::Symlink);
    }

    let mut sample = Vec::with_capacity(FILE_TYPE_SAMPLE_BYTES);
    File::open(path)?
        .take(FILE_TYPE_SAMPLE_BYTES as u64)
        .read_to_end(&mut sample)?;

    Ok(classify_workspace_bytes(path, &sample))
}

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
    let mut changelists = IndexMap::new();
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
        ownership: None,
        transition: None,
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
    let normalized = normalize_workspace_path_preserving_case(path);
    #[cfg(windows)]
    {
        normalized.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        normalized
    }
}

pub fn same_workspace_path_for_case_mode(left: &str, right: &str, ignore_case: bool) -> bool {
    let left_exact = normalize_workspace_path_preserving_case(left);
    let right_exact = normalize_workspace_path_preserving_case(right);
    if ignore_case {
        left_exact.to_lowercase() == right_exact.to_lowercase()
    } else {
        left_exact == right_exact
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
        .find(|file| {
            normalize_workspace_path(&file.workspace_path) == normalized_path
                || file
                    .moved_from
                    .as_deref()
                    .is_some_and(|from| normalize_workspace_path(from) == normalized_path)
        })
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
        state.changelists.shift_remove(name);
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
            .shift_remove(name)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::ChunkAssignment;
    use crate::test_support::Required;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_PATH: AtomicU64 = AtomicU64::new(0);

    struct TestPath(PathBuf);

    impl Drop for TestPath {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_file(&self.0) {
                assert_eq!(
                    error.kind(),
                    io::ErrorKind::NotFound,
                    "could not remove test path {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    fn test_path(label: &str) -> TestPath {
        let id = NEXT_TEMP_PATH.fetch_add(1, Ordering::Relaxed);
        TestPath(std::env::temp_dir().join(format!(
            "soda-workspace-file-type-{}-{id}-{label}",
            std::process::id()
        )))
    }

    fn test_file(label: &str, contents: &[u8]) -> TestPath {
        let path = test_path(label);
        fs::write(&path.0, contents).required("write test file");
        path
    }

    fn opened_file(workspace_path: &str) -> OpenedFile {
        OpenedFile {
            workspace_path: workspace_path.to_owned(),
            depot_path: format!("//depot/{workspace_path}"),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "1".to_owned(),
            opened_at: "2026-01-02T03:04:05.000Z".to_owned(),
            auto: None,
            moved_from: None,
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

    #[test]
    fn file_type_classifies_content_and_extension_fallbacks() {
        let text = test_file("text.txt", b"plain text\n");
        assert_eq!(
            classify_workspace_file(&text.0).required("classify text"),
            WorkspaceFileType::Text
        );

        let nul = test_file("nul.txt", b"prefix\0suffix");
        assert_eq!(
            classify_workspace_file(&nul.0).required("classify NUL data"),
            WorkspaceFileType::Binary
        );

        let non_utf8 = test_file("non-utf8.txt", &[0xff, 0xfe, 0xfd]);
        assert_eq!(
            classify_workspace_file(&non_utf8.0).required("classify non-UTF-8 data"),
            WorkspaceFileType::Binary
        );

        let known_binary_extension = test_file("image.PNG", b"valid UTF-8 is not enough");
        assert_eq!(
            classify_workspace_file(&known_binary_extension.0)
                .required("classify known binary extension"),
            WorkspaceFileType::Binary
        );

        let unknown_utf8_extension = test_file("notes.soda", b"valid UTF-8");
        assert_eq!(
            classify_workspace_file(&unknown_utf8_extension.0)
                .required("classify unknown UTF-8 extension"),
            WorkspaceFileType::Text
        );

        let empty = test_file("empty", &[]);
        assert_eq!(
            classify_workspace_file(&empty.0).required("classify empty file"),
            WorkspaceFileType::Text
        );

        let mut bounded = vec![b'a'; FILE_TYPE_SAMPLE_BYTES];
        bounded.push(0);
        let beyond_sample = test_file("beyond-sample.txt", &bounded);
        assert_eq!(
            classify_workspace_file(&beyond_sample.0).required("classify bounded sample"),
            WorkspaceFileType::Text
        );
    }

    #[test]
    fn file_type_classifies_symlink_before_reading_target() {
        let target = test_file("symlink-target.bin", &[0]);
        let link = test_path("symlink.txt");

        #[cfg(unix)]
        let result = std::os::unix::fs::symlink(&target.0, &link.0);
        #[cfg(windows)]
        let result = std::os::windows::fs::symlink_file(&target.0, &link.0);
        #[cfg(not(any(unix, windows)))]
        let result: io::Result<()> = Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "symlink tests are unsupported on this platform",
        ));

        if let Err(error) = result {
            if matches!(
                error.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported
            ) {
                return;
            }
            #[cfg(windows)]
            if error.raw_os_error() == Some(1314) {
                return;
            }
            panic!("create test symlink: {error}");
        }

        assert_eq!(
            classify_workspace_file(&link.0).required("classify symlink"),
            WorkspaceFileType::Symlink
        );
    }
}
