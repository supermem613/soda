use std::fs;
use std::path::{Component, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            Component::Normal(value) => normalized.push(value),
            Component::Prefix(value) => normalized.push(value.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
        }
    }
    normalized
}

#[cfg(windows)]
pub(crate) fn canonical_existing_path(path: &Path) -> PathBuf {
    let normalized = normalize_path(path);
    if let Ok(canonical) = fs::canonicalize(&normalized) {
        return strip_windows_verbatim(&canonical);
    }
    let mut missing = Vec::new();
    let mut current = normalized.as_path();
    while let Some(parent) = current.parent() {
        if let Some(name) = current.file_name() {
            missing.push(name.to_os_string());
        }
        if parent.as_os_str().is_empty() {
            break;
        }
        if let Ok(canonical_ancestor) = fs::canonicalize(parent) {
            let mut resolved = strip_windows_verbatim(&canonical_ancestor);
            for component in missing.into_iter().rev() {
                resolved.push(component);
            }
            return resolved;
        }
        current = parent;
    }
    normalized
}

#[cfg(windows)]
fn strip_windows_verbatim(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(stripped) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

pub(crate) fn paths_equal(left: &Path, right: &Path) -> bool {
    #[cfg(windows)]
    {
        if slash_path(left).eq_ignore_ascii_case(&slash_path(right)) {
            return true;
        }
        /* WHY: Windows runners and >8-char profiles can alias the same path via 8.3 short names
        (for example RUNNER~1 vs runneradmin). Resolve existing prefixes only on mismatch. */
        let left_canonical = canonical_existing_path(left);
        let right_canonical = canonical_existing_path(right);
        slash_path(&left_canonical).eq_ignore_ascii_case(&slash_path(&right_canonical))
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

pub(crate) fn slash_path(path: &Path) -> String {
    let slashed = path.to_string_lossy().replace('\\', "/");
    let without_verbatim = slashed.strip_prefix("//?/").unwrap_or(&slashed);
    if let Some(unc) = without_verbatim.strip_prefix("UNC/") {
        format!("//{unc}")
    } else {
        without_verbatim.to_owned()
    }
}

pub fn normalize_workspace_path_preserving_case(path: &str) -> String {
    normalize_nfc(path).replace('\\', "/")
}

pub fn fold_workspace_path_for_case_comparison(path: &str) -> String {
    normalize_workspace_path_preserving_case(path).to_lowercase()
}

fn is_ntfs_short_name(component: &str, prefix: &str) -> bool {
    let trimmed = component.trim_end_matches(['.', ' ']);
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    let upper = stem.to_ascii_uppercase();
    let Some(suffix) = upper.strip_prefix(prefix) else {
        return false;
    };
    let Some(digits) = suffix.strip_prefix('~') else {
        return false;
    };
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

pub(crate) fn is_reserved_git_component(component: &str) -> bool {
    let trimmed = component.trim_end_matches(['.', ' ']);
    trimmed.eq_ignore_ascii_case(".git") || is_ntfs_short_name(trimmed, "GIT")
}

pub(crate) fn is_reserved_soda_component(component: &str) -> bool {
    let trimmed = component.trim_end_matches(['.', ' ']);
    trimmed.eq_ignore_ascii_case(".sd") || is_ntfs_short_name(trimmed, "SD")
}

fn is_safe_repo_path_component_for_os(component: &str, windows_rules: bool) -> bool {
    if component.is_empty()
        || component == "."
        || component == ".."
        || component.contains('\0')
        || component.contains('/')
        || component.contains('\\')
        || component.contains(':')
        || is_reserved_git_component(component)
        || is_reserved_soda_component(component)
    {
        return false;
    }
    if windows_rules {
        if component.ends_with('.') || component.ends_with(' ') {
            return false;
        }
        let stem = component.split('.').next().unwrap_or(component);
        let upper = stem.to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        ) {
            return false;
        }
    }
    true
}

pub(crate) fn is_safe_repo_path_component(component: &str) -> bool {
    is_safe_repo_path_component_for_os(component, cfg!(windows))
}

/// Rejects any repository-relative target whose existing ancestor directories
/// (or target leaf) are symlinks or resolve outside `repo_root` (including
/// Windows NTFS directory junctions), reusing verified directory state across a
/// batch of paths.
pub(crate) struct SymlinkAncestorGuard<'a> {
    repo_root: &'a Path,
    canonical_root: PathBuf,
    verified_dirs: std::collections::HashSet<PathBuf>,
}

impl<'a> SymlinkAncestorGuard<'a> {
    pub(crate) fn new(repo_root: &'a Path) -> Self {
        let canonical_root = fs::canonicalize(repo_root)
            .map(|path| strip_windows_verbatim_path(&path))
            .unwrap_or_else(|_| normalize_path(repo_root));
        Self {
            repo_root,
            canonical_root,
            verified_dirs: std::collections::HashSet::new(),
        }
    }

    pub(crate) fn check(&mut self, rel_path: &str) -> Result<(), String> {
        let normalized = rel_path.replace('\\', "/");
        let components = normalized.split('/').collect::<Vec<_>>();
        if components.is_empty()
            || components
                .iter()
                .any(|component| !is_safe_repo_path_component(component))
        {
            return Err(format!("unsafe repository path {rel_path:?}"));
        }

        let mut current = self.repo_root.to_path_buf();
        for component in components {
            current.push(component);
            if self.verified_dirs.contains(&current) {
                continue;
            }
            match fs::symlink_metadata(&current) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink() {
                        return Err(format!(
                            "refusing to follow symlink along repository path {rel_path:?}"
                        ));
                    }
                    if metadata.is_dir() {
                        if let Ok(resolved) = fs::canonicalize(&current) {
                            let resolved = strip_windows_verbatim_path(&resolved);
                            if !path_starts_with_root(&resolved, &self.canonical_root) {
                                return Err(format!(
                                    "refusing repository path {rel_path:?} that resolves outside repository root"
                                ));
                            }
                        }
                        self.verified_dirs.insert(current.clone());
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => {
                    return Err(format!(
                        "could not inspect path {}: {error}",
                        current.display()
                    ));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn is_verified_dir(&self, path: &Path) -> bool {
        self.verified_dirs.contains(path)
    }
}

pub(crate) fn ensure_no_symlink_ancestors(repo_root: &Path, rel_path: &str) -> Result<(), String> {
    SymlinkAncestorGuard::new(repo_root).check(rel_path)
}

fn strip_windows_verbatim_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        strip_windows_verbatim(path)
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

fn path_starts_with_root(candidate: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let cand = slash_path(candidate).to_ascii_lowercase();
        let base = slash_path(root).trim_end_matches('/').to_ascii_lowercase();
        cand == base
            || cand
                .strip_prefix(&base)
                .is_some_and(|rest| rest.starts_with('/'))
    }
    #[cfg(not(windows))]
    {
        candidate.starts_with(root)
    }
}

fn normalize_nfc(value: &str) -> String {
    value.nfc().collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspacePaths {
    root: PathBuf,
}

impl WorkspacePaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_repo_root(repo_root: impl AsRef<Path>) -> Self {
        Self::new(repo_root.as_ref().join(".sd"))
    }

    pub fn from_common_git_dir(common_git_dir: impl AsRef<Path>) -> Option<Self> {
        common_git_dir.as_ref().parent().map(Self::from_repo_root)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_path(&self) -> PathBuf {
        self.root.join("config.json")
    }

    pub fn meta_path(&self) -> PathBuf {
        self.root.join("meta.json")
    }

    pub fn git_interlock_hooks_dir(&self) -> PathBuf {
        self.root.join("git-hooks")
    }

    pub fn git_interlock_trusted_hooks_dir(&self) -> PathBuf {
        self.root.join("git-hooks-trusted")
    }

    pub fn git_interlock_meta_path(&self) -> PathBuf {
        self.root.join("git-hooks-meta.json")
    }

    pub fn repo_id_path(&self) -> PathBuf {
        self.root.join("repo-id")
    }

    pub fn counter_path(&self) -> PathBuf {
        self.root.join("cl-counter")
    }

    pub fn streams_path(&self) -> PathBuf {
        self.root.join("streams.json")
    }

    pub fn worktrees_root(&self) -> PathBuf {
        self.root.join("worktrees")
    }

    pub fn worktree_dir(&self, worktree: impl AsRef<Path>) -> PathBuf {
        self.worktrees_root().join(worktree)
    }

    pub fn pending_path(&self, worktree: impl AsRef<Path>) -> PathBuf {
        self.worktree_dir(worktree).join("pending.json")
    }

    pub fn state_path(&self, worktree: impl AsRef<Path>) -> PathBuf {
        self.worktree_dir(worktree).join("state.json")
    }

    pub fn conflicts_path(&self, worktree: impl AsRef<Path>) -> PathBuf {
        self.worktree_dir(worktree).join("conflicts.json")
    }

    pub fn merge_transaction_path(&self, worktree: impl AsRef<Path>) -> PathBuf {
        self.worktree_dir(worktree).join("merge-transaction.json")
    }

    pub fn unsubmit_transaction_path(&self, worktree: impl AsRef<Path>) -> PathBuf {
        self.worktree_dir(worktree)
            .join("unsubmit-transaction.json")
    }

    pub fn resolution_cache_path(&self) -> PathBuf {
        self.root.join("resolution-cache.json")
    }

    pub fn carry_journal_path(&self, worktree: impl AsRef<Path>) -> PathBuf {
        self.worktree_dir(worktree).join("carry-journal.json")
    }

    pub fn carry_guard_dir(&self, worktree: impl AsRef<Path>) -> PathBuf {
        self.worktree_dir(worktree).join("carry-guard")
    }

    pub fn submit_atomic_dir(&self, worktree: impl AsRef<Path>) -> PathBuf {
        self.worktree_dir(worktree).join("submit-atomic")
    }

    pub fn scratch_index_path(&self, worktree: impl AsRef<Path>) -> PathBuf {
        self.worktree_dir(worktree).join("scratch.idx")
    }

    pub fn shelves_root(&self) -> PathBuf {
        self.root.join("shelves")
    }

    pub fn shelf_manifest_path(&self) -> PathBuf {
        self.shelves_root().join("index.json")
    }

    pub fn shelf_archive_path(&self, shelf_id: impl AsRef<Path>) -> PathBuf {
        self.shelves_root().join(shelf_id).with_extension("dpk")
    }

    pub fn journal_dir(&self) -> PathBuf {
        self.root.join("journal")
    }

    pub fn journal_undo_dir(&self) -> PathBuf {
        self.journal_dir().join("undo")
    }

    pub fn journal_undo_history_path(&self) -> PathBuf {
        self.journal_undo_dir().join("history.json")
    }

    pub fn journal_undo_snapshots_root(&self) -> PathBuf {
        self.journal_undo_dir().join("snapshots")
    }

    pub fn locks_dir(&self) -> PathBuf {
        self.root.join("locks")
    }

    pub fn ref_locks_dir(&self) -> PathBuf {
        self.locks_dir().join("refs")
    }
}

#[cfg(test)]
mod tests {
    use super::{is_safe_repo_path_component_for_os, WorkspacePaths};
    use std::path::{Path, PathBuf};

    fn paths() -> WorkspacePaths {
        WorkspacePaths::new(PathBuf::from(r"C:\nonexistent\soda\.sd"))
    }

    #[test]
    fn workspace_paths_use_the_explicit_root() {
        let root = PathBuf::from(r"C:\nonexistent\soda\.sd");
        let workspace = WorkspacePaths::new(root.clone());

        assert_eq!(workspace.root(), Path::new(r"C:\nonexistent\soda\.sd"));
        assert_eq!(workspace.meta_path(), root.join("meta.json"));
        assert_eq!(workspace.repo_id_path(), root.join("repo-id"));
        assert_eq!(workspace.counter_path(), root.join("cl-counter"));
        assert_eq!(workspace.streams_path(), root.join("streams.json"));
        assert_eq!(workspace.worktrees_root(), root.join("worktrees"));
    }

    #[test]
    fn worktree_sidecar_recovery_and_shelf_paths_are_exact() {
        let workspace = paths();
        let worktree = "feature";
        let sd_root = Path::new(r"C:\nonexistent\soda\.sd");
        let root = sd_root.join("worktrees").join(worktree);

        assert_eq!(workspace.worktree_dir(worktree), root);
        assert_eq!(workspace.pending_path(worktree), root.join("pending.json"));
        assert_eq!(workspace.state_path(worktree), root.join("state.json"));
        assert_eq!(
            workspace.conflicts_path(worktree),
            root.join("conflicts.json")
        );
        assert_eq!(
            workspace.merge_transaction_path(worktree),
            root.join("merge-transaction.json")
        );
        assert_eq!(
            workspace.unsubmit_transaction_path(worktree),
            root.join("unsubmit-transaction.json")
        );
        assert_eq!(
            workspace.resolution_cache_path(),
            sd_root.join("resolution-cache.json")
        );
        assert_eq!(
            workspace.carry_journal_path(worktree),
            root.join("carry-journal.json")
        );
        assert_eq!(
            workspace.carry_guard_dir(worktree),
            root.join("carry-guard")
        );
        assert_eq!(
            workspace.submit_atomic_dir(worktree),
            root.join("submit-atomic")
        );
        assert_eq!(
            workspace.scratch_index_path(worktree),
            root.join("scratch.idx")
        );
    }

    #[test]
    fn journal_paths_are_exact() {
        let workspace = paths();
        let root = Path::new(r"C:\nonexistent\soda\.sd");
        let journal = root.join("journal");
        let undo = journal.join("undo");

        assert_eq!(workspace.shelves_root(), root.join("shelves"));
        assert_eq!(workspace.journal_dir(), journal);
        assert_eq!(workspace.journal_undo_dir(), undo);
        assert_eq!(
            workspace.journal_undo_history_path(),
            undo.join("history.json")
        );
        assert_eq!(
            workspace.journal_undo_snapshots_root(),
            undo.join("snapshots")
        );
    }

    #[test]
    fn shelf_paths_are_exact_without_filesystem_access() {
        let workspace = paths();
        let shelves = Path::new(r"C:\nonexistent\soda\.sd").join("shelves");

        assert_eq!(workspace.shelf_manifest_path(), shelves.join("index.json"));
        assert_eq!(
            workspace.shelf_archive_path("shelf-1"),
            shelves.join("shelf-1.dpk")
        );
    }

    #[test]
    fn git_interlock_paths_are_exact_without_filesystem_access() {
        let workspace = paths();
        let root = Path::new(r"C:\nonexistent\soda\.sd");

        assert_eq!(workspace.git_interlock_hooks_dir(), root.join("git-hooks"));
        assert_eq!(
            workspace.git_interlock_trusted_hooks_dir(),
            root.join("git-hooks-trusted")
        );
        assert_eq!(
            workspace.git_interlock_meta_path(),
            root.join("git-hooks-meta.json")
        );
    }

    #[test]
    fn construction_only_joins_paths_and_does_not_require_a_filesystem() {
        let root = PathBuf::from(r"C:\path-that-is-not-created-by-this-test\.sd");
        let workspace = WorkspacePaths::new(root.clone());

        assert_eq!(workspace.root(), root.as_path());
        assert_eq!(
            workspace.journal_undo_snapshots_root(),
            root.join("journal").join("undo").join("snapshots")
        );
        assert_eq!(workspace.locks_dir(), root.join("locks"));
        assert_eq!(workspace.ref_locks_dir(), root.join("locks").join("refs"));
    }

    #[test]
    fn safe_repo_path_component_enforces_common_and_windows_rules() {
        for rejected in [
            "", ".", "..", "a\0b", "a/b", "a\\b", "a:b", ".git", ".GIT.", "GIT~1", ".sd", "SD~1",
        ] {
            assert!(
                !is_safe_repo_path_component_for_os(rejected, false),
                "linux rules must reject {rejected:?}"
            );
            assert!(
                !is_safe_repo_path_component_for_os(rejected, true),
                "windows rules must reject {rejected:?}"
            );
        }

        for windows_only in [
            "CON",
            "nul.txt",
            "COM1",
            "LPT9.log",
            "trailing.",
            "trailing ",
        ] {
            assert!(
                is_safe_repo_path_component_for_os(windows_only, false),
                "linux rules allow {windows_only:?}"
            );
            assert!(
                !is_safe_repo_path_component_for_os(windows_only, true),
                "windows rules must reject {windows_only:?}"
            );
        }

        for allowed in ["src", "workspace_paths.rs", "CON2", ".gitignore"] {
            assert!(is_safe_repo_path_component_for_os(allowed, false));
            assert!(is_safe_repo_path_component_for_os(allowed, true));
        }
    }

    #[test]
    fn symlink_ancestor_guard_caches_verified_dirs_and_rejects_unsafe_components() {
        use super::SymlinkAncestorGuard;
        use crate::test_support::Required;
        use std::fs;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "soda-symlink-guard-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let nested = root.join("src").join("mod_a");
        fs::create_dir_all(&nested).required("create nested dirs");
        let file_a = nested.join("a.txt");
        let file_b = nested.join("b.txt");
        fs::write(&file_a, b"a").required("write file a");
        fs::write(&file_b, b"b").required("write file b");

        let mut guard = SymlinkAncestorGuard::new(&root);
        guard
            .check("src/mod_a/a.txt")
            .required("first check passes");
        assert!(guard.is_verified_dir(&root.join("src")));
        assert!(guard.is_verified_dir(&nested));
        assert!(!guard.is_verified_dir(&file_a));

        guard
            .check("src/mod_a/b.txt")
            .required("second check reuses verified dirs");
        assert!(guard.check("src/mod_a/../escape.txt").is_err());
        assert!(guard.check("src/.git/config").is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
