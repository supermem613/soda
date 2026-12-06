use super::*;

#[test]
fn byte_checkout_matches_native_forms_without_changing_stored_bytes() {
    for (attributes, canonical, expected) in [
        (
            "text=auto eol=lf",
            "base\0\r\nbinary\n",
            "base\0\r\nbinary\n",
        ),
        (
            "text=auto eol=crlf",
            "base\0\r\nbinary\n",
            "base\0\r\nbinary\n",
        ),
        ("-text eol=lf", "base\r\nmixed\n", "base\r\nmixed\n"),
        ("-text eol=crlf", "base\r\nmixed\n", "base\r\nmixed\n"),
        ("text eol=crlf", "base\0\n", "base\0\r\n"),
        ("text eol=lf", "stored\r\nmixed\n", "stored\r\nmixed\n"),
        ("text eol=crlf", "stored\n", "stored\r\n"),
        (
            "text=auto eol=crlf",
            "stored\r\nmixed\n",
            "stored\r\nmixed\n",
        ),
    ] {
        let (owned, repository) = committed_test_repository("byte-checkout-native");
        repository
            .config()
            .required("config")
            .set_bool("core.autocrlf", false)
            .required("disable autocrlf");
        commit_file(&repository, "tracked.txt", canonical);
        commit_file(
            &repository,
            ".gitattributes",
            &format!("tracked.txt {attributes}\n"),
        );
        let oid = repository
            .head()
            .required("head")
            .peel_to_tree()
            .required("tree")
            .get_path(Path::new("tracked.txt"))
            .required("entry")
            .id();
        fs::remove_file(owned.path().join("tracked.txt"))
            .required("require native materialization");
        repository
            .checkout_head(Some(CheckoutBuilder::new().force().path("tracked.txt")))
            .required("native checkout");
        assert_eq!(
            fs::read(owned.path().join("tracked.txt")).required("native bytes"),
            expected.as_bytes(),
            "{attributes}"
        );
        let index_before = fs::read(repository.path().join("index")).required("index snapshot");
        let reader = GitRepository::discover(owned.path()).required("reader");
        assert_eq!(
            reader
                .read_blob_worktree_form(oid, "tracked.txt")
                .required("blob checkout"),
            expected.as_bytes(),
            "{attributes}"
        );
        assert_eq!(
            reader
                .read_head_worktree_form("tracked.txt")
                .required("head checkout"),
            Some(expected.as_bytes().to_vec()),
            "{attributes}"
        );
        assert_eq!(
            reader
                .read_blob_index_worktree_form(oid, Path::new("tracked.txt"))
                .required("index checkout"),
            expected.as_bytes(),
            "{attributes}"
        );
        assert_eq!(
            reader.read_blob(oid).required("canonical bytes"),
            canonical.as_bytes()
        );
        assert_eq!(
            fs::read(repository.path().join("index")).required("preserved index"),
            index_before
        );
        assert_eq!(
            fs::read(owned.path().join("tracked.txt")).required("preserved worktree"),
            expected.as_bytes()
        );
    }
}

#[test]
fn byte_checkout_preserves_attribute_sources_and_local_config_scope() {
    let (owned, repository) = committed_test_repository("byte-checkout-sources");
    repository
        .config()
        .required("config")
        .set_bool("core.autocrlf", false)
        .required("disable autocrlf");
    commit_file(&repository, "tracked.txt", "canonical\n");
    commit_file(&repository, ".gitattributes", "tracked.txt text eol=lf\n");
    let head = repository
        .head()
        .required("head")
        .target()
        .required("head oid");
    let oid = repository
        .head()
        .required("head")
        .peel_to_tree()
        .required("tree")
        .get_path(Path::new("tracked.txt"))
        .required("entry")
        .id();
    fs::write(
        owned.path().join(".gitattributes"),
        "tracked.txt text eol=crlf\n",
    )
    .required("pending attributes");
    let reader = GitRepository::discover(owned.path()).required("reader");
    let frozen = reader
        .checkout_form_reader_at(head)
        .required("frozen reader");
    assert_eq!(
        reader
            .read_blob_worktree_form(oid, "tracked.txt")
            .required("worktree attributes"),
        b"canonical\r\n"
    );
    assert_eq!(
        frozen
            .read_blob_index_worktree_form(oid, Path::new("tracked.txt"))
            .required("frozen attributes"),
        b"canonical\n"
    );
    fs::remove_file(owned.path().join(".gitattributes")).required("remove worktree attributes");
    let reader = GitRepository::discover(owned.path()).required("fresh fallback reader");
    assert_eq!(
        reader
            .read_blob_worktree_form(oid, "tracked.txt")
            .required("index fallback"),
        b"canonical\n"
    );
    fs::write(
        repository.path().join("info").join("attributes"),
        "tracked.txt -text eol=crlf\n",
    )
    .required("info attributes");
    let reader = GitRepository::discover(owned.path()).required("fresh reader");
    assert_eq!(
        reader
            .read_blob_worktree_form(oid, "tracked.txt")
            .required("info override"),
        b"canonical\n"
    );
    assert_eq!(
        reader
            .read_blob_index_worktree_form(oid, Path::new("tracked.txt"))
            .required("index info override"),
        b"canonical\n"
    );
    assert_eq!(
        reader
            .local_config_value("core.autocrlf")
            .required("local config"),
        Some("false".to_owned())
    );
    let override_path = owned.path().join("effective.config");
    fs::write(&override_path, "[core]\n\tautocrlf = true\n").required("effective override");
    let mut effective = git2::Config::new().required("effective config");
    effective
        .add_file(
            &repository.path().join("config"),
            git2::ConfigLevel::Local,
            false,
        )
        .required("local level");
    effective
        .add_file(&override_path, git2::ConfigLevel::App, false)
        .required("application level");
    reader
        ._repository
        .set_config(&effective)
        .required("effective SDK config");
    assert_eq!(
        reader
            .config_value("core.autocrlf")
            .required("effective value"),
        Some("true".to_owned())
    );
    assert_eq!(
        reader
            .worktree_form_from_bytes("other.txt", b"canonical\n")
            .required("reader local policy"),
        b"canonical\n"
    );
    assert_eq!(
        reader
            .checkout_conversion(Path::new("other.txt"), git2::AttrCheckFlags::default())
            .required("SDK effective policy")
            .apply(owned.path(), Path::new("other.txt"), oid, b"canonical\n")
            .required("SDK conversion"),
        b"canonical\r\n"
    );
}

