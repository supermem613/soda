use super::*;

pub(super) fn validate_repository_relative_path(path: &Path) -> Result<(), GitRepositoryError> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path.to_string_lossy().contains('\0')
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(index_input_error(
            "path must be a non-empty repository-relative path",
        ));
    }

    Ok(())
}

pub(super) fn worktree_file_error(path: &Path, error: std::io::Error) -> GitRepositoryError {
    GitRepositoryError::Status(GitErrorDetails {
        code: format!("Io({:?})", error.kind()),
        message: format!("could not read worktree file {}: {error}", path.display()),
    })
}

pub(super) fn unsupported_worktree_file_type_error(path: &Path) -> GitRepositoryError {
    GitRepositoryError::Status(GitErrorDetails {
        code: "UnsupportedFileType".to_owned(),
        message: format!("unsupported worktree file type: {}", path.display()),
    })
}

pub(super) fn git_tree_file_mode(mode: i32) -> Result<GitFileMode, GitRepositoryError> {
    match mode {
        0o100644 => Ok(GitFileMode::Regular),
        0o100755 => Ok(GitFileMode::Executable),
        0o120000 => Ok(GitFileMode::Symlink),
        0o040000 => Ok(GitFileMode::Directory),
        mode => Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "UnsupportedFileMode".to_owned(),
            message: format!("unsupported Git tree file mode: {mode:o}"),
        })),
    }
}

type TreeMergeChanges = BTreeMap<String, Option<(Oid, git2::FileMode)>>;

fn filemode_from_raw(mode: u32) -> git2::FileMode {
    match mode {
        0o040000 => git2::FileMode::Tree,
        0o100644 => git2::FileMode::Blob,
        0o100664 => git2::FileMode::BlobGroupWritable,
        0o100755 => git2::FileMode::BlobExecutable,
        0o120000 => git2::FileMode::Link,
        0o160000 => git2::FileMode::Commit,
        _ => git2::FileMode::Unreadable,
    }
}

pub(super) fn collect_tree_merge_changes(
    repository: &git2::Repository,
    base_tree: &git2::Tree<'_>,
    side_tree: &git2::Tree<'_>,
) -> Result<(TreeMergeChanges, bool), GitRepositoryError> {
    let mut changes = BTreeMap::new();
    let mut simple = true;
    if base_tree.id() == side_tree.id() {
        return Ok((changes, true));
    }
    let deltas =
        super::trees_and_blobs::diff_trees_exact(repository, base_tree, side_tree, true, None)?
            .unwrap_or_default();
    for delta in deltas {
        let path = std::str::from_utf8(&delta.path_bytes)
            .map(str::to_owned)
            .map_err(|_| GitRepositoryError::NonUtf8Path)?;
        match delta.status {
            git2::Delta::Added | git2::Delta::Modified | git2::Delta::Typechange => {
                let mode = filemode_from_raw(delta.new_mode);
                if !matches!(
                    mode,
                    git2::FileMode::Blob | git2::FileMode::BlobExecutable | git2::FileMode::Link
                ) {
                    simple = false;
                }
                if let Some(new_oid) = delta.new_oid {
                    changes.insert(path, Some((new_oid, mode)));
                } else {
                    simple = false;
                    changes.insert(path, None);
                }
            }
            git2::Delta::Deleted => {
                let old_mode = filemode_from_raw(delta.old_mode);
                if !matches!(
                    old_mode,
                    git2::FileMode::Blob | git2::FileMode::BlobExecutable | git2::FileMode::Link
                ) {
                    simple = false;
                }
                changes.insert(path, None);
            }
            _ => {
                simple = false;
                changes.insert(path, None);
            }
        }
    }
    Ok((changes, simple))
}

pub(super) fn merge_changes_are_disjoint(
    ours: &TreeMergeChanges,
    theirs: &TreeMergeChanges,
) -> bool {
    if ours.is_empty() || theirs.is_empty() {
        return true;
    }
    for path in ours.keys() {
        if theirs.contains_key(path) || has_ancestor_in(path, theirs) {
            return false;
        }
    }
    for path in theirs.keys() {
        if has_ancestor_in(path, ours) {
            return false;
        }
    }
    true
}

fn has_ancestor_in(path: &str, map: &TreeMergeChanges) -> bool {
    let mut prefix = path;
    while let Some((parent, _)) = prefix.rsplit_once('/') {
        if map.contains_key(parent) {
            return true;
        }
        prefix = parent;
    }
    false
}

pub(super) fn merge_filemode_bits(mode: git2::FileMode) -> i32 {
    match mode {
        git2::FileMode::BlobExecutable => 0o100755,
        git2::FileMode::Link => 0o120000,
        _ => 0o100644,
    }
}

pub(super) fn merge_index_side(
    repository: &GitRepository,
    entry: Option<&git2::IndexEntry>,
) -> Result<GitMergeSide, GitRepositoryError> {
    let Some(entry) = entry else {
        return Ok(GitMergeSide {
            oid: None,
            mode: None,
            bytes: None,
        });
    };
    Ok(GitMergeSide {
        oid: Some(entry.id),
        mode: Some(entry.mode as i32),
        bytes: Some(repository.read_blob(entry.id)?),
    })
}

pub(super) fn merge_marker_bytes(ours: Option<&[u8]>, theirs: Option<&[u8]>) -> Vec<u8> {
    let mut marker = b"<<<<<<< current\n".to_vec();
    append_marker_side(&mut marker, ours);
    marker.extend_from_slice(b"=======\n");
    append_marker_side(&mut marker, theirs);
    marker.extend_from_slice(b">>>>>>> incoming\n");
    marker
}

pub(super) fn append_marker_side(target: &mut Vec<u8>, side: Option<&[u8]>) {
    if let Some(side) = side {
        target.extend_from_slice(side);
        if !side.ends_with(b"\n") {
            target.push(b'\n');
        }
    }
}

pub(super) fn sparse_reset_path_selected(
    path: &[u8],
    mode: u32,
    patterns: &[gix_glob::Pattern],
    case: gix_glob::pattern::Case,
) -> bool {
    let mut selected = false;
    for end in path
        .iter()
        .enumerate()
        .filter_map(|(index, byte)| (*byte == b'/').then_some(index))
        .chain(std::iter::once(path.len()))
    {
        let prefix = &path[..end];
        let basename = prefix
            .iter()
            .rposition(|byte| *byte == b'/')
            .map(|index| index + 1);
        if let Some(pattern) = patterns.iter().rev().find(|pattern| {
            pattern.matches_repo_relative_path(
                prefix.as_bstr(),
                basename,
                Some(end < path.len() || mode == 0o160000),
                case,
                gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
            )
        }) {
            selected = !pattern.is_negative();
        }
    }
    selected
}

pub(super) fn validate_sparse_checkout_paths<'a>(
    paths: &'a [&'a str],
) -> Result<Vec<&'a str>, GitRepositoryError> {
    if paths.is_empty() {
        return Err(index_input_error("sparse checkout paths must not be empty"));
    }

    let mut selected = BTreeSet::new();
    for path in paths {
        if path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
            || path.contains('\\')
            || path.contains('\0')
        {
            return Err(index_input_error(
                "sparse checkout paths must be non-empty repository-relative directories",
            ));
        }
        selected.insert(*path);
    }
    Ok(selected.into_iter().collect())
}

