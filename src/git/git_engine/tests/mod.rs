use super::*;
use super::{
    reference_name, ChangeKind, GitAuthenticationError, GitConfigEntry, GitCredential,
    GitCredentialProvider, GitFileMode, GitIndexEntry, GitRemote, GitRepository,
    GitRepositoryError, GitSignature, GitTreeEntry, GitWorktreeInfo, ObjectFormat, RepositoryInfo,
    RepositoryState, TagSignature, WorktreeEntry,
};
use crate::checkout_form::{CheckoutFormError, CheckoutFormPolicy};
use crate::test_support::{Required, RequiredErr};
use git2::{
    build::CheckoutBuilder, IndexEntryExtendedFlag, IndexEntryFlag, Oid, Repository, Signature,
    StatusOptions,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn repository_owner_rejection_explains_scoped_trust_recovery() {
    // Recorded native error: POR root-cause-soda-repository-owner-discovery.
    let error = GitRepositoryError::Discover(super::GitErrorDetails {
        code: "Owner".to_owned(),
        message: "repository path 'C:/Users/marcusm/repos/eidos' is not owned by current user"
            .to_owned(),
    });
    let diagnostic = error.to_string();
    let recovery = "If you trust this repository, add 'C:/Users/marcusm/repos/eidos' to safe.directory in your global Git configuration";

    assert!(
        diagnostic.contains(recovery),
        "owner rejection must explain explicit, repository-scoped trust recovery: {diagnostic}"
    );
}

#[test]
fn repository_owner_rejection_requires_the_repository_root_for_metadata_paths() {
    let error = GitRepositoryError::Discover(super::GitErrorDetails {
        code: "Owner".to_owned(),
        message: "repository path 'C:/shared/metadata' is not owned by current user".to_owned(),
    });
    let recovery = "Verify the repository owner. If you trust this repository, add 'C:/shared/metadata' to safe.directory in your global Git configuration only after confirming it is the worktree root or the Git directory of a bare repository. If the reported path is Git metadata, use the worktree root instead. Then retry.";

    assert_eq!(error.recovery_hint().as_deref(), Some(recovery));
}

#[test]
fn repository_owner_rejection_requests_the_repository_root_when_native_path_is_unknown() {
    let error = GitRepositoryError::Discover(super::GitErrorDetails {
        code: "Owner".to_owned(),
        message: "repository ownership could not be verified".to_owned(),
    });
    let recovery = "Verify the repository owner. If you trust this repository, add its exact repository path to safe.directory in your global Git configuration only after confirming it is the worktree root or the Git directory of a bare repository. If the reported path is Git metadata, use the worktree root instead. Then retry.";

    assert_eq!(error.recovery_hint().as_deref(), Some(recovery));
}

struct TestRepository {
    path: PathBuf,
}

impl TestRepository {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};

        // WHY: Keep linked worktree paths under Windows MAX_PATH instead of repeating a 36-char UUID twice.
        static NEXT_REPO_ID: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT_REPO_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir()
            .join("git-engine-tests")
            .join(format!("{name}-{}-{sequence}", std::process::id()));
        fs::create_dir_all(&path).required("create test repository directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestRepository {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).required("remove test repository");
    }
}

fn commit(repository: &Repository) {
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").required("create test signature");
    let tree = repository.treebuilder(None).required("create tree builder");
    let tree_id = tree.write().required("write empty tree");
    let tree = repository.find_tree(tree_id).required("find test tree");
    repository
        .commit(Some("HEAD"), &signature, &signature, "test", &tree, &[])
        .required("create test commit");
}

fn commit_file(repository: &Repository, path: &str, contents: &str) {
    fs::write(
        repository
            .workdir()
            .required("test repository has a worktree")
            .join(path),
        contents,
    )
    .required("write tracked test file");
    let mut index = repository.index().required("read test index");
    index
        .add_path(Path::new(path))
        .required("stage tracked test file");
    let tree_id = index.write_tree().required("write test tree");
    index.write().required("write tracked test index");
    let tree = repository.find_tree(tree_id).required("find test tree");
    let parent = repository
        .head()
        .required("read test HEAD")
        .peel_to_commit()
        .required("find test parent commit");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").required("create test signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "test",
            &tree,
            &[&parent],
        )
        .required("create test commit");
}

fn committed_test_repository(name: &str) -> (TestRepository, Repository) {
    let test_repository = TestRepository::new(name);
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    commit(&repository);
    (test_repository, repository)
}