#[test]
fn byte_checkout_encodes_after_eol_and_smudges_once_with_strict_errors() {
    for label in ["UTF-16LE", "UTF-16BE", "UTF-16"] {
        let (owned, repository) = committed_test_repository("byte-checkout-encoding");
        repository
            .config()
            .required("config")
            .set_bool("core.autocrlf", false)
            .required("disable autocrlf");
        commit_file(&repository, "tracked.txt", "stored\r\n");
        commit_file(
            &repository,
            ".gitattributes",
            &format!("tracked.txt text eol=lf working-tree-encoding={label} filter=owned\n"),
        );
        let prefix = crate::test_filter_fixture::checkout_filter_command_prefix();
        repository
            .config()
            .required("config")
            .set_str("filter.owned.smudge", &format!("{prefix} smudge"))
            .required("smudge driver");
        repository
            .config()
            .required("config")
            .set_bool("filter.owned.required", true)
            .required("required driver");
        let reader = GitRepository::discover(owned.path()).required("reader");
        let canonical = b"stored\r\n";
        let mut expected = if label == "UTF-16" {
            vec![0xfe, 0xff]
        } else {
            Vec::new()
        };
        for unit in "stored\r\n".encode_utf16() {
            expected.extend(if label == "UTF-16LE" {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
        let oid = repository.blob(canonical).required("canonical blob");
        assert_eq!(
            reader
                .read_blob_index_worktree_form(oid, Path::new("tracked.txt"))
                .required("filter-free index reader"),
            expected
        );
        let smudged = [b"WORK:".as_slice(), expected.as_slice()].concat();
        assert_eq!(
            reader
                .read_blob_worktree_form(oid, "tracked.txt")
                .required("encoded then smudged"),
            smudged
        );
        assert_eq!(
            reader
                .read_head_worktree_form("tracked.txt")
                .required("encoded head"),
            Some(smudged)
        );
        let index_before = fs::read(repository.path().join("index")).required("index snapshot");
        let work_before = fs::read(owned.path().join("tracked.txt")).required("work snapshot");
        let invalid = repository
            .blob(b"\xff")
            .required("malformed canonical blob");
        let head = repository
            .head()
            .required("head")
            .peel_to_commit()
            .required("commit");
        let tree = head.tree().required("head tree");
        let mut builder = repository
            .treebuilder(Some(&tree))
            .required("malformed tree");
        builder
            .insert("tracked.txt", invalid, 0o100644)
            .required("malformed entry");
        let tree = repository
            .find_tree(builder.write().required("write malformed tree"))
            .required("malformed tree object");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
        let target = repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "malformed checkout",
                &tree,
                &[&head],
            )
            .required("malformed head");
        let reader = GitRepository::discover(owned.path()).required("malformed reader");
        for result in [
            reader.worktree_form_from_bytes("tracked.txt", b"\xff"),
            reader.read_blob_worktree_form(invalid, "tracked.txt"),
            reader.read_blob_index_worktree_form(invalid, Path::new("tracked.txt")),
            reader
                .read_head_worktree_form("tracked.txt")
                .map(|bytes| bytes.required("head bytes")),
        ] {
            assert!(matches!(
                result.required_err("strict encoding failure"),
                GitRepositoryError::CheckoutForm(
                    CheckoutFormError::MalformedWorkingTreeEncoding { .. }
                )
            ));
        }
        assert_eq!(
            fs::read(repository.path().join("index")).required("preserved index"),
            index_before
        );
        assert_eq!(
            fs::read(owned.path().join("tracked.txt")).required("preserved worktree"),
            work_before
        );
        assert_eq!(
            repository.head().required("preserved head").target(),
            Some(target)
        );
    }
}

#[test]
fn head_worktree_form_converts_crlf_without_reading_worktree_bytes() {
    let (test_repository, repository) = committed_test_repository("head-worktree-form-crlf");
    commit_file(&repository, "tracked.txt", "first\nsecond\n");
    commit_file(&repository, ".gitattributes", "tracked.txt eol=crlf\n");
    fs::write(
        test_repository.path().join("tracked.txt"),
        "worktree bytes\n",
    )
    .required("write head-worktree-form worktree bytes");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .read_head_worktree_form(Path::new("tracked.txt"))
            .required("read HEAD worktree form"),
        Some(b"first\r\nsecond\r\n".to_vec())
    );
}

#[test]
fn head_worktree_form_returns_none_for_missing_head_paths() {
    let (test_repository, repository) = committed_test_repository("head-worktree-form-missing");
    commit_file(&repository, "tracked.txt", "tracked\n");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .read_head_worktree_form(Path::new("missing.txt"))
            .required("read missing HEAD worktree form"),
        None
    );
}