pub(super) fn sparse_checkout_patterns(paths: &[&str]) -> String {
    let mut patterns = String::from("/*\n!/*/\n");
    let mut directories = BTreeSet::new();
    for path in paths {
        directories.insert(*path);
        let mut ancestor = *path;
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            directories.insert(parent);
            ancestor = parent;
        }
    }
    for directory in directories {
        if paths.iter().any(|path| {
            directory
                .strip_prefix(path)
                .is_some_and(|suffix| suffix.starts_with('/'))
        }) {
            continue;
        }
        patterns.push('/');
        patterns.push_str(directory);
        patterns.push_str("/\n");
        if !paths.contains(&directory) {
            patterns.push_str("!/");
            patterns.push_str(directory);
            patterns.push_str("/*/\n");
        }
    }
    patterns
}

pub(super) fn sparse_checkout_entry_selected(path: &[u8], selected: &[&str]) -> bool {
    let Some(separator) = path.iter().rposition(|byte| *byte == b'/') else {
        return true;
    };
    let parent = &path[..separator];
    selected.iter().any(|directory| {
        let directory = directory.as_bytes();
        parent == directory
            || parent
                .strip_prefix(directory)
                .is_some_and(|suffix| suffix.starts_with(b"/"))
            || directory
                .strip_prefix(parent)
                .is_some_and(|suffix| suffix.starts_with(b"/"))
    })
}

pub(super) fn sparse_checkout_file_error(
    path: &Path,
    operation: &str,
    error: std::io::Error,
) -> GitRepositoryError {
    GitRepositoryError::Index(GitErrorDetails {
        code: format!("Io({:?})", error.kind()),
        message: format!("could not {operation} {}: {error}", path.display()),
    })
}

pub(super) fn validate_worktree_path(path: &Path) -> Result<&str, GitRepositoryError> {
    if path.as_os_str().is_empty() {
        return Err(invalid_worktree_path_error(path));
    }
    let name = path
        .file_name()
        .ok_or_else(|| invalid_worktree_path_error(path))?
        .to_str()
        .ok_or(GitRepositoryError::NonUtf8Path)?;
    if name.is_empty() || name.contains('\0') {
        return Err(invalid_worktree_path_error(path));
    }
    Ok(name)
}

pub(super) fn invalid_worktree_path_error(path: &Path) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "InvalidWorktreePath".to_owned(),
        message: format!("invalid worktree path: {}", path.display()),
    })
}

pub(super) fn existing_worktree_path_error(path: &Path) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "AlreadyExists".to_owned(),
        message: format!("worktree destination already exists: {}", path.display()),
    })
}

pub(super) fn worktree_path_io_error(path: &Path, error: std::io::Error) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: format!("Io({:?})", error.kind()),
        message: format!(
            "could not inspect worktree path {}: {error}",
            path.display()
        ),
    })
}

pub(super) fn reference_name(reference: &Reference<'_>) -> Result<String, GitRepositoryError> {
    std::str::from_utf8(reference.name_bytes())
        .map(str::to_owned)
        .map_err(|_| GitRepositoryError::NonUtf8Path)
}

pub(super) fn read_worktree_info(
    repository: &Repository,
    path: PathBuf,
) -> Result<GitWorktreeInfo, GitRepositoryError> {
    let (head, branch, detached) = match repository.head() {
        Ok(reference) => {
            let detached = repository
                .head_detached()
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            let branch = (!detached)
                .then(|| {
                    reference
                        .symbolic_target_bytes()
                        .or_else(|| Some(reference.name_bytes()))
                })
                .flatten()
                .map(|target| std::str::from_utf8(target).map(str::to_owned))
                .transpose()
                .map_err(|_| GitRepositoryError::NonUtf8Path)?;
            (reference.target(), branch, detached)
        }
        Err(error) if error.code() == ErrorCode::UnbornBranch => {
            let reference = repository
                .find_reference("HEAD")
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            let branch = reference
                .symbolic_target_bytes()
                .map(|target| std::str::from_utf8(target).map(str::to_owned))
                .transpose()
                .map_err(|_| GitRepositoryError::NonUtf8Path)?;
            (None, branch, false)
        }
        Err(error) => return Err(GitRepositoryError::Head(error_details(error))),
    };

    Ok(GitWorktreeInfo {
        path,
        head,
        branch,
        detached,
    })
}

pub(super) fn reference_value(
    reference: &Reference<'_>,
    name: String,
) -> Result<GitReference, GitRepositoryError> {
    let symbolic_target = reference
        .symbolic_target_bytes()
        .map(|target| std::str::from_utf8(target).map(str::to_owned))
        .transpose()
        .map_err(|_| GitRepositoryError::NonUtf8Path)?;
    Ok(GitReference {
        name,
        target: reference.target(),
        symbolic_target,
    })
}

pub(super) fn empty_reference_input_error(code: &str, message: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: code.to_owned(),
        message: message.to_owned(),
    })
}

pub(super) fn missing_reference_error(name: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("reference not found: {name}"),
    })
}

pub(super) fn proven_worktree_path_matches(
    input: &Path,
    registered: &Path,
    input_canonical: Option<&Path>,
) -> Result<bool, GitRepositoryError> {
    match registered.canonicalize() {
        Ok(registered) => Ok(input_canonical.is_some_and(|input| input == registered.as_path())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if input_canonical.is_some() {
                return Ok(false);
            }
            lexical_worktree_path_matches(input, registered)
        }
        Err(error) => worktree_path_resolution_error(input, registered, error),
    }
}

pub(super) fn lexical_worktree_path_matches(
    input: &Path,
    registered: &Path,
) -> Result<bool, GitRepositoryError> {
    match (std::path::absolute(input), std::path::absolute(registered)) {
        (Ok(input), Ok(registered)) => Ok(input == registered),
        (Err(error), _) | (_, Err(error)) => Err(GitRepositoryError::Reference(GitErrorDetails {
            code: format!("Io({:?})", error.kind()),
            message: format!(
                "could not resolve lexical worktree paths {} and {}: {error}",
                input.display(),
                registered.display()
            ),
        })),
    }
}

pub(super) fn worktree_path_resolution_error(
    input: &Path,
    registered: &Path,
    error: std::io::Error,
) -> Result<bool, GitRepositoryError> {
    Err(GitRepositoryError::Reference(GitErrorDetails {
        code: format!("Io({:?})", error.kind()),
        message: format!(
            "could not resolve worktree paths {} and {}: {error}",
            input.display(),
            registered.display()
        ),
    }))
}

pub(super) fn missing_worktree_error(path: &Path) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("worktree not found: {}", path.display()),
    })
}

pub(super) fn duplicate_reference_error(name: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "AlreadyExists".to_owned(),
        message: format!("reference already exists: {name}"),
    })
}

pub(super) fn unborn_head_error() -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "UnbornHead".to_owned(),
        message: "cannot create a tag without a committed HEAD".to_owned(),
    })
}

pub(super) fn unborn_branch_head_error() -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "UnbornHead".to_owned(),
        message: "cannot create a branch without a committed HEAD".to_owned(),
    })
}

pub(super) fn unborn_commit_head_error() -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "UnbornHead".to_owned(),
        message: "cannot list commits without a committed HEAD".to_owned(),
    })
}

pub(super) fn unborn_blame_head_error() -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "UnbornHead".to_owned(),
        message: "cannot blame a file without a committed HEAD".to_owned(),
    })
}

pub(super) fn missing_tag_target_error(target: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("tag target object not found: {target}"),
    })
}

pub(super) fn missing_branch_target_error(target: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("branch target commit not found: {target}"),
    })
}