#[test]
fn materialization_preserves_selected_policy_before_later_missing_baseline_tree() {
    let (owned, repository) = committed_test_repository("materialization-drain-error-order");
    repository
        .config()
        .required("config")
        .set_bool("core.autocrlf", false)
        .required("disable autocrlf");
    commit_file(&repository, "a.txt", "old\n");
    fs::create_dir(owned.path().join("z")).required("baseline directory");
    commit_file(&repository, "z/old.txt", "old child\n");
    commit_file(
        &repository,
        ".gitattributes",
        "a.txt working-tree-encoding=qualification-invalid\n",
    );
    let head = repository
        .head()
        .required("HEAD")
        .peel_to_commit()
        .required("commit");
    let tree = head.tree().required("HEAD tree");
    let missing = tree.get_name("z").required("baseline subtree").id();
    let mut nested = repository.treebuilder(None).required("new subtree");
    nested
        .insert(
            "new.txt",
            repository.blob(b"new child\n").required("new child"),
            0o100644,
        )
        .required("new child entry");
    let mut builder = repository
        .treebuilder(Some(&tree))
        .required("target builder");
    builder
        .insert("z", nested.write().required("new subtree tree"), 0o040000)
        .required("new subtree entry");
    builder
        .insert(
            "a.txt",
            repository.blob(b"new\n").required("new blob"),
            0o100644,
        )
        .required("selected target entry");
    let target_tree = repository
        .find_tree(builder.write().required("target tree"))
        .required("find target tree");
    let signature =
        Signature::now("Marcus Markiewicz", "audit@example.invalid").required("signature");
    let target_commit = repository
        .commit(
            None,
            &signature,
            &signature,
            "target",
            &target_tree,
            &[&head],
        )
        .required("target commit");
    fs::write(owned.path().join("protected.keep"), b"untracked\n")
        .required("protected untracked file");
    // A later unavailable baseline tree must not hide an earlier selected
    // policy error. A full-target native diff traverses it before notifying.
    let missing_hex = missing.to_string();
    fs::remove_file(
        repository
            .path()
            .join("objects")
            .join(&missing_hex[..2])
            .join(&missing_hex[2..]),
    )
    .required("simulate unavailable later baseline subtree");
    let selector = Repository::open(owned.path()).required("fresh selector");
    let original = selector.index().required("attached original index");
    let original_path = original.path().required("disk index path").to_path_buf();
    let fields = || {
        Repository::open(owned.path())
            .required("canonical repository")
            .index()
            .required("canonical index")
            .iter()
            .map(|entry| format!("{entry:?}"))
            .collect::<Vec<_>>()
    };
    let original_fields = fields();
    let index_bytes = fs::read(repository.path().join("index")).required("index bytes");
    let head_bytes = fs::read(repository.path().join("HEAD")).required("HEAD bytes");
    let references = || {
        let mut references: Vec<_> = repository
            .references()
            .required("references")
            .map(|reference| {
                let reference = reference.required("reference");
                (
                    reference.name().required("reference name").to_owned(),
                    reference.target(),
                    reference
                        .symbolic_target()
                        .required("symbolic target")
                        .map(str::to_owned),
                )
            })
            .collect();
        references.sort();
        references
    };
    let references_before = references();
    let objects = || {
        let mut ids = std::collections::BTreeSet::new();
        repository
            .odb()
            .required("ODB")
            .foreach(|id| {
                ids.insert(*id);
                true
            })
            .required("ODB enumeration");
        ids
    };
    let objects_before = objects();
    let paths = [".gitattributes", "a.txt", "z/old.txt", "protected.keep"];
    let worktree =
        || paths.map(|path| fs::read(owned.path().join(path)).required("protected worktree bytes"));
    let worktree_before = worktree();
    let assert_state = || {
        assert_eq!(fields(), original_fields);
        assert_eq!(
            original
                .iter()
                .map(|entry| format!("{entry:?}"))
                .collect::<Vec<_>>(),
            original_fields
        );
        assert_eq!(original.path(), Some(original_path.as_path()));
        assert_eq!(
            fs::read(repository.path().join("index")).required("index after"),
            index_bytes
        );
        assert_eq!(
            fs::read(repository.path().join("HEAD")).required("HEAD after"),
            head_bytes
        );
        assert_eq!(references(), references_before);
        assert_eq!(objects(), objects_before);
        assert_eq!(worktree(), worktree_before);
    };
    let sdk = GitRepository::discover(owned.path()).required("SDK");
    let baseline = sdk
        .reset_hard(target_commit)
        .required_err("accepted materializer must report the earlier selected policy");
    assert!(matches!(
        baseline,
        GitRepositoryError::CheckoutForm(CheckoutFormError::UnsupportedAttribute {
            ref attribute,
            ref value
        }) if attribute == "working-tree-encoding" && value == "qualification-invalid"
    ));
    assert_state();
    let mut target = git2::Index::new().required("fixed full target");
    target.read_tree(&target_tree).required("read target tree");
    let target_fields: Vec<_> = target.iter().map(|entry| format!("{entry:?}")).collect();
    let mut notification = None;
    let mut options = CheckoutBuilder::new();
    options
        .force()
        .disable_filters(true)
        .update_index(false)
        .refresh(false)
        .disable_pathspec_match(true);
    for entry in target.iter() {
        options.path(super::materialization_path(&entry).required("literal target leaf"));
    }
    options
        .notify_on(git2::CheckoutNotificationType::UPDATED)
        .notify(|_, path, _, _, _| {
            notification = Some(path.map(Path::to_path_buf));
            false
        });
    let native_error = selector
        .checkout_index(Some(&mut target), Some(&mut options))
        .required_err("full-target native diff requires the later baseline subtree");
    drop(options);
    assert_eq!(
        (native_error.code(), notification),
        (git2::ErrorCode::NotFound, None)
    );
    assert_eq!(
        native_error.message(),
        format!("object not found - no match for id ({missing})")
    );
    assert_eq!(
        target
            .iter()
            .map(|entry| format!("{entry:?}"))
            .collect::<Vec<_>>(),
        target_fields
    );
    assert_state();
}

