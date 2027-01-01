use super::*;

#[test]
fn list_worktrees_skips_missing_linked_worktree_checkout() {
    let (test_repository, repository) =
        committed_test_repository("list-worktrees-missing-checkout");
    commit_file(&repository, "tracked.txt", "tracked");
    let target = repository
        .head()
        .required("read list-worktrees-missing-checkout target HEAD")
        .target()
        .required("list-worktrees-missing-checkout target HEAD has a target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let repository_name = test_repository
        .path()
        .file_name()
        .required("test repository has a directory name")
        .to_string_lossy();
    let worktree_live = test_repository
        .path()
        .with_file_name(format!("{}-worktree-live", repository_name));
    let worktree_stale = test_repository
        .path()
        .with_file_name(format!("{}-worktree-stale", repository_name));

    discovered
        .worktree_add_detached(&worktree_live, target)
        .required("create live detached linked worktree");
    discovered
        .worktree_add_detached(&worktree_stale, target)
        .required("create stale detached linked worktree");

    fs::remove_dir_all(&worktree_stale).required("delete stale linked worktree checkout");
    let stale_worktree_name = worktree_stale
        .file_name()
        .required("stale linked worktree has a directory name")
        .to_string_lossy();
    let stale_admin_directory = test_repository
        .path()
        .join(".git")
        .join("worktrees")
        .join(stale_worktree_name.as_ref());
    assert!(stale_admin_directory.exists());

    let listed: Vec<GitWorktreeInfo> = discovered
        .list_worktrees()
        .required("list_worktrees must skip missing linked worktree");
    assert_eq!(listed.len(), 2);
    let main_path = repository
        .workdir()
        .required("list-worktrees-missing-checkout repository has a worktree")
        .to_path_buf();
    assert!(listed
        .iter()
        .any(|entry| crate::workspace_paths::paths_equal(&entry.path, &main_path)));
    assert!(listed
        .iter()
        .any(|entry| crate::workspace_paths::paths_equal(&entry.path, &worktree_live)));
    assert!(stale_admin_directory.exists());

    fs::remove_dir_all(&worktree_live)
        .required("remove live linked worktree after missing checkout test");
    drop(discovered);
    drop(repository);
}

#[test]
fn find_worktree_at_opens_only_the_worktree_that_matches() {
    let (test_repository, repository) = committed_test_repository("find-worktree-at");
    commit_file(&repository, "tracked.txt", "tracked");
    let target = repository
        .head()
        .required("read the find-worktree-at HEAD")
        .target()
        .required("the find-worktree-at HEAD has a target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let name = test_repository
        .path()
        .file_name()
        .required("test repository has a directory name")
        .to_string_lossy();
    let linked = |suffix: &str| {
        let path = test_repository
            .path()
            .with_file_name(format!("{name}-{suffix}"));
        discovered
            .worktree_add_detached(&path, target)
            .required("create a linked worktree");
        path
    };
    let wanted = linked("wanted");
    let damaged = linked("damaged");
    let damaged_name = damaged
        .file_name()
        .required("the damaged worktree has a directory name");
    fs::write(
        test_repository
            .path()
            .join(".git/worktrees")
            .join(damaged_name)
            .join("HEAD"),
        "junk",
    )
    .required("damage an unrelated worktree");
    let find = |path: &Path| {
        discovered.find_worktree_at(|entry| crate::workspace_paths::paths_equal(entry, path))
    };

    // Opening every worktree reads the damaged one, so these results prove that only one is opened.
    assert!(discovered.list_worktrees().is_err());
    let found = find(&wanted).required("ignore the damaged worktree");
    let found = found.required("find the linked worktree");
    assert!(found.detached);
    assert_eq!(found.head, Some(target));
    let main = find(test_repository.path()).required("find the main worktree");
    assert!(!main.required("the main worktree exists").detached);
    assert!(find(&damaged).is_err());
    assert!(find(&test_repository.path().join("absent"))
        .required("search for an absent worktree")
        .is_none());

    for path in [wanted, damaged] {
        fs::remove_dir_all(path).required("remove a linked worktree");
    }
}

#[test]
fn worktree_add_detached_rejects_invalid_targets_paths_and_destinations_without_mutation() {
    let (test_repository, repository) = committed_test_repository("worktree-add-detached-invalid");
    commit_file(&repository, "tracked.txt", "committed");
    let target = repository
        .head()
        .required("read invalid worktree-add-detached target")
        .target()
        .required("invalid worktree-add-detached target has a target");
    let before_head = repository
        .head()
        .required("read invalid worktree-add-detached HEAD")
        .target();
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_status = discovered
        .worktree_status()
        .required("read invalid worktree-add-detached status");
    let before_index = discovered
        .list_index_entries()
        .required("read invalid worktree-add-detached index");
    let invalid_target = repository
        .blob(b"not a commit")
        .required("create invalid worktree-add-detached target");
    let missing_target = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing worktree-add-detached target");
    let missing_path = test_repository.path().join("missing-detached");

    let invalid_error = discovered
        .worktree_add_detached(&missing_path, invalid_target)
        .required_err("non-commit worktree-add-detached target must fail");
    assert!(matches!(
        invalid_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    assert!(!missing_path.exists());
    let missing_error = discovered
        .worktree_add_detached(&missing_path, missing_target)
        .required_err("missing worktree-add-detached target must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert!(!missing_path.exists());

    let existing_error = discovered
        .worktree_add_detached(test_repository.path(), target)
        .required_err("existing worktree-add-detached destination must fail");
    assert!(matches!(
        existing_error,
        GitRepositoryError::Reference(details) if details.code == "AlreadyExists"
    ));
    let invalid_path_error = discovered
        .worktree_add_detached(PathBuf::new(), target)
        .required_err("empty worktree-add-detached path must fail");
    assert!(matches!(
        invalid_path_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidWorktreePath"
    ));

    assert_eq!(
        repository
            .head()
            .required("read HEAD after invalid worktree-add-detached requests")
            .target(),
        before_head
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read status after invalid worktree-add-detached requests"),
        before_status
    );
    assert_eq!(
        discovered
            .list_index_entries()
            .required("read index after invalid worktree-add-detached requests"),
        before_index
    );
    drop(repository);
}

#[test]
fn worktree_add_no_checkout_creates_an_unpopulated_detached_worktree() {
    let (test_repository, repository) = committed_test_repository("worktree-add-no-checkout");
    commit_file(&repository, "base.txt", "base");
    commit_file(&repository, "target.txt", "target");
    let target = repository
        .head()
        .required("read worktree-add-no-checkout target HEAD")
        .target()
        .required("worktree-add-no-checkout target HEAD has a target");
    let main_head_name = repository
        .head()
        .required("read worktree-add-no-checkout main HEAD")
        .name()
        .required("worktree-add-no-checkout main HEAD has a name")
        .to_owned();
    let main_head_target = repository
        .find_reference(&main_head_name)
        .required("read worktree-add-no-checkout main reference")
        .target();
    let main_index = GitRepository::discover(test_repository.path())
        .required("discover worktree-add-no-checkout main repository")
        .list_index_entries()
        .required("read worktree-add-no-checkout main index");
    let worktree_path = test_repository.path().with_file_name(format!(
        "{}-no-checkout",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .worktree_add_no_checkout(&worktree_path, target)
        .required("create no-checkout worktree");

    let linked_repository =
        Repository::open(&worktree_path).required("open linked no-checkout worktree");
    assert!(linked_repository
        .head_detached()
        .required("read linked no-checkout detached HEAD state"));
    assert_eq!(
        linked_repository
            .head()
            .required("read linked no-checkout HEAD")
            .target(),
        Some(target)
    );
    assert!(!worktree_path.join("base.txt").exists());
    assert!(!worktree_path.join("target.txt").exists());
    assert_eq!(
        repository
            .head()
            .required("read main HEAD after no-checkout worktree creation")
            .name()
            .required("main HEAD after no-checkout worktree creation has a name"),
        main_head_name
    );
    assert_eq!(
        repository
            .find_reference(&main_head_name)
            .required("read main reference after no-checkout worktree creation")
            .target(),
        main_head_target
    );
    assert_eq!(
        discovered
            .list_index_entries()
            .required("read main index after no-checkout worktree creation"),
        main_index
    );
    drop(linked_repository);
    fs::remove_dir_all(&worktree_path).required("remove linked no-checkout worktree");
    drop(repository);
}

#[test]
fn worktree_add_no_checkout_rejects_invalid_targets_without_mutation() {
    let (test_repository, repository) =
        committed_test_repository("worktree-add-no-checkout-invalid");
    commit_file(&repository, "tracked.txt", "committed");
    let target = repository
        .head()
        .required("read invalid worktree-add-no-checkout target")
        .target()
        .required("invalid worktree-add-no-checkout target has a target");
    let before_head = repository
        .head()
        .required("read invalid worktree-add-no-checkout HEAD")
        .target();
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_status = discovered
        .worktree_status()
        .required("read invalid worktree-add-no-checkout status");
    let before_index = discovered
        .list_index_entries()
        .required("read invalid worktree-add-no-checkout index");
    let invalid_target = repository
        .blob(b"not a commit")
        .required("create invalid worktree-add-no-checkout target");
    let missing_target = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing worktree-add-no-checkout target");
    let missing_path = test_repository.path().join("missing-no-checkout");

    let invalid_error = discovered
        .worktree_add_no_checkout(&missing_path, invalid_target)
        .required_err("non-commit no-checkout target must fail");
    assert!(matches!(
        invalid_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    assert!(!missing_path.exists());
    let missing_error = discovered
        .worktree_add_no_checkout(&missing_path, missing_target)
        .required_err("missing no-checkout target must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    assert!(!missing_path.exists());

    let existing_error = discovered
        .worktree_add_no_checkout(test_repository.path(), target)
        .required_err("existing no-checkout destination must fail");
    assert!(matches!(
        existing_error,
        GitRepositoryError::Reference(details) if details.code == "AlreadyExists"
    ));
    let invalid_path_error = discovered
        .worktree_add_no_checkout(PathBuf::new(), target)
        .required_err("empty no-checkout worktree path must fail");
    assert!(matches!(
        invalid_path_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidWorktreePath"
    ));

    assert_eq!(
        repository
            .head()
            .required("read HEAD after invalid no-checkout requests")
            .target(),
        before_head
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read status after invalid no-checkout requests"),
        before_status
    );
    assert_eq!(
        discovered
            .list_index_entries()
            .required("read index after invalid no-checkout requests"),
        before_index
    );
    drop(repository);
}

#[test]
fn native_read_surface_preserves_repository_state() {
    let (test_repository, repository) = committed_test_repository("native-read-surface-state");
    let base = repository
        .head()
        .required("read native read-surface base HEAD")
        .target()
        .required("read native read-surface base target");
    let payload = "native read surface";
    commit_file(&repository, "tracked.txt", payload);
    let head = repository
        .head()
        .required("read native read-surface HEAD")
        .target()
        .required("read native read-surface target");
    let tracked_blob = repository
        .find_commit(head)
        .required("find native read-surface commit")
        .tree()
        .required("read native read-surface tree")
        .get_path(Path::new("tracked.txt"))
        .required("find native read-surface tracked blob")
        .id();
    let expected_head = head.to_string();
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before = repository_snapshot(&repository);
    let paths = vec![PathBuf::from("tracked.txt")];

    assert_eq!(
        discovered.info().head.as_deref(),
        Some(expected_head.as_str())
    );
    assert!(!discovered.info().detached);
    discovered
        .list_references("refs/")
        .required("list native read-surface references");
    discovered
        .list_tree(head)
        .required("list native read-surface tree");
    let tree_entry = discovered
        .tree_path(head, Path::new("tracked.txt"))
        .required("look up native read-surface tree path")
        .required("native read-surface tree path exists");
    assert_eq!(tree_entry.oid, tracked_blob);
    discovered
        .lookup_tree_entries_at_batch(head, &paths)
        .required("look up native read-surface tree paths");
    assert_eq!(
        discovered
            .lookup_blob_at(head, Path::new("tracked.txt"))
            .required("look up native read-surface blob"),
        Some(tracked_blob)
    );
    discovered
        .lookup_blobs_at_batch(head, &paths)
        .required("look up native read-surface blobs");
    assert_eq!(
        discovered
            .read_blobs_at_batch(head, &paths)
            .required("read native read-surface blobs")[Path::new("tracked.txt")]
        .as_deref(),
        Some(payload.as_bytes())
    );
    assert_eq!(
        discovered
            .read_blob(tracked_blob)
            .required("read native read-surface blob"),
        payload.as_bytes()
    );
    let mut chunks = Vec::new();
    discovered
        .visit_blob_chunks(tracked_blob, 4, |chunk| chunks.extend_from_slice(chunk))
        .required("visit native read-surface blob chunks");
    assert_eq!(chunks, payload.as_bytes());
    assert_eq!(
        discovered
            .object_kind(tracked_blob)
            .required("read native read-surface object kind"),
        git2::ObjectType::Blob
    );
    discovered
        .object_sizes(&[tracked_blob, head])
        .required("read native read-surface object sizes");
    discovered
        .list_objects(base, head)
        .required("list native read-surface reachable objects");
    discovered
        .read_blobs(&[tracked_blob])
        .required("read native read-surface blob batch");

    assert_eq!(repository_snapshot(&repository), before);
    drop(repository);
}

#[test]
fn object_blob_read_return_complete_native_object_data() {
    let (test_repository, repository) = committed_test_repository("object-blob-read");
    let payload = (0..(32 * 1024 + 17))
        .map(|index| (index % 251) as u8)
        .collect::<Vec<_>>();
    let blob = repository
        .blob(&payload)
        .required("create large blob object");
    let commit = repository
        .head()
        .required("read object-blob test HEAD")
        .target()
        .required("read object-blob test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .object_kind(blob)
            .required("look up blob object kind"),
        git2::ObjectType::Blob
    );
    assert_eq!(
        discovered
            .object_kind(commit)
            .required("look up commit object kind"),
        git2::ObjectType::Commit
    );
    assert_eq!(
        discovered
            .read_blob(blob)
            .required("read complete blob object"),
        payload
    );
    drop(repository);
}

#[test]
fn large_repository_native_tree_diff_and_blob_visit_exceed_measured_repo() {
    // Measured on 2026-09-30: this repository had 1,515 tracked files and
    // its largest tracked file was 558,056 bytes. These workloads exceed
    // both observed sizes. They are proof fixtures, not product limits.
    const FILE_COUNT: usize = 2_048;
    const BLOB_BYTES: usize = 2 * 1024 * 1024;
    const CHUNK_BYTES: usize = 558_056;

    let test_repository = TestRepository::new("large-repository-native");
    let repository =
        Repository::init(test_repository.path()).required("initialize large repository");
    commit(&repository);
    let parent = repository
        .head()
        .required("read large repository parent")
        .peel_to_commit()
        .required("resolve large repository parent");
    let shared_blob = repository
        .blob(b"native large-repository fixture\n")
        .required("create shared large-repository blob");
    let large_payload = (0..BLOB_BYTES)
        .map(|index| (index % 251) as u8)
        .collect::<Vec<_>>();
    let large_blob = repository
        .blob(&large_payload)
        .required("create measured large blob");
    let mut tree_builder = repository
        .treebuilder(None)
        .required("create large repository tree");
    for index in 0..FILE_COUNT {
        tree_builder
            .insert(format!("entry-{index:04}.txt"), shared_blob, 0o100644)
            .required("insert large repository tree entry");
    }
    tree_builder
        .insert("large.bin", large_blob, 0o100644)
        .required("insert measured large blob");
    let tree_id = tree_builder.write().required("write large repository tree");
    drop(tree_builder);
    let tree = repository
        .find_tree(tree_id)
        .required("read large repository tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create large repository signature");
    let head = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "large repository",
            &tree,
            &[&parent],
        )
        .required("commit large repository tree");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let mut expected_paths = (0..FILE_COUNT)
        .map(|index| format!("entry-{index:04}.txt"))
        .chain(["large.bin".to_owned()])
        .collect::<Vec<_>>();
    expected_paths.sort();
    let tree_paths = discovered
        .list_tree(head)
        .required("list large repository tree")
        .into_iter()
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    assert_eq!(tree_paths, expected_paths);
    let diff_paths = discovered
        .diff_commits(parent.id(), head)
        .required("diff large repository commits")
        .into_iter()
        .map(|entry| entry.new_path.required("read added large repository path"))
        .collect::<Vec<_>>();
    assert_eq!(diff_paths, expected_paths);
    let mut visited = 0;
    let mut chunks = 0;
    let mut digest = Sha256::new();
    discovered
        .visit_blob_chunks(large_blob, CHUNK_BYTES, |chunk| {
            visited += chunk.len();
            chunks += 1;
            digest.update(chunk);
        })
        .required("visit measured large blob");
    assert_eq!(visited, BLOB_BYTES);
    assert!(chunks > 1);
    assert_eq!(digest.finalize(), Sha256::digest(&large_payload));
    drop(tree);
    drop(parent);
    drop(repository);
}

#[test]
fn object_blob_read_reject_missing_and_non_blob_objects() {
    let (test_repository, repository) = committed_test_repository("object-blob-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing object ID");
    let commit = repository
        .head()
        .required("read object-blob invalidation HEAD")
        .target()
        .required("read object-blob invalidation HEAD target");

    let missing_kind = discovered
        .object_kind(missing)
        .required_err("missing object kind must fail");
    assert!(matches!(
        missing_kind,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    let missing_blob = discovered
        .read_blob(missing)
        .required_err("missing blob must fail");
    assert!(matches!(
        missing_blob,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    let non_blob = discovered
        .read_blob(commit)
        .required_err("non-blob object must fail");
    assert!(matches!(
        non_blob,
        GitRepositoryError::Reference(details) if details.code == "InvalidBlob"
    ));
    drop(repository);
}

#[test]
fn visit_blob_chunks_handles_empty_and_exact_size_blobs_without_mutation() {
    let (test_repository, repository) = committed_test_repository("visit-blob-chunks-basic");
    let empty_blob = repository.blob(&[]).required("create empty blob");
    let exact_payload = b"exact-size";
    let exact_blob = repository
        .blob(exact_payload)
        .required("create exact-size blob");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = repository
        .head()
        .required("read visit-blob-chunks HEAD before")
        .target();
    let before_head_name = repository
        .head()
        .required("read visit-blob-chunks HEAD name before")
        .name()
        .required("read visit-blob-chunks HEAD name")
        .to_owned();
    let before_references = discovered
        .list_references("refs/")
        .required("read visit-blob-chunks references before");
    let before_status = discovered
        .worktree_status()
        .required("read visit-blob-chunks status before");
    let before_index = discovered
        .list_index_entries()
        .required("read visit-blob-chunks index before");

    let mut empty_chunks = Vec::new();
    discovered
        .visit_blob_chunks(empty_blob, 4, |chunk| empty_chunks.push(chunk.to_vec()))
        .required("visit empty blob chunks");
    assert!(empty_chunks.is_empty());

    let mut exact_chunks = Vec::new();
    discovered
        .visit_blob_chunks(exact_blob, exact_payload.len(), |chunk| {
            exact_chunks.push(chunk.to_vec())
        })
        .required("visit exact-size blob chunks");
    assert_eq!(exact_chunks, vec![exact_payload.to_vec()]);
    assert_eq!(
        exact_chunks.iter().flatten().copied().collect::<Vec<_>>(),
        exact_payload
    );

    assert_eq!(
        repository
            .head()
            .required("read visit-blob-chunks HEAD after")
            .target(),
        before_head
    );
    assert_eq!(
        repository
            .head()
            .required("read visit-blob-chunks HEAD name after")
            .name()
            .required("read visit-blob-chunks HEAD name after"),
        before_head_name
    );
    assert_eq!(
        discovered
            .list_references("refs/")
            .required("read visit-blob-chunks references after"),
        before_references
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read visit-blob-chunks status after"),
        before_status
    );
    assert_eq!(
        discovered
            .list_index_entries()
            .required("read visit-blob-chunks index after"),
        before_index
    );
    drop(repository);
}

#[test]
fn visit_blob_chunks_preserves_boundaries_for_smaller_and_larger_sizes() {
    let (test_repository, repository) = committed_test_repository("visit-blob-chunks-boundaries");
    let payload = b"abcdefghij";
    let blob = repository
        .blob(payload)
        .required("create chunk-boundary blob");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let mut smaller_chunks = Vec::new();
    discovered
        .visit_blob_chunks(blob, 3, |chunk| smaller_chunks.push(chunk.to_vec()))
        .required("visit smaller blob chunks");
    assert_eq!(
        smaller_chunks,
        vec![
            b"abc".to_vec(),
            b"def".to_vec(),
            b"ghi".to_vec(),
            b"j".to_vec()
        ]
    );
    assert_eq!(
        smaller_chunks.iter().flatten().copied().collect::<Vec<_>>(),
        payload
    );

    let mut larger_chunks = Vec::new();
    discovered
        .visit_blob_chunks(blob, payload.len() + 1, |chunk| {
            larger_chunks.push(chunk.to_vec())
        })
        .required("visit larger blob chunks");
    assert_eq!(larger_chunks, vec![payload.to_vec()]);
    drop(repository);
}

#[test]
fn visit_blob_chunks_rejects_zero_size_and_missing_blobs() {
    let (test_repository, repository) = committed_test_repository("visit-blob-chunks-invalid");
    let blob = repository
        .blob(b"chunk-size validation")
        .required("create chunk-size validation blob");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing blob ID");

    let zero_size = discovered
        .visit_blob_chunks(blob, 0, |_| {})
        .required_err("zero chunk size must fail");
    assert!(matches!(
        zero_size,
        GitRepositoryError::InvalidInput(details) if details.code == "InvalidChunkSize"
    ));

    let missing_blob = discovered
        .visit_blob_chunks(missing, 4, |_| {})
        .required_err("missing blob must fail");
    assert!(matches!(
        missing_blob,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    drop(repository);
}

#[test]
fn read_blobs_returns_deduplicated_blob_results_without_reference_mutation() {
    let (test_repository, repository) = committed_test_repository("read-blobs");
    let first_payload = b"first blob";
    let second_payload = b"second blob";
    let first_blob = repository
        .blob(first_payload)
        .required("create first read-blobs blob");
    let second_blob = repository
        .blob(second_payload)
        .required("create second read-blobs blob");
    let before_head = repository
        .head()
        .required("read read-blobs HEAD before batch")
        .target();
    let before_head_name = repository
        .head()
        .required("read read-blobs HEAD name before batch")
        .name()
        .required("read read-blobs HEAD name")
        .to_owned();
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_references = discovered
        .list_references("refs/")
        .required("read read-blobs references before batch");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing read-blobs object ID");
    let commit = before_head.required("read read-blobs commit target");

    assert!(discovered
        .read_blobs(&[])
        .required("read empty blob batch")
        .is_empty());

    let blobs = discovered
        .read_blobs(&[second_blob, missing, first_blob, commit, first_blob])
        .required("read blob batch");
    assert_eq!(blobs.len(), 4);
    assert_eq!(blobs.get(&first_blob), Some(&Some(first_payload.to_vec())));
    assert_eq!(
        blobs.get(&second_blob),
        Some(&Some(second_payload.to_vec()))
    );
    assert_eq!(blobs.get(&missing), Some(&None));
    assert_eq!(blobs.get(&commit), Some(&None));

    assert_eq!(
        repository
            .head()
            .required("read read-blobs HEAD after batch")
            .target(),
        before_head
    );
    assert_eq!(
        repository
            .head()
            .required("read read-blobs HEAD name after batch")
            .name()
            .required("read read-blobs HEAD name after batch"),
        before_head_name
    );
    assert_eq!(
        discovered
            .list_references("refs/")
            .required("read read-blobs references after batch"),
        before_references
    );
    drop(repository);
}

#[test]
fn object_sizes_returns_sorted_unique_payload_lengths_and_omits_missing_objects() {
    let (test_repository, repository) = committed_test_repository("object-sizes");
    let payload = b"object size payload";
    let blob = repository.blob(payload).required("create object-size blob");
    let commit = repository
        .head()
        .required("read object-size test HEAD")
        .target()
        .required("read object-size test HEAD target");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing object-size ID");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert!(discovered
        .object_sizes(&[])
        .required("look up empty object-size input")
        .is_empty());

    let sizes = discovered
        .object_sizes(&[commit, blob, commit, missing, blob])
        .required("look up object sizes");
    let commit_size = repository
        .odb()
        .required("read object-size test object database")
        .read(commit)
        .required("read commit object")
        .data()
        .len();
    let mut expected_keys = [blob, commit];
    expected_keys.sort_unstable();
    assert_eq!(sizes.len(), 2);
    assert_eq!(sizes.get(&blob), Some(&payload.len()));
    assert_eq!(sizes.get(&commit), Some(&commit_size));
    assert_eq!(sizes.keys().copied().collect::<Vec<_>>(), expected_keys);
    drop(repository);
}

#[test]
fn object_listing_returns_base_excluded_unique_objects_with_blob_paths() {
    let (test_repository, repository) = committed_test_repository("object-listing");
    commit_file(&repository, "base.txt", "base");
    let base = repository
        .head()
        .required("read object-listing base HEAD")
        .target()
        .required("read object-listing base HEAD target");
    fs::create_dir_all(
        repository
            .workdir()
            .required("object-listing test repository has a worktree")
            .join("nested"),
    )
    .required("create object-listing nested directory");
    commit_file(&repository, "nested/z.txt", "head blob");
    let first_head = repository
        .head()
        .required("read first object-listing head")
        .target()
        .required("read first object-listing head target");
    commit_file(&repository, "nested/a.txt", "head blob");
    let head = repository
        .head()
        .required("read final object-listing head")
        .target()
        .required("read final object-listing head target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let first_tree = repository
        .find_commit(first_head)
        .required("find first object-listing head commit")
        .tree()
        .required("read first object-listing head tree");
    let final_tree = repository
        .find_commit(head)
        .required("find final object-listing head commit")
        .tree()
        .required("read final object-listing head tree");
    let new_blob = final_tree
        .get_path(Path::new("nested/a.txt"))
        .required("find object-listing blob")
        .id();
    let mut expected_oids = vec![
        first_head,
        head,
        first_tree.id(),
        final_tree.id(),
        first_tree
            .get_path(Path::new("nested"))
            .required("find first object-listing nested tree")
            .id(),
        final_tree
            .get_path(Path::new("nested"))
            .required("find final object-listing nested tree")
            .id(),
        new_blob,
    ];
    expected_oids.sort_unstable();

    let objects = discovered
        .list_objects(base, head)
        .required("list object-listing range");
    assert_eq!(
        objects.iter().map(|object| object.oid).collect::<Vec<_>>(),
        expected_oids
    );
    assert_eq!(
        objects
            .iter()
            .filter_map(|object| (object.oid == new_blob).then_some(object.path.as_deref()))
            .collect::<Vec<_>>(),
        vec![Some("nested/a.txt")]
    );
    assert_eq!(
        objects,
        discovered
            .list_objects(base, head)
            .required("repeat object-listing range")
    );
    drop(first_tree);
    drop(final_tree);
    drop(repository);
}

#[test]
fn object_listing_rejects_missing_and_non_commit_starts() {
    let (test_repository, repository) = committed_test_repository("object-listing-invalid");
    let head = repository
        .head()
        .required("read invalid object-listing HEAD")
        .target()
        .required("read invalid object-listing HEAD target");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing object-listing ID");
    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit object-listing object");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let missing_base = discovered
        .list_objects(missing, head)
        .required_err("missing object-listing base must fail");
    assert!(matches!(
        missing_base,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    let missing_head = discovered
        .list_objects(head, missing)
        .required_err("missing object-listing head must fail");
    assert!(matches!(
        missing_head,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    let non_commit_base = discovered
        .list_objects(blob, head)
        .required_err("non-commit object-listing base must fail");
    assert!(matches!(
        non_commit_base,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    let non_commit_head = discovered
        .list_objects(head, blob)
        .required_err("non-commit object-listing head must fail");
    assert!(matches!(
        non_commit_head,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn lists_and_resolves_sorted_references_without_mutating_repository() {
    let (test_repository, repository) = committed_test_repository("references");
    let head = repository.head().required("read test HEAD");
    let oid = head.target().required("read test HEAD target");
    let base_name = head.name().required("read test HEAD name").to_owned();
    drop(head);
    repository
        .reference(
            "refs/heads/z-branch",
            oid,
            false,
            "create test branch reference",
        )
        .required("create test branch reference");
    repository
        .reference_symbolic(
            "refs/heads/alias",
            &base_name,
            false,
            "create test symbolic reference",
        )
        .required("create test symbolic reference");
    repository
        .reference("refs/tags/a-tag", oid, false, "create test tag reference")
        .required("create test tag reference");

    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();
    let heads = discovered
        .list_references("refs/heads/")
        .required("list branch references");
    assert_eq!(
        heads
            .iter()
            .map(|reference| reference.name.as_str())
            .collect::<Vec<_>>(),
        vec![
            "refs/heads/alias",
            base_name.as_str(),
            "refs/heads/z-branch",
        ]
    );
    let tags = discovered
        .list_references("refs/tags/")
        .required("list tag references");
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].name, "refs/tags/a-tag");
    assert_eq!(tags[0].target, Some(oid));
    assert_eq!(tags[0].symbolic_target, None);

    let symbolic = discovered
        .resolve_reference("refs/heads/alias")
        .required("resolve symbolic reference");
    assert_eq!(symbolic.name, "refs/heads/alias");
    assert_eq!(symbolic.target, None);
    assert_eq!(
        symbolic.symbolic_target.as_deref(),
        Some(base_name.as_str())
    );

    let direct = discovered
        .resolve_reference("refs/tags/a-tag")
        .required("resolve direct reference");
    assert_eq!(direct.target, Some(oid));
    assert_eq!(direct.symbolic_target, None);
    assert_eq!(discovered.info().head, before_head);
    assert_eq!(
        discovered
            .list_references("refs/tags/")
            .required("repeat tag reference listing"),
        tags
    );
    drop(repository);
}

#[test]
fn tag_list_returns_all_tags_and_git_glob_matches_in_stable_order() {
    let (test_repository, repository) = committed_test_repository("tag-list");
    let target = repository
        .head()
        .required("read test HEAD")
        .target()
        .required("read test HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    discovered
        .create_lightweight_tag("z-release", Some(target))
        .required("create z release tag");
    discovered
        .create_lightweight_tag("a-release", Some(target))
        .required("create a release tag");
    discovered
        .create_annotated_tag(
            "v1.0.0",
            Some(target),
            &TagSignature {
                name: "Soda Test".to_owned(),
                email: "soda-test@example.invalid".to_owned(),
                timestamp_seconds: 0,
                offset_minutes: 0,
            },
            "release v1.0.0",
        )
        .required("create annotated release tag");

    assert_eq!(
        discovered.list_tags(None).required("list all tags"),
        vec!["a-release", "v1.0.0", "z-release"]
    );
    assert_eq!(
        discovered
            .list_tags(Some("v1.0.0"))
            .required("list exact tag match"),
        vec!["v1.0.0"]
    );
    assert_eq!(
        discovered
            .list_tags(Some("*-release"))
            .required("list wildcard tag matches"),
        vec!["a-release", "z-release"]
    );
    assert!(discovered
        .list_tags(Some("missing*"))
        .required("list tags with no matches")
        .is_empty());
    drop(repository);
}

#[test]
fn rejects_empty_reference_inputs_and_reports_missing_references() {
    let (test_repository, repository) = committed_test_repository("reference-errors");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let empty_prefix = discovered
        .list_references("")
        .required_err("empty reference prefix must fail");
    assert!(matches!(
        empty_prefix,
        GitRepositoryError::Reference(details) if details.code == "EmptyReferencePrefix"
    ));
    let empty_name = discovered
        .resolve_reference("")
        .required_err("empty reference name must fail");
    assert!(matches!(
        empty_name,
        GitRepositoryError::Reference(details) if details.code == "EmptyReferenceName"
    ));
    let missing = discovered
        .resolve_reference("refs/heads/missing")
        .required_err("missing reference must fail");
    assert!(matches!(
        missing,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    drop(repository);
}

#[test]
fn reference_cas_validates_and_updates_atomically() {
    let (test_repository, repository) = committed_test_repository("reference-cas");
    let first_target = repository
        .head()
        .required("read first test HEAD")
        .target()
        .required("read first test HEAD target");
    commit_file(&repository, "tracked.txt", "second");
    let second_target = repository
        .head()
        .required("read second test HEAD")
        .target()
        .required("read second test HEAD target");
    let non_commit_target = repository
        .blob(b"not a commit")
        .required("create non-commit target");
    repository
        .reference(
            "refs/heads/cas",
            first_target,
            false,
            "create CAS test reference",
        )
        .required("create CAS test reference");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let updated = discovered
        .update_reference_cas("refs/heads/cas", second_target, Some(first_target))
        .required("update expected existing reference");
    assert_eq!(updated.target, Some(second_target));

    let created = discovered
        .update_reference_cas("refs/heads/new-cas", first_target, None)
        .required("create expected-absent reference");
    assert_eq!(created.target, Some(first_target));

    let stale = discovered
        .update_reference_cas("refs/heads/cas", first_target, Some(first_target))
        .required_err("stale expectation must fail");
    assert!(matches!(
        stale,
        GitRepositoryError::Reference(details) if details.code == "StaleReference"
    ));
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/cas")
            .required("resolve unchanged stale reference")
            .target,
        Some(second_target)
    );

    let invalid_target = discovered
        .update_reference_cas("refs/heads/cas", non_commit_target, Some(second_target))
        .required_err("non-commit target must fail");
    assert!(matches!(
        invalid_target,
        GitRepositoryError::Reference(details) if details.code == "InvalidReferenceTarget"
    ));
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/cas")
            .required("resolve unchanged invalid-target reference")
            .target,
        Some(second_target)
    );

    let invalid_name = discovered
        .update_reference_cas("refs/heads/bad name", second_target, None)
        .required_err("invalid reference name must fail");
    assert!(matches!(
        invalid_name,
        GitRepositoryError::Reference(details) if details.code == "InvalidReferenceName"
    ));
    let invalid_lookup = discovered.resolve_reference("refs/heads/bad name");
    assert!(matches!(
        invalid_lookup,
        Err(GitRepositoryError::Reference(details)) if details.code == "InvalidSpec"
    ));
    drop(repository);
}

#[test]
fn update_reference_replaces_direct_reference_and_preserves_unrelated_refs() {
    let (test_repository, repository) = committed_test_repository("update-reference-direct");
    let first_target = repository
        .head()
        .required("read first update-reference test HEAD")
        .target()
        .required("read first update-reference test HEAD target");
    commit_file(&repository, "tracked.txt", "second");
    let second_target = repository
        .head()
        .required("read second update-reference test HEAD")
        .target()
        .required("read second update-reference test HEAD target");
    repository
        .reference(
            "refs/soda/update-direct",
            first_target,
            false,
            "create direct update-reference test reference",
        )
        .required("create direct update-reference test reference");
    repository
        .reference(
            "refs/soda/update-unrelated",
            first_target,
            false,
            "create unrelated update-reference test reference",
        )
        .required("create unrelated update-reference test reference");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let updated = discovered
        .update_reference("refs/soda/update-direct", second_target)
        .required("replace direct reference");

    assert_eq!(updated.name, "refs/soda/update-direct");
    assert_eq!(updated.target, Some(second_target));
    assert_eq!(updated.symbolic_target, None);
    assert_eq!(
        discovered
            .resolve_reference("refs/soda/update-direct")
            .required("resolve replaced direct reference")
            .target,
        Some(second_target)
    );
    assert_eq!(
        discovered
            .resolve_reference("refs/soda/update-unrelated")
            .required("resolve unrelated reference")
            .target,
        Some(first_target)
    );
    drop(repository);
}