pub(super) fn missing_reference_target_error(target: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("reference target commit not found: {target}"),
    })
}

pub(super) fn missing_commit_start_error(start: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("commit start not found: {start}"),
    })
}

pub(super) fn missing_blame_path_error(path: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("blame path not found: {path}"),
    })
}

pub(super) fn missing_checkout_path_error(path: &Path) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("checkout path not found: {}", path.display()),
    })
}

pub(super) fn missing_object_error(oid: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("object not found: {oid}"),
    })
}

pub(super) fn unknown_object_kind_error(oid: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "UnknownObjectKind".to_owned(),
        message: format!("object kind is unavailable: {oid}"),
    })
}

pub(super) fn non_blob_object_error(oid: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "InvalidBlob".to_owned(),
        message: format!("object is not a blob: {oid}"),
    })
}

pub(super) fn invalid_blob_chunk_size_error() -> GitRepositoryError {
    GitRepositoryError::InvalidInput(GitErrorDetails {
        code: "InvalidChunkSize".to_owned(),
        message: "blob chunk size must be greater than zero".to_owned(),
    })
}

pub(super) fn non_commit_start_error(start: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "InvalidCommitStart".to_owned(),
        message: format!("commit start is not a commit: {start}"),
    })
}

pub(super) fn fast_forward_required_error(
    name: &str,
    current: Oid,
    target: Oid,
) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "FastForwardRequired".to_owned(),
        message: format!(
            "local branch cannot move backward or diverge: {name} ({current} -> {target})"
        ),
    })
}

pub(super) fn diff_path(path: Option<&Path>) -> Result<Option<String>, GitRepositoryError> {
    path.map(|path| {
        path.to_str()
            .map(str::to_owned)
            .ok_or(GitRepositoryError::NonUtf8Path)
    })
    .transpose()
}

pub(super) fn diff_oid(oid: Oid) -> Option<Oid> {
    (oid != Oid::ZERO_SHA1).then_some(oid)
}

#[cfg(test)]
pub(super) struct TestHttpsCertificatePin {
    pub(super) certificate_der: Vec<u8>,
    pub(super) host: String,
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_HTTPS_CERTIFICATE_PIN: RefCell<Option<TestHttpsCertificatePin>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static TEST_BEFORE_INDEX_LOCK_HOOK:
        RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static TEST_FAIL_INDEX_PUBLISH: RefCell<bool> = const { RefCell::new(false) };
    static TEST_FAIL_REF_COMMIT: RefCell<bool> = const { RefCell::new(false) };
}

#[cfg(test)]
pub(super) struct TestFailIndexPublishGuard {
    previous: bool,
}

#[cfg(test)]
impl TestFailIndexPublishGuard {
    pub(super) fn arm() -> Self {
        let previous = TEST_FAIL_INDEX_PUBLISH.with(|flag| flag.replace(true));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for TestFailIndexPublishGuard {
    fn drop(&mut self) {
        TEST_FAIL_INDEX_PUBLISH.with(|flag| {
            flag.replace(self.previous);
        });
    }
}

#[cfg(test)]
pub(super) fn take_test_fail_index_publish() -> bool {
    TEST_FAIL_INDEX_PUBLISH.with(|flag| flag.replace(false))
}

#[cfg(test)]
pub(super) struct TestFailRefCommitGuard {
    previous: bool,
}

#[cfg(test)]
impl TestFailRefCommitGuard {
    pub(super) fn arm() -> Self {
        let previous = TEST_FAIL_REF_COMMIT.with(|flag| flag.replace(true));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for TestFailRefCommitGuard {
    fn drop(&mut self) {
        TEST_FAIL_REF_COMMIT.with(|flag| {
            flag.replace(self.previous);
        });
    }
}

#[cfg(test)]
pub(super) fn take_test_fail_ref_commit() -> bool {
    TEST_FAIL_REF_COMMIT.with(|flag| flag.replace(false))
}

#[cfg(test)]
pub(crate) struct TestBeforeIndexLockHookGuard {
    previous: Option<Box<dyn FnOnce()>>,
}

#[cfg(test)]
impl TestBeforeIndexLockHookGuard {
    pub(crate) fn new(hook: impl FnOnce() + 'static) -> Self {
        let previous =
            TEST_BEFORE_INDEX_LOCK_HOOK.with(|stored| stored.replace(Some(Box::new(hook))));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for TestBeforeIndexLockHookGuard {
    fn drop(&mut self) {
        TEST_BEFORE_INDEX_LOCK_HOOK.with(|stored| {
            stored.replace(self.previous.take());
        });
    }
}

#[cfg(test)]
pub(super) fn run_test_before_index_lock_hook() {
    TEST_BEFORE_INDEX_LOCK_HOOK.with(|stored| {
        if let Some(hook) = stored.borrow_mut().take() {
            hook();
        }
    });
}

#[cfg(test)]
pub(crate) struct TestHttpsCertificatePinGuard {
    previous: Option<TestHttpsCertificatePin>,
}

#[cfg(test)]
impl TestHttpsCertificatePinGuard {
    pub(crate) fn new(host: &str, certificate_der: &[u8]) -> Self {
        let previous = TEST_HTTPS_CERTIFICATE_PIN.with(|pin| {
            pin.replace(Some(TestHttpsCertificatePin {
                certificate_der: certificate_der.to_vec(),
                host: host.to_owned(),
            }))
        });
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for TestHttpsCertificatePinGuard {
    fn drop(&mut self) {
        TEST_HTTPS_CERTIFICATE_PIN.with(|pin| {
            pin.replace(self.previous.take());
        });
    }
}

#[cfg(test)]
pub(super) fn test_https_certificate_pin_is_active() -> bool {
    TEST_HTTPS_CERTIFICATE_PIN.with(|pin| pin.borrow().is_some())
}

pub(super) fn invalid_reference_target_error(target: Oid, detail: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "InvalidReferenceTarget".to_owned(),
        message: format!("reference target is not a commit: {target} ({detail})"),
    })
}

pub(super) fn cas_reference_name(name: &str) -> Result<String, GitRepositoryError> {
    if name.is_empty() || !Reference::is_valid_name(name) {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidReferenceName".to_owned(),
            message: format!("invalid Git reference name: {name}"),
        }));
    }
    Ok(name.to_owned())
}

pub(super) fn map_reference_cas_error(name: &str, error: git2::Error) -> GitRepositoryError {
    let details = match error.code() {
        ErrorCode::Exists => GitErrorDetails {
            code: "AlreadyExists".to_owned(),
            message: format!("reference already exists: {name}"),
        },
        ErrorCode::Modified => return stale_reference_error(name),
        ErrorCode::NotFound => GitErrorDetails {
            code: "NotFound".to_owned(),
            message: format!("reference not found: {name}"),
        },
        _ => return GitRepositoryError::Reference(error_details(error)),
    };
    GitRepositoryError::Reference(details)
}

pub(super) fn stale_reference_error(name: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "StaleReference".to_owned(),
        message: format!("reference target no longer matches the expected target: {name}"),
    })
}

pub(super) fn tag_reference_name(name: &str) -> Result<String, GitRepositoryError> {
    if name.is_empty() {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidTagName".to_owned(),
            message: "tag name must not be empty".to_owned(),
        }));
    }
    let reference_name = format!("refs/tags/{name}");
    if !Reference::is_valid_name(&reference_name) {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidTagName".to_owned(),
            message: format!("tag name produces an invalid Git reference: {name}"),
        }));
    }
    Ok(reference_name)
}