#[test]
fn materialization_native_selector_cancels_before_df_and_content_writes() {
    let (owned, repository) = committed_test_repository("materialization-selector");
    repository
        .config()
        .required("read config")
        .set_bool("core.autocrlf", false)
        .required("disable CRLF");
    commit_file(&repository, "tracked.txt", "old\n");
    commit_file(&repository, "same.txt", "same\n");
    commit_file(&repository, "dir", "blocker\n");
    let head = repository
        .head()
        .required("read head")
        .peel_to_commit()
        .required("read commit");
    let tree = head.tree().required("read tree");
    let mut target = repository.treebuilder(Some(&tree)).required("build target");
    target
        .insert(
            "tracked.txt",
            repository.blob(b"new\n").required("write blob"),
            0o100644,
        )
        .required("insert target");
    let mut nested = repository.treebuilder(None).required("build nested target");
    nested
        .insert(
            "leaf.txt",
            repository.blob(b"leaf\n").required("write leaf"),
            0o100644,
        )
        .required("insert leaf");
    target
        .insert(
            "dir",
            nested.write().required("write nested tree"),
            0o040000,
        )
        .required("insert directory");
    let tree = repository
        .find_tree(target.write().required("write target tree"))
        .required("find target");
    let native = Repository::open(owned.path()).required("open independent selector");
    let mut index = git2::Index::new().required("create target scratch");
    index.read_tree(&tree).required("read target scratch");
    let original = fs::read(repository.path().join("index")).required("read original index");
    let target_fields: Vec<_> = index.iter().map(|entry| format!("{entry:?}")).collect();
    assert_eq!(
        super::materialization_batch_selection(&native, &mut index, Path::new(""))
            .required("state-safe full batch"),
        ["dir/leaf.txt", "tracked.txt"]
            .map(PathBuf::from)
            .into_iter()
            .collect()
    );
    assert_eq!(
        super::materialization_batch_selection(&native, &mut index, Path::new("dir"))
            .required("state-safe source scope"),
        [PathBuf::from("dir/leaf.txt")].into_iter().collect()
    );
    assert_eq!(
        super::materialization_batch_selection(&native, &mut index, Path::new("absent"))
            .required("empty target scope"),
        std::collections::BTreeSet::new()
    );
    assert_eq!(
        index
            .iter()
            .map(|entry| format!("{entry:?}"))
            .collect::<Vec<_>>(),
        target_fields
    );
    for (path, expected) in [
        ("tracked.txt", super::CheckoutSelection::Selected),
        ("same.txt", super::CheckoutSelection::NotSelected),
        ("dir/leaf.txt", super::CheckoutSelection::Selected),
    ] {
        assert_eq!(
            super::materialization_selection(&native, &mut index, Path::new(path))
                .required("native selection"),
            expected
        );
        let mut scoped = git2::Index::new().required("scoped target");
        scoped
            .add(&index.get_path(Path::new(path), 0).required("target entry"))
            .required("scoped entry");
        assert_eq!(
            super::materialization_selection(&native, &mut scoped, Path::new(path))
                .required("scoped native selection"),
            expected
        );
    }
    assert_eq!(
        fs::read(owned.path().join("tracked.txt")).required("read selected"),
        b"old\n"
    );
    assert_eq!(
        fs::read(owned.path().join("dir")).required("read blocker"),
        b"blocker\n"
    );
    assert_eq!(
        fs::read(repository.path().join("index")).required("read index"),
        original
    );
    super::materialization_prepare(&native, &index, owned.path(), Path::new("dir"))
        .required("native blocker preparation");
    native
        .checkout_index(
            Some(&mut index),
            Some(&mut super::materialization_options(Path::new(
                "dir/leaf.txt",
            ))),
        )
        .required("native leaf writer");
    assert_eq!(
        fs::read(owned.path().join("dir/leaf.txt")).required("read leaf"),
        b"leaf\n"
    );
    assert_eq!(
        fs::read(repository.path().join("index")).required("read unchanged index"),
        original
    );
}