#[test]
fn head_worktree_form_preserves_text_false_bytes() {
    let (test_repository, repository) = committed_test_repository("head-worktree-form-preserve");
    commit_file(&repository, "raw.txt", "first\r\nsecond\nthird\r");
    commit_file(&repository, ".gitattributes", "raw.txt text=false\n");
    fs::write(test_repository.path().join("raw.txt"), "worktree bytes\n")
        .required("write preserve-mode worktree bytes");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .read_head_worktree_form(Path::new("raw.txt"))
            .required("read preserved HEAD worktree form"),
        Some(b"first\r\nsecond\nthird\r".to_vec())
    );
}

#[test]
fn head_worktree_form_preserves_bytes_for_unconfigured_optional_filters() {
    let (test_repository, repository) = committed_test_repository("head-worktree-form-filter");
    commit_file(&repository, "named.txt", "stored\n");
    commit_file(
        &repository,
        ".gitattributes",
        "named.txt filter=soda-test-optional\n",
    );
    let mut config = repository.config().required("open owned filter config");
    for operation in ["process", "clean", "smudge"] {
        config
            .set_str(&format!("filter.soda-test-optional.{operation}"), "")
            .required("override ambient filter command");
    }
    config
        .set_bool("filter.soda-test-optional.required", false)
        .required("set optional owned filter policy");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .read_head_worktree_form(Path::new("named.txt"))
            .required("unconfigured optional HEAD filter preserves bytes"),
        Some(b"stored\n".to_vec())
    );
}

#[test]
fn file_mode_reads_head_tree_and_worktree_metadata() {
    let (test_repository, repository) = committed_test_repository("file-mode");
    let regular_blob = repository
        .blob(b"regular")
        .required("create regular mode blob");
    let executable_blob = repository
        .blob(b"executable")
        .required("create executable mode blob");
    let symlink_blob = repository
        .blob(b"regular.txt")
        .required("create symlink mode blob");
    let nested_blob = repository
        .blob(b"nested")
        .required("create nested mode blob");
    let mut nested_tree_builder = repository
        .treebuilder(None)
        .required("create nested mode tree builder");
    nested_tree_builder
        .insert("nested.txt", nested_blob, 0o100644)
        .required("add nested mode file");
    let nested_tree_id = nested_tree_builder
        .write()
        .required("write nested mode tree");
    drop(nested_tree_builder);

    let mut tree_builder = repository
        .treebuilder(None)
        .required("create file mode tree builder");
    tree_builder
        .insert("regular.txt", regular_blob, 0o100644)
        .required("add regular mode file");
    tree_builder
        .insert("executable.txt", executable_blob, 0o100755)
        .required("add executable mode file");
    tree_builder
        .insert("link", symlink_blob, 0o120000)
        .required("add symlink mode file");
    tree_builder
        .insert("nested", nested_tree_id, 0o040000)
        .required("add directory mode entry");
    let tree_id = tree_builder.write().required("write file mode tree");
    drop(tree_builder);
    let tree = repository
        .find_tree(tree_id)
        .required("find file mode tree");
    let parent = repository
        .head()
        .required("read file mode parent")
        .peel_to_commit()
        .required("find file mode parent");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create file mode signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "file modes",
            &tree,
            &[&parent],
        )
        .required("create file mode commit");
    drop(parent);
    drop(tree);

    let worktree = repository
        .workdir()
        .required("file mode repository has a worktree")
        .to_path_buf();
    fs::write(worktree.join("regular.txt"), "regular").required("write regular worktree file");
    fs::write(worktree.join("executable.txt"), "executable")
        .required("write executable worktree file");
    fs::create_dir_all(worktree.join("nested")).required("create worktree mode directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let executable_path = worktree.join("executable.txt");
        let mut permissions = fs::metadata(&executable_path)
            .required("read executable worktree permissions")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&executable_path, permissions)
            .required("set executable worktree permissions");
        std::os::unix::fs::symlink("regular.txt", worktree.join("link"))
            .required("create worktree symlink");
    }

    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    assert_eq!(
        discovered
            .read_head_file_mode(Path::new("regular.txt"))
            .required("read regular HEAD file mode"),
        GitFileMode::Regular
    );
    assert_eq!(
        discovered
            .read_head_file_mode(Path::new("executable.txt"))
            .required("read executable HEAD file mode"),
        GitFileMode::Executable
    );
    assert_eq!(
        discovered
            .read_head_file_mode(Path::new("link"))
            .required("read symlink HEAD file mode"),
        GitFileMode::Symlink
    );
    assert_eq!(
        discovered
            .read_head_file_mode(Path::new("nested"))
            .required("read directory HEAD file mode"),
        GitFileMode::Directory
    );
    assert_eq!(
        discovered
            .read_head_file_mode(Path::new("missing.txt"))
            .required("read missing HEAD file mode"),
        GitFileMode::Missing
    );

    assert_eq!(
        discovered
            .read_worktree_file_mode(Path::new("regular.txt"))
            .required("read regular worktree file mode"),
        GitFileMode::Regular
    );
    assert_eq!(
        discovered
            .read_worktree_file_mode(Path::new("executable.txt"))
            .required("read executable worktree file mode"),
        if cfg!(unix) {
            GitFileMode::Executable
        } else {
            GitFileMode::Regular
        }
    );
    #[cfg(unix)]
    assert_eq!(
        discovered
            .read_worktree_file_mode(Path::new("link"))
            .required("read symlink worktree file mode"),
        GitFileMode::Symlink
    );
    assert_eq!(
        discovered
            .read_worktree_file_mode(Path::new("nested"))
            .required("read directory worktree file mode"),
        GitFileMode::Directory
    );
    assert_eq!(
        discovered
            .read_worktree_file_mode(Path::new("missing.txt"))
            .required("read missing worktree file mode"),
        GitFileMode::Missing
    );

    let error = discovered
        .read_head_file_mode(Path::new("../regular.txt"))
        .required_err("invalid file mode path must fail");
    assert!(matches!(
        error,
        GitRepositoryError::Index(details) if details.code == "InvalidPath"
    ));
    drop(repository);
}