pub(super) fn local_branch_reference_name(name: &str) -> Result<String, GitRepositoryError> {
    if name.is_empty() {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidBranchName".to_owned(),
            message: "branch name must not be empty".to_owned(),
        }));
    }
    let reference_name = format!("refs/heads/{name}");
    if !Reference::is_valid_name(&reference_name) {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidBranchName".to_owned(),
            message: format!("branch name produces an invalid Git reference: {name}"),
        }));
    }
    Ok(reference_name)
}

pub(super) fn stream_reference_name(name: &str) -> Result<String, GitRepositoryError> {
    if name.is_empty() || name == "default" {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidStreamName".to_owned(),
            message: "named stream must be non-empty and not default".to_owned(),
        }));
    }
    let reference_name = format!("refs/sd/streams/{name}");
    if !Reference::is_valid_name(&reference_name) {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidStreamName".to_owned(),
            message: format!("stream name produces an invalid Git reference: {name}"),
        }));
    }
    Ok(reference_name)
}

pub(super) fn index_input_error(message: &str) -> GitRepositoryError {
    GitRepositoryError::Index(GitErrorDetails {
        code: "InvalidPath".to_owned(),
        message: message.to_owned(),
    })
}

pub(super) fn index_file_error(path: &Path, error: std::io::Error) -> GitRepositoryError {
    GitRepositoryError::Index(GitErrorDetails {
        code: if error.kind() == std::io::ErrorKind::AlreadyExists {
            "Locked".to_owned()
        } else {
            format!("{:?}", error.kind())
        },
        message: format!("{}: {error}", path.display()),
    })
}

pub(super) fn write_index_backup(path: &Path, bytes: &[u8]) -> Result<(), GitRepositoryError> {
    let mut backup = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| index_file_error(path, error))?;
    backup
        .write_all(bytes)
        .and_then(|()| backup.sync_all())
        .map_err(|error| index_file_error(path, error))
}

pub(super) fn write_index_transaction<T, E>(
    git_dir: &Path,
    edit: impl FnOnce(&Path, &[u8]) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<GitRepositoryError> + fmt::Display,
{
    let index_path = git_dir.join("index");
    let lock_path = git_dir.join("index.lock");
    let (mut lock, lock_owner) =
        crate::locks::acquire_git_index_lock(&lock_path).map_err(|error| match error {
            crate::locks::GitIndexAcquireError::Locked(message) => {
                GitRepositoryError::Index(GitErrorDetails {
                    code: "Locked".to_owned(),
                    message,
                })
            }
            crate::locks::GitIndexAcquireError::Io { path, source } => {
                index_file_error(&path, source)
            }
        })?;
    let temporary_dir = git_dir.join(format!("index.doctor-{}.tmp", uuid::Uuid::new_v4()));
    let temporary_index = temporary_dir.join("index");
    let mut owns_temporary_dir = false;
    // libgit2 replaces the index it writes. Keep that replacement inside our
    // private directory, not on Git's lock pathname, which excludes other writers.
    let write: Result<T, E> = (|| {
        let bytes = match std::fs::read(&index_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(index_file_error(&index_path, error).into()),
        };
        std::fs::create_dir(&temporary_dir)
            .map_err(|error| index_file_error(&temporary_dir, error))?;
        owns_temporary_dir = true;
        if let Some(bytes) = &bytes {
            std::fs::write(&temporary_index, bytes)
                .map_err(|error| index_file_error(&temporary_index, error))?;
        } else {
            let mut index = git2::Index::open(&temporary_index)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            index
                .write()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        let value = edit(&temporary_index, bytes.as_deref().unwrap_or(&[]))?;
        let mut completed = std::fs::File::open(&temporary_index)
            .map_err(|error| index_file_error(&temporary_index, error))?;
        std::io::copy(&mut completed, &mut lock)
            .and_then(|_| lock.sync_all())
            .map_err(|error| index_file_error(&lock_path, error))?;
        Ok(value)
    })();
    drop(lock);
    let mut cleanup_errors = Vec::new();
    if owns_temporary_dir {
        for path in [temporary_dir.join("index.lock"), temporary_index] {
            if let Err(error) = std::fs::remove_file(&path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    cleanup_errors.push(format!("{}: {error}", path.display()));
                }
            }
        }
        if let Err(error) = std::fs::remove_dir(&temporary_dir) {
            cleanup_errors.push(format!("{}: {error}", temporary_dir.display()));
        }
    }
    let publish = write.and_then(|value| {
        if !cleanup_errors.is_empty() {
            return Err(index_input_error("temporary index cleanup failed").into());
        }
        #[cfg(test)]
        if take_test_fail_index_publish() {
            return Err(index_input_error("injected index publish failure").into());
        }
        std::fs::rename(&lock_path, &index_path)
            .map_err(|error| index_file_error(&index_path, error))?;
        crate::locks::release_git_lock_owner(&lock_path, &lock_owner.token);
        Ok(value)
    });
    match publish {
        Ok(value) => Ok(value),
        Err(error) => {
            if let Err(cleanup) = crate::locks::remove_owned_git_index_lock(&lock_path, &lock_owner)
            {
                cleanup_errors.push(format!("{}: {cleanup}", lock_path.display()));
            }
            crate::locks::release_git_lock_owner(&lock_path, &lock_owner.token);
            if !cleanup_errors.is_empty() {
                return Err(GitRepositoryError::Index(GitErrorDetails {
                    code: "IndexWriteCleanup".to_owned(),
                    message: format!("{error}; cleanup failed: {}", cleanup_errors.join(", ")),
                })
                .into());
            }
            Err(error)
        }
    }
}

pub(super) fn rollback_conflict_error(message: &str) -> GitRepositoryError {
    GitRepositoryError::Rollback(GitErrorDetails {
        code: "RollbackConflict".to_owned(),
        message: message.to_owned(),
    })
}

pub(super) fn same_index_entry(left: &git2::IndexEntry, right: &git2::IndexEntry) -> bool {
    left.ctime == right.ctime
        && left.mtime == right.mtime
        && left.dev == right.dev
        && left.ino == right.ino
        && left.mode == right.mode
        && left.uid == right.uid
        && left.gid == right.gid
        && left.file_size == right.file_size
        && left.id == right.id
        && left.flags == right.flags
        && left.flags_extended == right.flags_extended
}

pub(super) fn map_change_kinds(
    status: LibgitStatus,
    new: LibgitStatus,
    modified: LibgitStatus,
    deleted: LibgitStatus,
    renamed: LibgitStatus,
    type_changed: LibgitStatus,
) -> Vec<ChangeKind> {
    let mut changes = Vec::new();
    if status.contains(new) {
        changes.push(ChangeKind::New);
    }
    if status.contains(modified) {
        changes.push(ChangeKind::Modified);
    }
    if status.contains(deleted) {
        changes.push(ChangeKind::Deleted);
    }
    if status.contains(renamed) {
        changes.push(ChangeKind::Renamed);
    }
    if status.contains(type_changed) {
        changes.push(ChangeKind::TypeChanged);
    }
    changes
}

pub(super) fn file_history_error(message: &str) -> GitRepositoryError {
    GitRepositoryError::InvalidInput(GitErrorDetails {
        code: "FileHistory".to_owned(),
        message: message.to_owned(),
    })
}

pub(super) fn merge_file_history_selections(
    selections: Vec<FileHistorySelection>,
) -> Vec<FileHistorySelection> {
    let mut paths: BTreeMap<String, Option<Vec<std::ops::Range<usize>>>> = BTreeMap::new();
    for selection in selections {
        match paths.entry(selection.path) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(selection.ranges);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if let (Some(existing), Some(ranges)) = (entry.get_mut(), selection.ranges) {
                    existing.extend(ranges);
                }
            }
        }
    }
    paths
        .into_iter()
        .map(|(path, ranges)| FileHistorySelection {
            path,
            ranges: ranges.map(|mut ranges| {
                ranges.sort_by_key(|range| (range.start, range.end));
                let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
                for range in ranges {
                    if let Some(previous) = merged.last_mut().filter(|old| old.end >= range.start) {
                        previous.end = previous.end.max(range.end);
                    } else {
                        merged.push(range);
                    }
                }
                merged
            }),
        })
        .collect()
}