#[test]
fn materialization_scoped_removal_and_reused_memory_match_native() {
    for empty in [false, true] {
        let (owned, repository) = committed_test_repository("materialization-scoped-roles");
        fs::create_dir(owned.path().join("dir")).required("directory");
        commit_file(&repository, "dir/selected.txt", "old\n");
        commit_file(&repository, "dir/keep.txt", "keep\n");
        let original_bytes = fs::read(repository.path().join("index")).required("disk index");
        let mut target = repository.index().required("target");
        let path = Path::new("dir/selected.txt");
        let canonical = target.get_path(path, 0).required("selected entry");
        let preparation = Repository::open(owned.path()).required("preparation role");
        if empty {
            let tree = preparation
                .find_tree(
                    preparation
                        .treebuilder(None)
                        .required("empty builder")
                        .write()
                        .required("empty tree"),
                )
                .required("empty tree");
            preparation
                .checkout_tree(
                    tree.as_object(),
                    Some(super::materialization_options(path).remove_untracked(true)),
                )
                .required("scoped empty removal");
        } else {
            super::materialization_prepare(&preparation, &target, owned.path(), path)
                .required("full target removal");
        }
        let writer = Repository::open(owned.path()).required("writer role");
        let mut original =
            super::materialization_scratch(&target, None).required("memory original");
        writer.set_index(&mut original).required("install original");
        let odb = writer.odb().required("writer odb");
        let memory = odb.add_new_mempack_backend(3).required("writer memory");
        for bytes in [
            b"one\n".as_slice(),
            b"two different\n".as_slice(),
            b"three\n".as_slice(),
        ] {
            {
                let mut entry = target.get_path(path, 0).required("canonical entry");
                entry.id = odb
                    .write(git2::ObjectType::Blob, bytes)
                    .required("temporary blob");
                let mut scoped = git2::Index::new().required("scoped writer");
                scoped.add(&entry).required("temporary entry");
                writer
                    .checkout_index(
                        Some(&mut scoped),
                        Some(&mut super::materialization_options(path)),
                    )
                    .required("native writer");
            }
            memory.reset().required("release completed buffer");
            let mut pack = git2::Buf::new();
            memory
                .dump(&writer, &mut pack)
                .required("empty memory pack");
            assert_eq!(&pack[..12], b"PACK\0\0\0\x02\0\0\0\0");
            assert_eq!(
                fs::read(owned.path().join(path)).required("selected bytes"),
                bytes
            );
            assert_eq!(
                fs::read(owned.path().join("dir").join("keep.txt")).required("sibling bytes"),
                b"keep\n"
            );
            assert_eq!(
                writer
                    .index()
                    .required("writer index")
                    .get_path(path, 0)
                    .required("original entry")
                    .id,
                canonical.id
            );
            assert_eq!(
                fs::read(repository.path().join("index")).required("unchanged disk index"),
                original_bytes
            );
        }
        target.add(&canonical).required("canonical target");
    }
}

#[test]
fn materialization_target_index_source_and_canonical_native_metadata() {
    let (owned, repository) = committed_test_repository("materialization-target-source");
    let mut config = repository.config().required("read config");
    config
        .set_bool("core.autocrlf", false)
        .required("disable CRLF");
    config
        .set_bool("core.filemode", false)
        .required("disable executable-bit probing");
    commit_file(
        &repository,
        ".gitattributes",
        "tracked.txt working-tree-encoding=UTF-16BE\n",
    );
    commit_file(&repository, "tracked.txt", "old\n");
    let start = repository
        .head()
        .required("read head")
        .target()
        .required("head target");
    let parent = repository.find_commit(start).required("find parent");
    let mut target = repository
        .treebuilder(Some(&parent.tree().required("find parent tree")))
        .required("build target");
    target
        .insert(
            ".gitattributes",
            repository
                .blob(b"tracked.txt text eol=lf working-tree-encoding=UTF-16LE filter=owned\n")
                .required("write target attributes"),
            0o100644,
        )
        .required("insert target attributes");
    let canonical = repository.blob(b"new\n").required("write canonical blob");
    target
        .insert("tracked.txt", canonical, 0o100755)
        .required("insert executable target");
    let tree = repository
        .find_tree(target.write().required("write target tree"))
        .required("read target tree");
    let signature =
        Signature::now("Marcus Markiewicz", "audit@example.invalid").required("signature");
    let target = repository
        .commit(None, &signature, &signature, "target", &tree, &[&parent])
        .required("commit target");
    let prefix = crate::test_filter_fixture::checkout_filter_command_prefix();
    config
        .set_str("filter.owned.smudge", &format!("{prefix} fail"))
        .required("configure owned driver");
    config
        .set_bool("filter.owned.required", true)
        .required("require driver");
    let sdk = GitRepository::discover(owned.path()).required("discover SDK");
    let cached = sdk._repository.index().required("prime caller index");
    let before = cached
        .get_path(Path::new("tracked.txt"), 0)
        .required("cached entry")
        .id;
    let raw = fs::read(repository.path().join("index")).required("read raw index");
    let error = sdk
        .materialize_checkout(target, Path::new("tracked.txt"), Some(target))
        .required_err("real target-source smudge must fail");
    assert!(matches!(
        error,
        GitRepositoryError::CheckoutForm(CheckoutFormError::FilterFailed { .. })
    ));
    assert_eq!(
        cached
            .get_path(Path::new("tracked.txt"), 0)
            .required("unchanged cache")
            .id,
        before
    );
    assert_eq!(
        fs::read(repository.path().join("index")).required("read preserved index"),
        raw
    );
    config
        .set_str("filter.owned.smudge", &format!("{prefix} smudge"))
        .required("configure successful retry");
    sdk.materialize_checkout(target, Path::new("tracked.txt"), Some(target))
        .required("materialize target-source seam");
    let bytes = fs::read(owned.path().join("tracked.txt")).required("read output");
    assert_eq!(bytes, b"WORK:n\0e\0w\0\n\0");
    assert_eq!(
        cached
            .get_path(Path::new("tracked.txt"), 0)
            .required("published cached entry")
            .id,
        canonical
    );
    let fresh = Repository::open(owned.path()).required("open fresh reader");
    let metadata = fresh
        .index()
        .required("read published index")
        .get_path(Path::new("tracked.txt"), 0)
        .required("read published entry");
    assert_eq!(metadata.id, canonical);
    assert_eq!(metadata.mode, 0o100755);
    assert_eq!(metadata.file_size as usize, bytes.len());
    assert!(metadata.mtime.seconds() > 0);
    assert_eq!(
        fresh.head().required("read retained head").target(),
        Some(start)
    );
    assert_eq!(
        fs::read(owned.path().join(".gitattributes")).required("read current attributes"),
        b"tracked.txt working-tree-encoding=UTF-16BE\n"
    );
}