#[test]
fn lookup_blobs_at_batch_returns_sorted_unique_blob_directory_and_missing_entries() {
    let (test_repository, repository) = committed_test_repository("lookup-blobs-at-batch");
    fs::create_dir_all(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join("nested"),
    )
    .required("create nested test directory");
    commit_file(&repository, "nested/file.txt", "contents");
    let head = repository
        .head()
        .required("read lookup-blobs-at-batch HEAD")
        .target()
        .required("read lookup-blobs-at-batch HEAD target");
    let expected_blob = repository
        .blob(b"contents")
        .required("create expected lookup-blobs-at-batch blob");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();
    let before_head_name = discovered.info().head_name.clone();
    let before_references = discovered
        .list_references("refs/")
        .required("read lookup-blobs-at-batch references before");
    let paths = vec![
        PathBuf::from("nested/file.txt"),
        PathBuf::from("missing.txt"),
        PathBuf::from("nested"),
        PathBuf::from("nested/file.txt"),
        PathBuf::from("a-missing.txt"),
    ];

    let result = discovered
        .lookup_blobs_at_batch(head, &paths)
        .required("look up blobs at commit in a batch");

    assert_eq!(
        result.keys().cloned().collect::<Vec<_>>(),
        vec![
            PathBuf::from("a-missing.txt"),
            PathBuf::from("missing.txt"),
            PathBuf::from("nested"),
            PathBuf::from("nested/file.txt"),
        ]
    );
    assert_eq!(result.len(), 4);
    assert_eq!(result[Path::new("nested/file.txt")], Some(expected_blob));
    assert_eq!(result[Path::new("nested")], None);
    assert_eq!(result[Path::new("missing.txt")], None);
    assert_eq!(result[Path::new("a-missing.txt")], None);
    assert_eq!(discovered.info().head, before_head);
    assert_eq!(discovered.info().head_name, before_head_name);
    assert_eq!(
        discovered
            .list_references("refs/")
            .required("read lookup-blobs-at-batch references after"),
        before_references
    );
    drop(repository);
}