pub(super) fn literal_occurrences(bytes: &[u8], needle: &[u8]) -> usize {
    let mut count = 0;
    let mut rest = bytes;
    while let Some(start) = rest.windows(needle.len()).position(|part| part == needle) {
        count += 1;
        rest = &rest[start + needle.len()..];
    }
    count
}

pub(super) fn file_history_hunks(
    patch: &git2::Patch<'_>,
) -> Result<Vec<FileHistoryHunk>, GitRepositoryError> {
    (0..patch.num_hunks())
        .map(|index| {
            let (hunk, _) = patch
                .hunk(index)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let start = |line: u32, count: u32| -> Result<usize, GitRepositoryError> {
                let start = if count == 0 {
                    line
                } else {
                    line.checked_sub(1)
                        .ok_or_else(|| file_history_error("invalid native hunk coordinate"))?
                };
                usize::try_from(start)
                    .map_err(|_| file_history_error("native hunk coordinate is not representable"))
            };
            let old = start(hunk.old_start(), hunk.old_lines())?;
            let new = start(hunk.new_start(), hunk.new_lines())?;
            Ok(FileHistoryHunk {
                old: old..old + hunk.old_lines() as usize,
                new: new..new + hunk.new_lines() as usize,
            })
        })
        .collect()
}

pub(super) fn map_file_history_range(
    range: &std::ops::Range<usize>,
    hunks: &[FileHistoryHunk],
) -> Result<std::ops::Range<usize>, GitRepositoryError> {
    let endpoint = |point: usize, start: bool| -> Result<usize, GitRepositoryError> {
        let mut offset = 0_i128;
        for hunk in hunks {
            if point < hunk.new.start || (point == hunk.new.start && !hunk.new.is_empty()) {
                break;
            }
            if hunk.new.is_empty() && point == hunk.new.start {
                // A deletion at a boundary is outside the selected lines.
                return Ok(if start { hunk.old.end } else { hunk.old.start });
            }
            if point <= hunk.new.end {
                return Ok(if point == hunk.new.end {
                    hunk.old.end
                } else if start {
                    hunk.old.start
                } else {
                    hunk.old.end
                });
            }
            offset += hunk.old.len() as i128 - hunk.new.len() as i128;
        }
        usize::try_from(point as i128 + offset)
            .map_err(|_| file_history_error("mapped line coordinate is not representable"))
    };
    Ok(endpoint(range.start, true)?..endpoint(range.end, false)?)
}

pub(super) fn render_file_history_range(
    full: &mut git2::Patch<'_>,
    old: &[u8],
    new: &[u8],
    old_range: &std::ops::Range<usize>,
    new_range: &std::ops::Range<usize>,
) -> Result<(String, String), GitRepositoryError> {
    let old_lines = old
        .split_inclusive(|byte| *byte == b'\n')
        .collect::<Vec<_>>();
    let new_lines = new
        .split_inclusive(|byte| *byte == b'\n')
        .collect::<Vec<_>>();
    let old_selected = old_lines
        .get(old_range.clone())
        .ok_or_else(|| file_history_error("ancestor range exceeds file contents"))?
        .concat();
    let new_selected = new_lines
        .get(new_range.clone())
        .ok_or_else(|| file_history_error("selected range exceeds file contents"))?
        .concat();
    let mut options = DiffOptions::new();
    // All selected context is contractual. Derive context from the input,
    // rather than relying on a fixed unified-diff context size.
    let context = u32::try_from(old_range.len().max(new_range.len()))
        .map_err(|_| file_history_error("selected context exceeds native patch representation"))?;
    options.context_lines(context).force_text(true);
    let mut patch =
        git2::Patch::from_buffers(&old_selected, None, &new_selected, None, Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    if patch.num_hunks() != 1 {
        return Err(file_history_error(
            "selected patch must contain one contextual hunk",
        ));
    }
    let buffer = patch
        .to_buf()
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    let text = String::from_utf8_lossy(&buffer);
    let body_start = text
        .find("\n@@")
        .and_then(|index| text[index + 1..].find('\n').map(|end| index + 2 + end))
        .ok_or_else(|| file_history_error("selected native patch has no hunk"))?;
    let coordinate = |range: &std::ops::Range<usize>| {
        if range.is_empty() {
            range.start
        } else {
            range.start + 1
        }
    };
    let body = format!(
        "@@ -{},{} +{},{} @@\n{}",
        coordinate(old_range),
        old_range.len(),
        coordinate(new_range),
        new_range.len(),
        &text[body_start..]
    )
    .replace("\r\n", "\n");
    let mut header = Vec::new();
    full.print(&mut |_, _, line| {
        if line.origin() == 'F' {
            header.extend_from_slice(line.content());
        }
        true
    })
    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    // Line-log headers retain file identity, not whole-file rename scoring.
    let header = String::from_utf8_lossy(&header)
        .split_inclusive('\n')
        .filter(|line| {
            ![
                "similarity index ",
                "dissimilarity index ",
                "rename from ",
                "rename to ",
                "copy from ",
                "copy to ",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
        })
        .collect::<String>()
        .replace("\r\n", "\n");
    Ok((header, body))
}

pub(super) fn commit_value(commit: &git2::Commit<'_>) -> Result<GitCommit, GitRepositoryError> {
    Ok(GitCommit {
        oid: commit.id(),
        parent_oids: commit.parent_ids().collect(),
        message: commit_text(commit.id(), "message", commit.message_bytes())?,
        summary: commit_summary(commit)?,
        author: signature_value(commit.id(), "author", &commit.author())?,
        committer: signature_value(commit.id(), "committer", &commit.committer())?,
    })
}

pub(super) fn commit_summary(commit: &git2::Commit<'_>) -> Result<String, GitRepositoryError> {
    match commit.summary_bytes() {
        Some(summary) => commit_text(commit.id(), "summary", summary),
        None => Ok(String::new()),
    }
}

pub(super) fn commit_text(
    oid: Oid,
    field: &str,
    value: &[u8],
) -> Result<String, GitRepositoryError> {
    std::str::from_utf8(value)
        .map(str::to_owned)
        .map_err(|_| invalid_commit_metadata_error(oid, field))
}

pub(super) fn signature_value(
    oid: Oid,
    field: &str,
    signature: &Signature<'_>,
) -> Result<GitSignature, GitRepositoryError> {
    Ok(GitSignature {
        name: commit_text(oid, &format!("{field} name"), signature.name_bytes())?,
        email: commit_text(oid, &format!("{field} email"), signature.email_bytes())?,
        timestamp_seconds: signature.when().seconds(),
        offset_minutes: signature.when().offset_minutes(),
    })
}

pub(super) fn commit_signature(
    signature: &GitSignature,
) -> Result<Signature<'static>, GitRepositoryError> {
    Signature::new(
        &signature.name,
        &signature.email,
        &Time::new(signature.timestamp_seconds, signature.offset_minutes),
    )
    .map_err(|error| GitRepositoryError::Reference(error_details(error)))
}

pub(super) fn commit_signature_header(
    signature: &GitSignature,
) -> Result<String, GitRepositoryError> {
    // Git permits <>. libgit2's signature constructor does not, so this path
    // writes the native commit object without inventing an email address.
    let (name, email) = if signature.email.is_empty() {
        let name = signature.name.trim_matches(|character| {
            character <= ' ' || matches!(character, ',' | ':' | ';' | '"' | '\\' | '\'')
        });
        if name.is_empty() || signature.name.contains(['<', '>', '\0', '\n', '\r']) {
            return Err(GitRepositoryError::Reference(error_details(
                git2::Error::from_str("commit signature has an invalid name"),
            )));
        }
        (name.to_owned(), String::new())
    } else {
        let validated = commit_signature(signature)?;
        let name = validated
            .name()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let email = validated
            .email()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if name.contains(['\n', '\r']) || email.contains(['\n', '\r']) {
            return Err(GitRepositoryError::Reference(error_details(
                git2::Error::from_str("commit signature contains a line break"),
            )));
        }
        (name.to_owned(), email.to_owned())
    };
    let offset = signature.offset_minutes.unsigned_abs();
    Ok(format!(
        "{name} <{email}> {} {}{:02}{:02}\n",
        signature.timestamp_seconds,
        if signature.offset_minutes < 0 {
            '-'
        } else {
            '+'
        },
        offset / 60,
        offset % 60,
    ))
}

pub(super) fn commit_object_lookup_error(
    object_name: &str,
    oid: Oid,
    error: git2::Error,
) -> GitRepositoryError {
    if error.code() == ErrorCode::NotFound {
        GitRepositoryError::Reference(GitErrorDetails {
            code: "NotFound".to_owned(),
            message: format!("commit {object_name} object not found: {oid}"),
        })
    } else {
        GitRepositoryError::Reference(error_details(error))
    }
}

pub(super) fn invalid_commit_object_error(object_name: &str, oid: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: format!(
            "InvalidCommit{}",
            object_name[..1].to_uppercase() + &object_name[1..]
        ),
        message: format!("commit {object_name} object is not valid: {oid}"),
    })
}