fn bare_commit(repository: &Repository, branch: &str) -> Oid {
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create bare test signature");
    let tree = repository
        .treebuilder(None)
        .required("create bare test tree builder");
    let tree_id = tree.write().required("write bare test tree");
    let tree = repository
        .find_tree(tree_id)
        .required("find bare test tree");
    repository
        .commit(
            Some(&format!("refs/heads/{branch}")),
            &signature,
            &signature,
            "test",
            &tree,
            &[],
        )
        .required("create bare test commit")
}

fn sparse_test_repository(name: &str) -> (TestRepository, Repository) {
    let (test_repository, repository) = committed_test_repository(name);
    let src_blob = repository
        .blob(b"fn main() {}\n")
        .required("create sparse src blob");
    let mut src_tree_builder = repository
        .treebuilder(None)
        .required("create populated sparse src tree builder");
    src_tree_builder
        .insert("main.rs", src_blob, 0o100644)
        .required("add sparse src file");
    let src_tree_id = src_tree_builder
        .write()
        .required("write populated sparse src tree");
    drop(src_tree_builder);

    let docs_blob = repository
        .blob(b"documentation\n")
        .required("create sparse docs blob");
    let mut docs_tree_builder = repository
        .treebuilder(None)
        .required("create sparse docs tree builder");
    docs_tree_builder
        .insert("readme.md", docs_blob, 0o100644)
        .required("add sparse docs file");
    let docs_tree_id = docs_tree_builder.write().required("write sparse docs tree");
    drop(docs_tree_builder);

    let root_blob = repository
        .blob(b"root\n")
        .required("create sparse root blob");
    let mut root_tree_builder = repository
        .treebuilder(None)
        .required("create sparse root tree builder");
    root_tree_builder
        .insert("README.md", root_blob, 0o100644)
        .required("add sparse root file");
    root_tree_builder
        .insert("src", src_tree_id, 0o040000)
        .required("add sparse src tree");
    root_tree_builder
        .insert("docs", docs_tree_id, 0o040000)
        .required("add sparse docs tree");
    let root_tree_id = root_tree_builder.write().required("write sparse root tree");
    drop(root_tree_builder);
    let root_tree = repository
        .find_tree(root_tree_id)
        .required("find sparse root tree");
    let parent = repository
        .head()
        .required("read sparse fixture parent")
        .peel_to_commit()
        .required("find sparse fixture parent");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create sparse fixture signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "sparse fixture",
            &root_tree,
            &[&parent],
        )
        .required("create sparse fixture commit");
    drop(root_tree);
    drop(parent);
    (test_repository, repository)
}

fn child_commit(repository: &Repository, parent: Oid, contents: &str) -> Oid {
    let blob = repository
        .blob(contents.as_bytes())
        .required("create child commit blob");
    let mut tree_builder = repository
        .treebuilder(None)
        .required("create child commit tree builder");
    tree_builder
        .insert("tracked.txt", blob, 0o100644)
        .required("add child commit tree entry");
    let tree_id = tree_builder.write().required("write child commit tree");
    drop(tree_builder);
    let tree = repository
        .find_tree(tree_id)
        .required("find child commit tree");
    let parent = repository
        .find_commit(parent)
        .required("find child commit parent");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create child commit signature");
    repository
        .commit(None, &signature, &signature, "child", &tree, &[&parent])
        .required("create child commit")
}

#[derive(Debug, Eq, PartialEq)]
struct RepositorySnapshot {
    references: Vec<(String, Option<Oid>, Option<String>)>,
    head_target: Option<Oid>,
    head_name: Option<String>,
    worktree_status: Vec<(String, u32)>,
    index_entries: Vec<GitIndexEntry>,
    object_format_config: Option<String>,
}