#[test]
fn lookup_blobs_at_batch_returns_empty_and_rejects_invalid_commits() {
    let (test_repository, repository) = committed_test_repository("lookup-blobs-at-batch-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    assert!(discovered
        .lookup_blobs_at_batch(
            repository
                .head()
                .required("read HEAD")
                .target()
                .required("read HEAD target"),
            &[]
        )
        .required("look up an empty batch")
        .is_empty());

    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing lookup-blobs-at-batch object ID");
    let missing_error = discovered
        .lookup_blobs_at_batch(missing, &[PathBuf::from("file.txt")])
        .required_err("missing lookup-blobs-at-batch commit must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit lookup-blobs-at-batch object");
    let non_commit_error = discovered
        .lookup_blobs_at_batch(blob, &[PathBuf::from("file.txt")])
        .required_err("non-commit lookup-blobs-at-batch start must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn read_blobs_at_batch_returns_sorted_unique_contents_and_none_entries() {
    let (test_repository, repository) = committed_test_repository("read-blobs-at-batch");
    fs::create_dir_all(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join("nested"),
    )
    .required("create nested test directory");
    commit_file(&repository, "nested/file.txt", "contents");
    let head = repository
        .head()
        .required("read read-blobs-at-batch HEAD")
        .target()
        .required("read read-blobs-at-batch HEAD target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();
    let before_head_name = discovered.info().head_name.clone();
    let before_references = discovered
        .list_references("refs/")
        .required("read read-blobs-at-batch references before");
    let paths = vec![
        PathBuf::from("nested/file.txt"),
        PathBuf::from("missing.txt"),
        PathBuf::from("nested"),
        PathBuf::from("nested/file.txt"),
        PathBuf::from("a-missing.txt"),
    ];

    let result = discovered
        .read_blobs_at_batch(head, &paths)
        .required("read blobs at commit in a batch");

    assert_eq!(
        result.keys().cloned().collect::<Vec<_>>(),
        vec![
            PathBuf::from("a-missing.txt"),
            PathBuf::from("missing.txt"),
            PathBuf::from("nested"),
            PathBuf::from("nested/file.txt"),
        ]
    );
    assert_eq!(result.len(), 4);
    assert_eq!(
        result[Path::new("nested/file.txt")],
        Some(b"contents".to_vec())
    );
    assert_eq!(result[Path::new("nested")], None);
    assert_eq!(result[Path::new("missing.txt")], None);
    assert_eq!(result[Path::new("a-missing.txt")], None);
    assert_eq!(discovered.info().head, before_head);
    assert_eq!(discovered.info().head_name, before_head_name);
    assert_eq!(
        discovered
            .list_references("refs/")
            .required("read read-blobs-at-batch references after"),
        before_references
    );
    drop(repository);
}

#[test]
fn read_blobs_at_batch_returns_empty_and_rejects_invalid_commits() {
    let (test_repository, repository) = committed_test_repository("read-blobs-at-batch-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    assert!(discovered
        .read_blobs_at_batch(
            repository
                .head()
                .required("read HEAD")
                .target()
                .required("read HEAD target"),
            &[]
        )
        .required("read an empty blob batch")
        .is_empty());

    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing read-blobs-at-batch object ID");
    let missing_error = discovered
        .read_blobs_at_batch(missing, &[PathBuf::from("file.txt")])
        .required_err("missing read-blobs-at-batch commit must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit read-blobs-at-batch object");
    let non_commit_error = discovered
        .read_blobs_at_batch(blob, &[PathBuf::from("file.txt")])
        .required_err("non-commit read-blobs-at-batch start must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn commit_diff_returns_sorted_added_deleted_and_modified_metadata() {
    let (test_repository, repository) = committed_test_repository("commit-diff-metadata");
    commit_file(&repository, "modified.txt", "before");
    commit_file(&repository, "deleted.txt", "deleted");
    let base = repository
        .head()
        .required("read commit-diff base HEAD")
        .target()
        .required("read commit-diff base target");
    fs::write(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join("modified.txt"),
        "after",
    )
    .required("write modified test file");
    fs::remove_file(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join("deleted.txt"),
    )
    .required("remove deleted test file");
    fs::write(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join("added.txt"),
        "added",
    )
    .required("write added test file");
    let mut index = repository.index().required("read commit-diff index");
    index
        .add_path(Path::new("modified.txt"))
        .required("stage modified test file");
    index
        .remove_path(Path::new("deleted.txt"))
        .required("stage deleted test file");
    index
        .add_path(Path::new("added.txt"))
        .required("stage added test file");
    let tree_id = index.write_tree().required("write commit-diff tree");
    index.write().required("write commit-diff index");
    let tree = repository
        .find_tree(tree_id)
        .required("find commit-diff tree");
    let parent = repository
        .find_commit(base)
        .required("find commit-diff parent");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create commit-diff signature");
    let target = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "commit diff",
            &tree,
            &[&parent],
        )
        .required("create commit-diff target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let entries = discovered
        .diff_commits(base, target)
        .required("diff commit trees");

    assert_eq!(
        entries
            .iter()
            .map(|entry| entry
                .new_path
                .as_deref()
                .or(entry.old_path.as_deref())
                .required("diff entry has a path"))
            .collect::<Vec<_>>(),
        vec!["added.txt", "deleted.txt", "modified.txt"]
    );
    assert_eq!(entries[0].status, git2::Delta::Added);
    assert_eq!(entries[0].old_path, None);
    assert_eq!(entries[0].new_path.as_deref(), Some("added.txt"));
    assert_eq!(entries[0].old_oid, None);
    assert_eq!(
        entries[0].new_oid,
        Some(
            repository
                .blob(b"added")
                .required("create expected added blob")
        )
    );
    assert_eq!(entries[1].status, git2::Delta::Deleted);
    assert_eq!(entries[1].old_path.as_deref(), Some("deleted.txt"));
    assert_eq!(entries[1].new_path, None);
    assert_eq!(
        entries[1].old_oid,
        Some(
            repository
                .blob(b"deleted")
                .required("create expected deleted blob")
        )
    );
    assert_eq!(entries[1].new_oid, None);
    assert_eq!(entries[2].status, git2::Delta::Modified);
    assert_eq!(entries[2].old_path.as_deref(), Some("modified.txt"));
    assert_eq!(entries[2].new_path.as_deref(), Some("modified.txt"));
    assert_eq!(
        entries[2].old_oid,
        Some(
            repository
                .blob(b"before")
                .required("create expected original blob")
        )
    );
    assert_eq!(
        entries[2].new_oid,
        Some(
            repository
                .blob(b"after")
                .required("create expected modified blob")
        )
    );
    assert_ne!(entries[2].old_oid, entries[2].new_oid);
    drop(parent);
    drop(tree);
    drop(repository);
}

#[test]
fn commit_diff_rejects_missing_and_non_commit_starts() {
    let (test_repository, repository) = committed_test_repository("commit-diff-invalid");
    let target = repository
        .head()
        .required("read commit-diff target HEAD")
        .target()
        .required("read commit-diff target");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing commit-diff object ID");

    let missing_old = discovered
        .diff_commits(missing, target)
        .required_err("missing old commit-diff start must fail");
    assert!(matches!(
        missing_old,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    let missing_new = discovered
        .diff_commits(target, missing)
        .required_err("missing new commit-diff start must fail");
    assert!(matches!(
        missing_new,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit commit-diff object");
    let non_commit_old = discovered
        .diff_commits(blob, target)
        .required_err("non-commit old commit-diff start must fail");
    assert!(matches!(
        non_commit_old,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    let non_commit_new = discovered
        .diff_commits(target, blob)
        .required_err("non-commit new commit-diff start must fail");
    assert!(matches!(
        non_commit_new,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn worktree_diff_reports_tracked_and_recursive_untracked_changes_in_order() {
    let (test_repository, repository) = committed_test_repository("worktree-diff");
    commit_file(&repository, "modified.txt", "before");
    commit_file(&repository, "deleted.txt", "deleted");
    let start = repository
        .head()
        .required("read worktree-diff start HEAD")
        .target()
        .required("read worktree-diff start");
    fs::write(test_repository.path().join("modified.txt"), "after")
        .required("modify worktree-diff tracked file");
    fs::remove_file(test_repository.path().join("deleted.txt"))
        .required("delete worktree-diff tracked file");
    let untracked_path = test_repository
        .path()
        .join("untracked")
        .join("nested")
        .join("new.txt");
    fs::create_dir_all(untracked_path.parent().required("find untracked parent"))
        .required("create untracked directory");
    fs::write(&untracked_path, "new").required("write untracked worktree file");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let entries = discovered
        .diff_commit_to_worktree(start)
        .required("diff commit to worktree");

    assert_eq!(
        entries
            .iter()
            .map(|entry| entry
                .new_path
                .as_deref()
                .or(entry.old_path.as_deref())
                .required("worktree diff entry has a path"))
            .collect::<Vec<_>>(),
        vec!["deleted.txt", "modified.txt", "untracked/nested/new.txt"]
    );
    assert_eq!(entries[0].status, git2::Delta::Deleted);
    assert_eq!(entries[0].old_path.as_deref(), Some("deleted.txt"));
    assert_eq!(entries[0].new_path, None);
    assert_eq!(
        entries[0].old_oid,
        Some(
            repository
                .blob(b"deleted")
                .required("create expected deleted worktree blob")
        )
    );
    assert_eq!(entries[0].new_oid, None);
    assert_eq!(entries[1].status, git2::Delta::Modified);
    assert_eq!(entries[1].old_path.as_deref(), Some("modified.txt"));
    assert_eq!(entries[1].new_path.as_deref(), Some("modified.txt"));
    assert_eq!(
        entries[1].old_oid,
        Some(
            repository
                .blob(b"before")
                .required("create expected original worktree blob")
        )
    );
    assert_eq!(entries[1].new_oid, None);
    assert_eq!(entries[2].status, git2::Delta::Untracked);
    assert_eq!(entries[2].old_path, None);
    assert_eq!(
        entries[2].new_path.as_deref(),
        Some("untracked/nested/new.txt")
    );
    assert_eq!(entries[2].old_oid, None);
    assert_eq!(entries[2].new_oid, None);
    drop(repository);
}

#[test]
fn worktree_diff_rejects_missing_and_non_commit_starts() {
    let (test_repository, repository) = committed_test_repository("worktree-diff-invalid");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing worktree-diff object ID");

    let missing_error = discovered
        .diff_commit_to_worktree(missing)
        .required_err("missing worktree-diff start must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit worktree-diff object");
    let non_commit_error = discovered
        .diff_commit_to_worktree(blob)
        .required_err("non-commit worktree-diff start must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn worktree_add_detached_creates_a_clean_linked_worktree_at_the_requested_commit() {
    let (test_repository, repository) = committed_test_repository("worktree-add-detached");
    commit_file(&repository, "base.txt", "base");
    commit_file(&repository, "target.txt", "target");
    let target = repository
        .head()
        .required("read worktree-add-detached target HEAD")
        .target()
        .required("worktree-add-detached target HEAD has a target");
    let main_head_name = repository
        .head()
        .required("read worktree-add-detached main HEAD")
        .name()
        .required("worktree-add-detached main HEAD has a name")
        .to_owned();
    let main_index = GitRepository::discover(test_repository.path())
        .required("discover worktree-add-detached main repository")
        .list_index_entries()
        .required("read worktree-add-detached main index");
    let worktree_path = test_repository.path().with_file_name(format!(
        "{}-detached",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .worktree_add_detached(&worktree_path, target)
        .required("create detached worktree");

    let linked_repository =
        Repository::open(&worktree_path).required("open linked detached worktree");
    assert!(linked_repository
        .head_detached()
        .required("read linked detached HEAD state"));
    assert_eq!(
        linked_repository
            .head()
            .required("read linked detached HEAD")
            .target(),
        Some(target)
    );
    assert_eq!(
        fs::read_to_string(worktree_path.join("base.txt")).required("read linked base file"),
        "base"
    );
    assert_eq!(
        fs::read_to_string(worktree_path.join("target.txt")).required("read linked target file"),
        "target"
    );
    let linked_discovered =
        GitRepository::discover(&worktree_path).required("discover linked worktree");
    assert_eq!(
        linked_discovered
            .list_index_entries()
            .required("read linked worktree index"),
        main_index
    );
    assert!(linked_discovered
        .worktree_status()
        .required("read linked worktree status")
        .is_empty());
    assert_eq!(
        repository
            .head()
            .required("read main HEAD after linked worktree creation")
            .name()
            .required("main HEAD after linked worktree creation has a name"),
        main_head_name
    );
    assert_eq!(
        repository
            .head()
            .required("read main target after linked worktree creation")
            .target(),
        Some(target)
    );
    assert!(discovered
        .worktree_status()
        .required("read main worktree status after linked worktree creation")
        .is_empty());
    drop(linked_discovered);
    drop(linked_repository);
    fs::remove_dir_all(&worktree_path).required("remove linked detached worktree");
    drop(repository);
}

#[test]
fn list_worktrees_includes_main_and_linked_detached_worktrees_in_path_order() {
    let (test_repository, repository) = committed_test_repository("list-worktrees");
    commit_file(&repository, "tracked.txt", "tracked");
    let target = repository
        .head()
        .required("read list-worktrees target HEAD")
        .target()
        .required("list-worktrees target HEAD has a target");
    let main_branch = repository
        .head()
        .required("read list-worktrees main HEAD")
        .name()
        .required("list-worktrees main HEAD has a name")
        .to_owned();
    let before_head = repository
        .head()
        .required("read list-worktrees HEAD before listing")
        .target();
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_index = discovered
        .list_index_entries()
        .required("read list-worktrees index before listing");
    let before_status = discovered
        .worktree_status()
        .required("read list-worktrees status before listing");
    let worktree_z = test_repository.path().with_file_name(format!(
        "{}-z",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));
    let worktree_a = test_repository.path().with_file_name(format!(
        "{}-a",
        test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy()
    ));

    discovered
        .worktree_add_detached(&worktree_z, target)
        .required("create list-worktrees z worktree");
    discovered
        .worktree_add_detached(&worktree_a, target)
        .required("create list-worktrees a worktree");

    let listed: Vec<GitWorktreeInfo> = discovered
        .list_worktrees()
        .required("list main and linked worktrees");
    assert_eq!(listed.len(), 3);
    let listed_paths = listed
        .iter()
        .map(|entry| entry.path.clone())
        .collect::<Vec<_>>();
    let mut sorted_paths = listed_paths.clone();
    sorted_paths.sort();
    assert_eq!(listed_paths, sorted_paths);

    let main_path = repository
        .workdir()
        .required("list-worktrees repository has a worktree")
        .to_path_buf();
    let main = listed
        .iter()
        .find(|entry| entry.path == main_path)
        .required("find list-worktrees main entry");
    assert_eq!(main.head, Some(target));
    assert_eq!(main.branch, Some(main_branch));
    assert!(!main.detached);

    for path in [&worktree_a, &worktree_z] {
        let linked_path = Repository::open(path)
            .required("open list-worktrees linked repository")
            .workdir()
            .required("list-worktrees linked repository has a worktree")
            .to_path_buf();
        let linked = listed
            .iter()
            .find(|entry| entry.path == linked_path)
            .required("find list-worktrees linked entry");
        assert_eq!(linked.head, Some(target));
        assert_eq!(linked.branch, None);
        assert!(linked.detached);
    }

    let linked_discovered =
        GitRepository::discover(&worktree_a).required("discover linked list-worktrees repository");
    assert_eq!(
        linked_discovered
            .list_worktrees()
            .required("list worktrees from linked repository"),
        listed
    );
    assert_eq!(
        repository
            .head()
            .required("read list-worktrees HEAD after listing")
            .target(),
        before_head
    );
    assert_eq!(
        discovered
            .list_index_entries()
            .required("read list-worktrees index after listing"),
        before_index
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read list-worktrees status after listing"),
        before_status
    );

    drop(linked_discovered);
    drop(discovered);
    drop(repository);
    fs::remove_dir_all(&worktree_a).required("remove list-worktrees a worktree");
    fs::remove_dir_all(&worktree_z).required("remove list-worktrees z worktree");
}

#[test]
fn checkout_form_reader_at_paths_loads_ancestor_gitattributes_from_commit() {
    let (owned, repository) = committed_test_repository("checkout-form-paths");
    repository
        .config()
        .required("config")
        .set_bool("core.autocrlf", false)
        .required("set autocrlf");
    fs::create_dir_all(owned.path().join("nested")).required("create nested dir");
    fs::write(
        owned.path().join(".gitattributes"),
        "*.root text eol=crlf\n",
    )
    .required("write root attrs");
    fs::write(
        owned.path().join("nested/.gitattributes"),
        "*.sub text eol=crlf\n",
    )
    .required("write nested attrs");
    fs::write(owned.path().join("a.root"), b"line1\nline2\n").required("write root file");
    fs::write(owned.path().join("nested/b.sub"), b"line1\nline2\n").required("write nested file");
    fs::write(owned.path().join("nested/c.plain"), b"line1\nline2\n").required("write plain file");

    let mut index = repository.index().required("index");
    for rel in [
        ".gitattributes",
        "nested/.gitattributes",
        "a.root",
        "nested/b.sub",
        "nested/c.plain",
    ] {
        index.add_path(Path::new(rel)).required("stage path");
    }
    index.write().required("write index");
    let tree_oid = index.write_tree().required("write tree");
    let tree = repository.find_tree(tree_oid).required("find tree");
    let parent = repository
        .head()
        .required("head")
        .peel_to_commit()
        .required("parent");
    let sig = Signature::now("Test", "test@example.com").required("sig");
    let head = repository
        .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[&parent])
        .required("commit");
    let root_oid = tree
        .get_path(Path::new("a.root"))
        .required("root entry")
        .id();
    let nested_oid = tree
        .get_path(Path::new("nested/b.sub"))
        .required("nested entry")
        .id();
    let plain_oid = tree
        .get_path(Path::new("nested/c.plain"))
        .required("plain entry")
        .id();

    fs::write(owned.path().join(".gitattributes"), "*.root -text\n")
        .required("overwrite root worktree attrs");
    fs::write(
        owned.path().join("nested/.gitattributes"),
        "*.sub -text\n*.plain text eol=crlf\n",
    )
    .required("overwrite nested worktree attrs");

    let engine = GitRepository::discover(owned.path()).required("discover");
    let full = engine.checkout_form_reader_at(head).required("full reader");
    let scoped = engine
        .checkout_form_reader_at_paths(head, ["a.root", "nested/b.sub", "nested/c.plain"])
        .required("scoped reader");

    for (path, oid, expected) in [
        ("a.root", root_oid, b"line1\r\nline2\r\n".as_slice()),
        ("nested/b.sub", nested_oid, b"line1\r\nline2\r\n".as_slice()),
        ("nested/c.plain", plain_oid, b"line1\nline2\n".as_slice()),
    ] {
        let full_bytes = full
            .read_blob_index_worktree_form(oid, Path::new(path))
            .required("full read");
        let scoped_bytes = scoped
            .read_blob_index_worktree_form(oid, Path::new(path))
            .required("scoped read");
        assert_eq!(scoped_bytes, expected, "{path}");
        assert_eq!(scoped_bytes, full_bytes, "{path}");
    }
}

#[test]
fn checkout_attr_cache_uses_fast_path_when_clean_and_falls_back_for_attr_rules() {
    let (owned, repository) = committed_test_repository("checkout-attr-cache");
    let workdir = owned.path();
    fs::create_dir_all(workdir.join("nested")).required("create nested");
    commit_file(&repository, "nested/plain.txt", "a\nb\n");

    let engine = GitRepository::discover(workdir).required("discover");
    let mut cache = CheckoutAttrCache::new(&engine, AttrCheckFlags::default());
    assert!(
        !cache.always_fallback,
        "clean repo should not fall back globally"
    );
    let attrs = cache
        .resolve(&engine._repository, Path::new("nested/plain.txt"))
        .required("resolve clean path");
    assert_eq!(attrs.eol, CheckoutEolAttr::Unspecified);
    assert_eq!(attrs.text, CheckoutTextAttr::Unspecified);

    fs::write(
        workdir.join("nested/.gitattributes"),
        "*.txt text eol=crlf\n",
    )
    .required("write nested gitattributes");
    let mut wt_cache = CheckoutAttrCache::new(&engine, AttrCheckFlags::default());
    let wt_attrs = wt_cache
        .resolve(&engine._repository, Path::new("nested/plain.txt"))
        .required("resolve worktree gitattributes");
    assert_eq!(wt_attrs.eol, CheckoutEolAttr::Crlf);
    assert_eq!(wt_attrs.text, CheckoutTextAttr::Set);

    fs::remove_file(workdir.join("nested/.gitattributes")).required("remove nested gitattributes");
    let info_attrs = engine.info.common_git_dir.join("info").join("attributes");
    fs::write(&info_attrs, "*.txt text eol=lf\n").required("write info attributes");
    let mut info_cache = CheckoutAttrCache::new(&engine, AttrCheckFlags::default());
    assert!(info_cache.always_fallback);
    let info_resolved = info_cache
        .resolve(&engine._repository, Path::new("nested/plain.txt"))
        .required("resolve info attributes");
    assert_eq!(info_resolved.eol, CheckoutEolAttr::Lf);

    fs::remove_file(&info_attrs).required("remove info attributes");
    let custom_attrs = workdir.join("custom.attrs");
    fs::write(&custom_attrs, "*.txt text eol=crlf\n").required("write custom attrs");
    let mut config = repository.config().required("open config");
    config
        .set_str("core.attributesfile", &custom_attrs.to_string_lossy())
        .required("set core.attributesfile");
    let cfg_engine = GitRepository::discover(workdir).required("rediscover after config write");
    let mut cfg_cache = CheckoutAttrCache::new(&cfg_engine, AttrCheckFlags::default());
    assert!(cfg_cache.always_fallback);
    let cfg_resolved = cfg_cache
        .resolve(&cfg_engine._repository, Path::new("nested/plain.txt"))
        .required("resolve core.attributesfile");
    assert_eq!(cfg_resolved.eol, CheckoutEolAttr::Crlf);
}