pub(super) fn invalid_commit_metadata_error(oid: Oid, field: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "InvalidCommitMetadata".to_owned(),
        message: format!("commit {oid} has invalid UTF-8 in {field}"),
    })
}

pub(super) fn remote_metadata_text(
    value: &[u8],
    field: &str,
    remote_name: &str,
) -> Result<String, GitRepositoryError> {
    std::str::from_utf8(value).map(str::to_owned).map_err(|_| {
        non_utf8_remote_metadata_error(
            field,
            &format!("remote {remote_name} has invalid UTF-8 in {field}"),
        )
    })
}

pub(super) fn non_utf8_remote_metadata_error(field: &str, message: &str) -> GitRepositoryError {
    GitRepositoryError::Remote(GitErrorDetails {
        code: "NonUtf8RemoteMetadata".to_owned(),
        message: format!("{message} ({field})"),
    })
}

pub(super) fn empty_remote_name_error() -> GitRepositoryError {
    GitRepositoryError::Remote(GitErrorDetails {
        code: "EmptyRemoteName".to_owned(),
        message: "remote name must not be empty".to_owned(),
    })
}

pub(super) fn invalid_config_entry_error(message: &str) -> GitRepositoryError {
    GitRepositoryError::Config(GitErrorDetails {
        code: "InvalidConfigEntry".to_owned(),
        message: message.to_owned(),
    })
}

pub(super) fn validate_checkout_form_path(path: &Path) -> Result<(), GitRepositoryError> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "InvalidCheckoutFormPath".to_owned(),
            message: "checkout form path must be repository-relative".to_owned(),
        }));
    }
    Ok(())
}

pub(super) fn convert_checkout_eol(
    bytes: &mut Vec<u8>,
    eol: gix_filter::eol::AttributesDigest,
    config: gix_filter::eol::Configuration,
) -> Result<(), GitRepositoryError> {
    let mut converted = Vec::new();
    if gix_filter::eol::convert_to_worktree(bytes, eol, &mut converted, config).map_err(
        |error| {
            GitRepositoryError::Head(GitErrorDetails {
                code: "CheckoutConversion".to_owned(),
                message: error.to_string(),
            })
        },
    )? {
        *bytes = converted;
    }
    Ok(())
}

pub(super) fn automatic_checkout_preserves(bytes: &[u8]) -> bool {
    crate::checkout_form::automatic_checkout_preserves_bytes(bytes)
}

pub(super) struct CheckoutFormAttributes {
    pub(super) encoding: Option<CheckoutEncoding>,
    pub(super) filter_name: Option<String>,
    pub(super) eol: CheckoutEolAttr,
    pub(super) text: CheckoutTextAttr,
    pub(super) ident: bool,
}

impl Default for CheckoutFormAttributes {
    fn default() -> Self {
        Self {
            encoding: None,
            filter_name: None,
            eol: CheckoutEolAttr::Unspecified,
            text: CheckoutTextAttr::Unspecified,
            ident: false,
        }
    }
}

pub(super) fn parse_checkout_encoding_attr(
    value: AttrValue<'_>,
) -> Result<Option<CheckoutEncoding>, GitRepositoryError> {
    match value {
        AttrValue::Unspecified | AttrValue::False => Ok(None),
        AttrValue::True => Err(GitRepositoryError::CheckoutForm(
            CheckoutFormError::UnsupportedAttribute {
                attribute: "working-tree-encoding".to_owned(),
                value: "true".to_owned(),
            },
        )),
        AttrValue::String(label) => {
            CheckoutEncoding::from_label(label)
                .map(Some)
                .ok_or_else(|| {
                    GitRepositoryError::CheckoutForm(CheckoutFormError::UnsupportedAttribute {
                        attribute: "working-tree-encoding".to_owned(),
                        value: label.to_owned(),
                    })
                })
        }
        AttrValue::Bytes(label) => Err(malformed_checkout_attribute_bytes(
            "working-tree-encoding",
            label,
        )),
    }
}

/// Per-batch cache for checkout-form attribute lookups.
///
/// Avoids repeated `libgit2` `attr_setup()` stat probes when no external or
/// ancestor `.gitattributes` file can affect checkout-form attributes, while
/// delegating to `libgit2` whenever any relevant attribute file or rule exists.
pub(crate) struct CheckoutAttrCache {
    flags: AttrCheckFlags,
    pub(super) always_fallback: bool,
    all_benign: bool,
    workdir: Option<PathBuf>,
    index: Option<git2::Index>,
    dir_has_attr: std::collections::HashMap<String, bool>,
}

impl CheckoutAttrCache {
    pub(crate) fn new(repo: &GitRepository, flags: AttrCheckFlags) -> Self {
        let config = repo._repository.config().ok();
        Self::new_with_config(repo, config.as_ref(), flags, false)
    }