fn repository_snapshot(repository: &Repository) -> RepositorySnapshot {
    let references = repository
        .references()
        .required("list repository references");
    let mut references = references
        .map(|reference| {
            let reference = reference.required("read repository reference");
            let name = reference
                .name()
                .required("repository reference has a name")
                .to_owned();
            let symbolic_target = reference
                .symbolic_target()
                .required("read repository symbolic target")
                .map(str::to_owned);
            (name, reference.target(), symbolic_target)
        })
        .collect::<Vec<_>>();
    references.sort_by(|left, right| left.0.cmp(&right.0));

    let head = repository.head().required("read repository HEAD");
    let head_target = head.target();
    let head_name = Some(
        head.name()
            .required("repository HEAD has a name")
            .to_owned(),
    );

    let mut status_options = StatusOptions::new();
    status_options
        .include_untracked(true)
        .include_ignored(true)
        .recurse_untracked_dirs(true);
    let statuses = repository
        .statuses(Some(&mut status_options))
        .required("read repository worktree status");
    let mut worktree_status = statuses
        .iter()
        .map(|entry| {
            (
                std::str::from_utf8(entry.path_bytes())
                    .required("worktree status path is UTF-8")
                    .to_owned(),
                entry.status().bits(),
            )
        })
        .collect::<Vec<_>>();
    worktree_status.sort_by(|left, right| left.0.cmp(&right.0));

    let index = repository.index().required("read repository index");
    let mut index_entries = index
        .iter()
        .map(|entry| GitIndexEntry {
            path: std::str::from_utf8(&entry.path)
                .required("index path is UTF-8")
                .to_owned(),
            oid: entry.id,
            mode: entry.mode as i32,
            stage: ((entry.flags >> 12) & 0x3) as i32,
        })
        .collect::<Vec<_>>();
    index_entries.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.stage.cmp(&right.stage))
    });

    let config_path = repository.commondir().join("config");
    let config = git2::Config::open(&config_path).required("open local repository config");
    let object_format_config = config
        .get_string("extensions.objectFormat")
        .map(Some)
        .or_else(|error| {
            if error.code() == git2::ErrorCode::NotFound {
                Ok(None)
            } else {
                Err(error)
            }
        })
        .required("read local object format config");

    RepositorySnapshot {
        references,
        head_target,
        head_name,
        worktree_status,
        index_entries,
        object_format_config,
    }
}

#[test]
fn local_config_write_sets_values_including_an_explicit_empty_value() {
    let (test_repository, repository) = committed_test_repository("local-config-write-set");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    discovered
        .set_local_config_value("soda.write.value", "configured")
        .required("set local config value");
    discovered
        .set_local_config_value("soda.write.empty", "")
        .required("set explicit empty local config value");

    assert_eq!(
        discovered
            .local_config_value("soda.write.value")
            .required("read set local config value"),
        Some("configured".to_owned())
    );
    assert_eq!(
        discovered
            .local_config_value("soda.write.empty")
            .required("read explicit empty local config value"),
        Some(String::new())
    );
    assert_eq!(
        discovered
            .config_value("soda.write.value")
            .required("read effective config value"),
        Some("configured".to_owned())
    );
    drop(repository);
}

#[test]
fn local_config_write_unsets_existing_and_absent_values_idempotently() {
    let (test_repository, repository) = committed_test_repository("local-config-write-unset");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    discovered
        .set_local_config_value("soda.write.value", "configured")
        .required("set local config value to unset");

    discovered
        .unset_local_config_value("soda.write.value")
        .required("unset existing local config value");
    discovered
        .unset_local_config_value("soda.write.value")
        .required("unset absent local config value");

    assert_eq!(
        discovered
            .local_config_value("soda.write.value")
            .required("read unset local config value"),
        None
    );
    drop(repository);
}

#[test]
fn local_config_write_rejects_malformed_missing_and_non_file_config() {
    let (test_repository, repository) = committed_test_repository("local-config-write-errors");
    let config_path = repository.path().join("config");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    fs::write(&config_path, "[malformed").required("write malformed local config");
    let malformed = discovered
        .set_local_config_value("soda.write.value", "configured")
        .required_err("malformed local config must fail");
    assert!(matches!(malformed, GitRepositoryError::Config(_)));

    fs::remove_file(&config_path).required("remove local config");
    let missing = discovered
        .unset_local_config_value("soda.write.value")
        .required_err("missing local config must fail");
    assert!(matches!(missing, GitRepositoryError::Config(_)));

    fs::create_dir(&config_path).required("create non-file local config path");
    let non_file = discovered
        .set_local_config_value("soda.write.value", "configured")
        .required_err("non-file local config must fail");
    assert!(matches!(
        non_file,
        GitRepositoryError::Config(details)
            if details.code == "InvalidConfigEntry"
    ));
    drop(repository);
}

#[test]
fn checkout_policy_resolves_path_attributes() {
    let (test_repository, repository) = committed_test_repository("checkout-policy-attributes");
    commit_file(
        &repository,
        ".gitattributes",
        "lf.txt eol=lf\ncrlf.txt eol=crlf\nraw.txt text=false\n",
    );
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .checkout_form_policy(Path::new("lf.txt"))
            .required("resolve lf checkout policy"),
        CheckoutFormPolicy::Lf
    );
    assert_eq!(
        discovered
            .checkout_form_policy(Path::new("crlf.txt"))
            .required("resolve crlf checkout policy"),
        CheckoutFormPolicy::Crlf
    );
    assert_eq!(
        discovered
            .checkout_form_policy(Path::new("raw.txt"))
            .required("resolve raw checkout policy"),
        CheckoutFormPolicy::Preserve
    );
    drop(repository);
}