    pub(super) fn new_with_config(
        repo: &GitRepository,
        config: Option<&git2::Config>,
        flags: AttrCheckFlags,
        index_has_no_gitattributes: bool,
    ) -> Self {
        let mut always_fallback = flags.contains(AttrCheckFlags::INDEX_THEN_FILE);

        if !always_fallback {
            always_fallback = !config.is_some_and(|cfg| {
                global_and_repo_attr_sources_are_benign_with_config(repo, cfg, flags)
            });
        }

        if !always_fallback
            && index_has_no_gitattributes
            && flags.contains(AttrCheckFlags::INDEX_ONLY)
        {
            return Self {
                flags,
                always_fallback: false,
                all_benign: true,
                workdir: None,
                index: None,
                dir_has_attr: std::collections::HashMap::new(),
            };
        }

        let workdir = if !always_fallback && !flags.contains(AttrCheckFlags::INDEX_ONLY) {
            repo._repository.workdir().map(Path::to_path_buf)
        } else {
            None
        };

        let index = if !always_fallback && !index_has_no_gitattributes {
            match repo._repository.index() {
                Ok(index) => Some(index),
                Err(_) => {
                    always_fallback = true;
                    None
                }
            }
        } else {
            None
        };

        Self {
            flags,
            always_fallback,
            all_benign: false,
            workdir,
            index,
            dir_has_attr: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn resolve(
        &mut self,
        repository: &Repository,
        path: &Path,
    ) -> Result<CheckoutFormAttributes, GitRepositoryError> {
        if self.has_no_attribute_source(path) {
            return Ok(CheckoutFormAttributes::default());
        }
        read_checkout_form_attributes(repository, path, self.flags)
    }

    /// Reports that no attribute file can give `path` a checkout-form attribute. A `false`
    /// result only means that libgit2 must decide.
    pub(super) fn has_no_attribute_source(&mut self, path: &Path) -> bool {
        if self.all_benign {
            return true;
        }
        if self.always_fallback {
            return false;
        }
        let Some(raw) = path.to_str() else {
            return false;
        };
        let normalized = raw.replace('\\', "/");
        let components = normalized.split('/').collect::<Vec<_>>();
        if components.is_empty()
            || components
                .iter()
                .any(|component| component.is_empty() || *component == "." || *component == "..")
        {
            return false;
        }

        if self.dir_has_gitattributes("") {
            return false;
        }
        let mut prefix = String::new();
        for component in &components[..components.len() - 1] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(component);
            if self.dir_has_gitattributes(&prefix) {
                return false;
            }
        }

        true
    }

    fn dir_has_gitattributes(&mut self, dir: &str) -> bool {
        if let Some(&cached) = self.dir_has_attr.get(dir) {
            return cached;
        }
        let in_workdir = self.workdir.as_ref().is_some_and(|workdir| {
            let candidate = if dir.is_empty() {
                workdir.join(".gitattributes")
            } else {
                workdir.join(dir).join(".gitattributes")
            };
            !matches!(
                std::fs::symlink_metadata(&candidate),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            )
        });
        let in_index = !in_workdir
            && self.index.as_ref().is_some_and(|index| {
                if index.is_empty() {
                    return false;
                }
                let index_path = if dir.is_empty() {
                    ".gitattributes".to_owned()
                } else {
                    format!("{dir}/.gitattributes")
                };
                index.get_path(Path::new(&index_path), 0).is_some()
            });
        let found = in_workdir || in_index;
        self.dir_has_attr.insert(dir.to_owned(), found);
        found
    }
}

fn global_and_repo_attr_sources_are_benign_with_config(
    repo: &GitRepository,
    config: &git2::Config,
    flags: AttrCheckFlags,
) -> bool {
    match config.get_entry("core.attributesfile") {
        Ok(_) => return false,
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(_) => return false,
    }

    if !flags.contains(AttrCheckFlags::NO_SYSTEM) {
        for level in [git2::ConfigLevel::System, git2::ConfigLevel::ProgramData] {
            let Ok(dirs) = git2::opts::search_paths(level) else {
                return false;
            };
            for dir in dirs {
                if !attr_file_cannot_affect_checkout_form(&dir.join("gitattributes")) {
                    return false;
                }
            }
        }
    }

    let Ok(xdg_dirs) = git2::opts::search_paths(git2::ConfigLevel::XDG) else {
        return false;
    };
    for dir in xdg_dirs {
        if !attr_file_cannot_affect_checkout_form(&dir.join("attributes")) {
            return false;
        }
    }

    let common_info = repo.info.common_git_dir.join("info").join("attributes");
    if !attr_file_cannot_affect_checkout_form(&common_info) {
        return false;
    }
    if repo.info.git_dir != repo.info.common_git_dir {
        let local_info = repo.info.git_dir.join("info").join("attributes");
        if !attr_file_cannot_affect_checkout_form(&local_info) {
            return false;
        }
    }

    true
}

fn attr_file_cannot_affect_checkout_form(path: &Path) -> bool {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return false;
    };
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("[attr]") || line.starts_with('"') || line.contains('\\') {
            return false;
        }
        let mut tokens = line.split_ascii_whitespace();
        let Some(_pattern) = tokens.next() else {
            continue;
        };
        for attr in tokens {
            let is_benign_diff = match attr.as_bytes().first() {
                Some(b'-' | b'!') => &attr[1..] == "diff",
                _ => attr == "diff" || attr.starts_with("diff="),
            };
            if !is_benign_diff {
                return false;
            }
        }
    }
    true
}

pub(super) fn read_checkout_form_attributes(
    repository: &Repository,
    path: &Path,
    flags: AttrCheckFlags,
) -> Result<CheckoutFormAttributes, GitRepositoryError> {
    const NAMES: [&str; 6] = [
        "working-tree-encoding",
        "diff",
        "filter",
        "eol",
        "text",
        "ident",
    ];
    let values = repository
        .get_attr_many_bytes(path, &NAMES, flags)
        .map_err(|error| GitRepositoryError::Attributes(error_details(error)))?;
    let attr = |idx: usize| AttrValue::from_bytes(values.get(idx).copied().flatten());
    let encoding = parse_checkout_encoding_attr(attr(0))?;
    if let AttrValue::Bytes(diff) = attr(1) {
        return Err(malformed_checkout_attribute_bytes("diff", diff));
    }
    let filter_name = match attr(2) {
        AttrValue::String(name) => Some(name.to_owned()),
        AttrValue::Bytes(filter) => {
            return Err(malformed_checkout_attribute_bytes("filter", filter));
        }
        AttrValue::Unspecified | AttrValue::False | AttrValue::True => None,
    };
    let eol = match attr(3) {
        AttrValue::Unspecified => CheckoutEolAttr::Unspecified,
        AttrValue::False => CheckoutEolAttr::Unset,
        AttrValue::True => return Err(malformed_checkout_attribute("eol", "true")),
        AttrValue::String(value) => {
            CheckoutEolAttr::parse_value(value).map_err(GitRepositoryError::CheckoutForm)?
        }
        AttrValue::Bytes(value) => return Err(malformed_checkout_attribute_bytes("eol", value)),
    };
    let text = match attr(4) {
        AttrValue::Unspecified => CheckoutTextAttr::Unspecified,
        AttrValue::True => CheckoutTextAttr::Set,
        AttrValue::False => CheckoutTextAttr::Unset,
        AttrValue::String(value) => {
            CheckoutTextAttr::parse_value(value).map_err(GitRepositoryError::CheckoutForm)?
        }
        AttrValue::Bytes(value) => return Err(malformed_checkout_attribute_bytes("text", value)),
    };
    let ident = matches!(attr(5), AttrValue::True);
    Ok(CheckoutFormAttributes {
        encoding,
        filter_name,
        eol,
        text,
        ident,
    })
}

pub(super) fn checkout_form_attribute<'repo>(
    repository: &'repo Repository,
    path: &Path,
    name: &str,
    flags: AttrCheckFlags,
) -> Result<AttrValue<'repo>, GitRepositoryError> {
    let value = repository
        .get_attr_bytes(path, name, flags)
        .map_err(|error| GitRepositoryError::Attributes(error_details(error)))?;
    Ok(AttrValue::from_bytes(value))
}

pub(super) fn malformed_checkout_attribute(attribute: &str, value: &str) -> GitRepositoryError {
    GitRepositoryError::CheckoutForm(CheckoutFormError::MalformedAttribute {
        attribute: attribute.to_owned(),
        value: value.to_owned(),
    })
}

pub(super) fn malformed_checkout_attribute_bytes(
    attribute: &str,
    value: &[u8],
) -> GitRepositoryError {
    malformed_checkout_attribute(attribute, &String::from_utf8_lossy(value))
}

pub(super) fn malformed_checkout_config(key: &str, value: &str) -> GitRepositoryError {
    GitRepositoryError::CheckoutForm(CheckoutFormError::MalformedConfig {
        key: key.to_owned(),
        value: value.to_owned(),
    })
}

pub(super) fn config_file_error(path: &Path, error: std::io::Error) -> GitRepositoryError {
    GitRepositoryError::Config(GitErrorDetails {
        code: format!("Io({:?})", error.kind()),
        message: format!(
            "could not read repository config {}: {error}",
            path.display()
        ),
    })
}

pub(super) fn error_details(error: git2::Error) -> GitErrorDetails {
    GitErrorDetails {
        code: format!("{:?}", error.code()),
        message: error.message().to_owned(),
    }
}

pub(super) fn map_repository_state(state: LibgitRepositoryState) -> RepositoryState {
    match state {
        LibgitRepositoryState::Clean => RepositoryState::Clean,
        LibgitRepositoryState::Merge => RepositoryState::Merge,
        LibgitRepositoryState::Revert => RepositoryState::Revert,
        LibgitRepositoryState::RevertSequence => RepositoryState::RevertSequence,
        LibgitRepositoryState::CherryPick => RepositoryState::CherryPick,
        LibgitRepositoryState::CherryPickSequence => RepositoryState::CherryPickSequence,
        LibgitRepositoryState::Bisect => RepositoryState::Bisect,
        LibgitRepositoryState::Rebase => RepositoryState::Rebase,
        LibgitRepositoryState::RebaseInteractive => RepositoryState::RebaseInteractive,
        LibgitRepositoryState::RebaseMerge => RepositoryState::RebaseMerge,
        LibgitRepositoryState::ApplyMailbox => RepositoryState::ApplyMailbox,
        LibgitRepositoryState::ApplyMailboxOrRebase => RepositoryState::ApplyMailboxOrRebase,
    }
}

pub(super) struct CheckoutConversionCache {
    local_autocrlf: AutoCrlfPolicy,
    local_core_eol: Option<CoreEolPolicy>,
    effective_autocrlf: AutoCrlfPolicy,
    effective_core_eol: Option<CoreEolPolicy>,
    attr_flags: AttrCheckFlags,
    attr_cache: CheckoutAttrCache,
    filter_drivers: std::collections::HashMap<String, crate::checkout_filter::Driver>,
}

fn config_string_opt(
    config: &git2::Config,
    key: &str,
) -> Result<Option<String>, GitRepositoryError> {
    match config.get_string(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(GitRepositoryError::Config(error_details(error))),
    }
}

impl CheckoutConversionCache {
    pub(super) fn load(
        repo: &GitRepository,
        attr_flags: AttrCheckFlags,
        index_has_no_gitattributes: bool,
    ) -> Result<Self, GitRepositoryError> {
        let (local_autocrlf_raw, local_core_eol_raw) =
            repo.local_config_pair("core.autocrlf", "core.eol")?;
        let local_autocrlf = AutoCrlfPolicy::parse_config(local_autocrlf_raw.as_deref())
            .map_err(GitRepositoryError::CheckoutForm)?;
        let local_core_eol = CoreEolPolicy::parse_config(local_core_eol_raw.as_deref())
            .map_err(GitRepositoryError::CheckoutForm)?;
        let config = repo
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let effective_autocrlf =
            AutoCrlfPolicy::parse_config(config_string_opt(&config, "core.autocrlf")?.as_deref())
                .map_err(GitRepositoryError::CheckoutForm)?;
        let effective_core_eol =
            CoreEolPolicy::parse_config(config_string_opt(&config, "core.eol")?.as_deref())
                .map_err(GitRepositoryError::CheckoutForm)?;
        let attr_cache = CheckoutAttrCache::new_with_config(
            repo,
            Some(&config),
            attr_flags,
            index_has_no_gitattributes,
        );
        Ok(Self {
            local_autocrlf,
            local_core_eol,
            effective_autocrlf,
            effective_core_eol,
            attr_flags,
            attr_cache,
            filter_drivers: std::collections::HashMap::new(),
        })
    }

    pub(super) fn resolve_conversion(
        &mut self,
        repo: &GitRepository,
        path: &Path,
        flags: AttrCheckFlags,
    ) -> Result<CheckoutConversion, GitRepositoryError> {
        validate_checkout_form_path(path)?;
        let attrs = if flags == self.attr_flags {
            self.attr_cache.resolve(&repo._repository, path)?
        } else {
            read_checkout_form_attributes(&repo._repository, path, flags)?
        };
        let _policy = CheckoutEolInputs {
            text: attrs.text,
            eol: attrs.eol,
            autocrlf: self.local_autocrlf,
            core_eol: self.local_core_eol,
        }
        .resolve_checkout_form_policy(attrs.encoding);
        let (eol, eol_config) = CheckoutEolInputs {
            text: attrs.text,
            eol: attrs.eol,
            autocrlf: self.effective_autocrlf,
            core_eol: self.effective_core_eol,
        }
        .resolve_gix_eol();
        let driver = match attrs.filter_name {
            Some(name) => Some(self.smudge_driver(repo, &name)?),
            None => None,
        };
        Ok(CheckoutConversion {
            ident: attrs.ident,
            eol,
            eol_config,
            encoding: attrs.encoding,
            driver,
        })
    }

    fn smudge_driver(
        &mut self,
        repo: &GitRepository,
        name: &str,
    ) -> Result<crate::checkout_filter::Driver, GitRepositoryError> {
        if let Some(driver) = self.filter_drivers.get(name) {
            return Ok(driver.clone());
        }
        let process = repo
            .config_value(&format!("filter.{name}.process"))?
            .filter(|command| !command.is_empty());
        let command = match &process {
            Some(command) => Some(command.clone()),
            None => repo
                .config_value(&format!("filter.{name}.smudge"))?
                .filter(|command| !command.is_empty()),
        };
        let config = repo
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let required = match config.get_bool(&format!("filter.{name}.required")) {
            Ok(value) => value,
            Err(error) if error.code() == ErrorCode::NotFound => false,
            Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
        };
        let driver = crate::checkout_filter::Driver {
            name: name.to_owned(),
            command,
            process: process.is_some(),
            required,
        };
        self.filter_drivers.insert(name.to_owned(), driver.clone());
        Ok(driver)
    }
}

pub(crate) fn digest_to_hex(digest: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(digest.len() * 2);
    for &byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}