#[test]
fn checkout_policy_resolves_local_config_modes() {
    let (test_repository, repository) = committed_test_repository("checkout-policy-config");
    commit_file(&repository, "file.txt", "content\n");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let path = Path::new("file.txt");

    discovered
        .set_local_config_value("core.autocrlf", "true")
        .required("set autocrlf true");
    assert_eq!(
        discovered
            .checkout_form_policy(path)
            .required("resolve autocrlf true checkout policy"),
        CheckoutFormPolicy::Crlf
    );

    discovered
        .set_local_config_value("core.autocrlf", "input")
        .required("set autocrlf input");
    assert_eq!(
        discovered
            .checkout_form_policy(path)
            .required("resolve autocrlf input checkout policy"),
        CheckoutFormPolicy::Lf
    );

    discovered
        .set_local_config_value("core.autocrlf", "false")
        .required("set autocrlf false");
    assert_eq!(
        discovered
            .checkout_form_policy(path)
            .required("resolve autocrlf false checkout policy"),
        CheckoutFormPolicy::Preserve
    );

    discovered
        .set_local_config_value("core.eol", "lf")
        .required("set core eol lf");
    assert_eq!(
        discovered
            .checkout_form_policy(path)
            .required("resolve core eol lf checkout policy"),
        CheckoutFormPolicy::Lf
    );

    discovered
        .set_local_config_value("core.eol", "crlf")
        .required("set core eol crlf");
    assert_eq!(
        discovered
            .checkout_form_policy(path)
            .required("resolve core eol crlf checkout policy"),
        CheckoutFormPolicy::Crlf
    );

    discovered
        .set_local_config_value("core.eol", "native")
        .required("set core eol native");
    assert_eq!(
        discovered
            .checkout_form_policy(path)
            .required("resolve core eol native checkout policy"),
        if cfg!(windows) {
            CheckoutFormPolicy::Crlf
        } else {
            CheckoutFormPolicy::Lf
        }
    );
    drop(repository);
}

#[test]
fn checkout_policy_preserves_builtin_rules_with_optional_named_filters() {
    let (test_repository, repository) = committed_test_repository("checkout-policy-filters");
    commit_file(
        &repository,
        ".gitattributes",
        "named.txt filter=lfs\ntrue.txt filter=true\ndiff.txt diff=custom\nencoded.txt working-tree-encoding=UTF-16\n",
    );
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let named = discovered
        .checkout_form_policy(Path::new("named.txt"))
        .required("optional named filter keeps builtin policy");

    let true_filter = discovered
        .checkout_form_policy(Path::new("true.txt"))
        .required("optional true-named filter keeps builtin policy");

    let plain = discovered
        .checkout_form_policy(Path::new("plain.txt"))
        .required("plain checkout policy");
    assert_eq!(named, plain);
    assert_eq!(true_filter, plain);
    assert_eq!(
        discovered
            .checkout_form_policy(Path::new("diff.txt"))
            .required("diff driver must not change checkout bytes"),
        plain
    );

    let encoded_blob = repository.blob(b"encoded\n").required("encoded blob");
    assert_eq!(
        discovered
            .read_blob_worktree_form(encoded_blob, Path::new("encoded.txt"))
            .required("supported UTF-16 checkout conversion"),
        vec![
            0xfe, 0xff, 0x00, b'e', 0x00, b'n', 0x00, b'c', 0x00, b'o', 0x00, b'd', 0x00, b'e',
            0x00, b'd', 0x00, b'\n'
        ]
    );
    assert_eq!(
        discovered
            .read_blob_index_worktree_form(encoded_blob, Path::new("encoded.txt"))
            .required("supported INDEX_ONLY UTF-16 checkout conversion"),
        vec![
            0xfe, 0xff, 0x00, b'e', 0x00, b'n', 0x00, b'c', 0x00, b'o', 0x00, b'd', 0x00, b'e',
            0x00, b'd', 0x00, b'\n'
        ]
    );
    drop(repository);
}

#[test]
fn checkout_policy_rejects_malformed_attributes_and_config() {
    let (test_repository, repository) = committed_test_repository("checkout-policy-malformed");
    commit_file(&repository, ".gitattributes", "bad.txt eol=sideways\n");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let malformed_attribute = discovered
        .checkout_form_policy(Path::new("bad.txt"))
        .required_err("malformed eol attribute must be rejected");
    assert!(matches!(
        malformed_attribute,
        GitRepositoryError::CheckoutForm(CheckoutFormError::MalformedAttribute {
            attribute,
            value
        }) if attribute == "eol" && value == "sideways"
    ));

    discovered
        .set_local_config_value("core.eol", "sideways")
        .required("set malformed core eol");
    let malformed_eol = discovered
        .checkout_form_policy(Path::new("plain.txt"))
        .required_err("malformed core eol must be rejected");
    assert!(matches!(
        malformed_eol,
        GitRepositoryError::CheckoutForm(CheckoutFormError::MalformedConfig { key, value })
            if key == "core.eol" && value == "sideways"
    ));

    discovered
        .unset_local_config_value("core.eol")
        .required("unset malformed core eol");
    discovered
        .set_local_config_value("core.autocrlf", "sideways")
        .required("set malformed core autocrlf");
    let malformed_autocrlf = discovered
        .checkout_form_policy(Path::new("plain.txt"))
        .required_err("malformed core autocrlf must be rejected");
    assert!(matches!(
        malformed_autocrlf,
        GitRepositoryError::CheckoutForm(CheckoutFormError::MalformedConfig { key, value })
            if key == "core.autocrlf" && value == "sideways"
    ));
    drop(repository);
}

#[test]
fn blame_returns_committed_line_metadata_and_ignores_worktree_changes() {
    let (test_repository, repository) = committed_test_repository("blame-metadata");
    commit_file(&repository, "tracked.txt", "first\nsecond\n");
    let first = repository
        .head()
        .required("read first blame commit")
        .target()
        .required("read first blame commit target");
    commit_file(&repository, "tracked.txt", "first\nchanged\nthird\n");
    let second = repository
        .head()
        .required("read second blame commit")
        .target()
        .required("read second blame commit target");
    fs::write(
        test_repository.path().join("tracked.txt"),
        "unsaved\ncontent\n",
    )
    .required("write unsaved blame content");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let entries = discovered
        .blame("tracked.txt", None)
        .required("blame committed file");

    assert_eq!(
        entries.iter().map(|entry| entry.line).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(
        entries.iter().map(|entry| entry.commit).collect::<Vec<_>>(),
        vec![first, second, second]
    );
    assert_eq!(entries[0].author.name, "Soda Test");
    assert_eq!(entries[0].author.email, "soda-test@example.invalid");
    assert!(entries[0].author.timestamp_seconds > 0);
    assert_eq!(entries[0].summary, "test");
    drop(repository);
}

fn assert_commit_files_packs_changed_objects(label: &str, paths: &[&str]) {
    let (test_repository, repository) = committed_test_repository(label);
    fs::create_dir(test_repository.path().join("nested")).required("create nested test directory");
    for path in ["one.txt", "two.txt", "keep.txt", "nested/one.txt"] {
        commit_file(&repository, path, "original\n");
    }
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let signature = GitSignature {
        name: "Soda Test".to_owned(),
        email: "soda-test@example.invalid".to_owned(),
        timestamp_seconds: 1_700_000_000,
        offset_minutes: 0,
    };
    let contents = |path: &str| format!("changed {path}\n").into_bytes();
    let changes = paths
        .iter()
        .map(|path| GitCommitFile::Upsert {
            path: PathBuf::from(path),
            contents: contents(path),
            mode: 0o100644,
        })
        .collect::<Vec<_>>();
    let parent = discovered
        .optional_head_commit()
        .required("read parent")
        .required("parent exists");
    let commit = discovered
        .commit_files(&changes, "pack changed objects", &signature, &signature)
        .required("commit changed objects");

    let fresh = Repository::open(test_repository.path()).required("reopen Git object database");
    let tree = fresh
        .find_commit(commit)
        .required("read new commit")
        .tree()
        .required("read new tree");
    assert_eq!(
        fresh
            .find_commit(commit)
            .required("read new parent")
            .parent_id(0)
            .required("parent ID"),
        parent
    );
    let object_dir = repository.path().join("objects");
    let pack_dir = object_dir.join("pack");
    let packs = fs::read_dir(&pack_dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "pack"))
                .count()
        })
        .unwrap_or(0);
    assert_eq!(packs, 1, "changed blobs and tree must share one pack");
    for path in paths {
        let oid = tree
            .get_path(Path::new(path))
            .required("find changed blob")
            .id();
        assert_eq!(
            oid,
            Oid::hash_object(git2::ObjectType::Blob, &contents(path))
                .required("hash expected blob")
        );
        let hex = oid.to_string();
        assert!(
            !object_dir.join(&hex[..2]).join(&hex[2..]).exists(),
            "{path} must not be written as a loose object"
        );
        assert_eq!(
            fresh.find_blob(oid).required("read packed blob").content(),
            contents(path)
        );
    }
    let root = tree.id().to_string();
    assert!(
        !object_dir.join(&root[..2]).join(&root[2..]).exists(),
        "changed root tree must not be written as a loose object"
    );
    assert_eq!(
        tree.get_path(Path::new("keep.txt"))
            .required("find unchanged blob")
            .id(),
        fresh
            .find_commit(parent)
            .required("read parent")
            .tree()
            .required("read parent tree")
            .get_path(Path::new("keep.txt"))
            .required("find unchanged parent blob")
            .id()
    );
}

#[test]
fn commit_files_packs_single_changed_object() {
    assert_commit_files_packs_changed_objects("commit-pack-single", &["one.txt"]);
}

#[test]
fn commit_files_packs_single_changed_nested_object() {
    assert_commit_files_packs_changed_objects("commit-pack-single-nested", &["nested/one.txt"]);
}

#[test]
fn commit_files_packs_single_added_object() {
    assert_commit_files_packs_changed_objects("commit-pack-single-added", &["new.txt"]);
}

#[test]
fn commit_files_packs_multiple_changed_objects() {
    assert_commit_files_packs_changed_objects("commit-pack-multiple", &["one.txt", "two.txt"]);
}

mod part10;
mod part2;
mod part3;
mod part4;
mod part5;
mod part6;
mod part7;
mod part8;
mod part9;
