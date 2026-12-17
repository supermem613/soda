use super::*;
use crate::shelf::{ShelfAction, ShelfFileType, ShelfMetadata};
use crate::sidecar::{self, ChunkAssignment, PENDING_VERSION};
use crate::test_support::{Required, RequiredErr};
use crate::workspace::DEFAULT_CHANGELIST;
use git2::{Repository, Signature};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn test_store(name: &str) -> (WorkspaceStore, PathBuf) {
    let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("soda-workspace-store-{name}-{id}"));
    if root.exists() {
        fs::remove_dir_all(&root).required("remove previous test workspace");
    }
    fs::create_dir_all(&root).required("create test workspace");
    (
        WorkspaceStore::new(WorkspacePaths::new(&root), "main"),
        root,
    )
}

fn opened_file() -> OpenedFile {
    OpenedFile {
        workspace_path: "src/main.rs".to_owned(),
        depot_path: "//depot/src/main.rs".to_owned(),
        action: "edit".to_owned(),
        file_type: "text".to_owned(),
        have_rev: "1".to_owned(),
        opened_at: "2026-09-11T17:00:00.000Z".to_owned(),
        auto: None,
        moved_from: None,
    }
}

fn remove_test_workspace(root: PathBuf) {
    fs::remove_dir_all(root).required("remove test workspace");
}

fn shelved_binary_addition_fixture(
    name: &str,
) -> (
    WorkspaceStore,
    PathBuf,
    PathBuf,
    OpenedFile,
    Vec<u8>,
    ShelfArchive,
) {
    let (store, root) = test_store(name);
    let repo_root = root.join("repo");
    let mut file = opened_file();
    file.workspace_path = "src/addition.bin".to_owned();
    file.depot_path = "//depot/src/addition.bin".to_owned();
    file.action = "add".to_owned();
    file.file_type = "binary".to_owned();
    file.have_rev = "0".to_owned();
    file.auto = Some(false);
    let original = b"\0shelved binary addition\xff".to_vec();
    fs::create_dir_all(repo_root.join("src")).required("create addition directory");
    fs::write(repo_root.join(&file.workspace_path), &original).required("write binary addition");
    store
        .create_changelist("shelf", "Shelf cleanup fixture", "fixture-created")
        .required("create shelf fixture changelist");
    store
        .open_file("shelf", file.clone(), "addition-opened")
        .required("open binary addition");
    assert_eq!(
        store
            .read("read addition ownership")
            .required("read saved addition ownership")
            .changelists["shelf"]
            .files[0]
            .auto,
        Some(false)
    );
    let archive = ShelfArchive::new(
        ShelfMetadata::new("soda:0", "soda", "SODA-CLIENT", 0, vec!["shelf".to_owned()]),
        vec![ShelfFileRecord::new(
            ShelfAction::Add,
            ShelfFileType::Binary,
            file.depot_path.clone(),
            Some(original.clone()),
            None,
        )],
    );
    (store, root, repo_root, file, original, archive)
}

#[test]
fn shelved_cleanup_rejects_changed_addition_without_mutating_bytes() {
    let (store, root, repo_root, file, _, archive) =
        shelved_binary_addition_fixture("shelf-changed-addition");
    let addition_path = repo_root.join(&file.workspace_path);
    let current = b"\0changed after publication\xfe".to_vec();
    fs::write(&addition_path, &current).required("change addition after publication");
    let pending_before =
        fs::read(store.pending_path()).required("read pending before changed cleanup");

    let error = match store.revert_opened_files_with_options(
        &repo_root,
        &[],
        Some("shelf"),
        PendingRevertOptions {
            all: true,
            shelved_archive: Some(&archive),
        },
        "cleanup",
        sidecar::write_pending,
    ) {
        Ok(_) => panic!("changed addition should not be cleared"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("changed since shelf publication"),
        "{error}"
    );
    assert_eq!(
        fs::read(&addition_path).required("read unchanged current addition"),
        current
    );
    assert_eq!(
        fs::read(store.pending_path()).required("read unchanged pending bytes"),
        pending_before
    );
    remove_test_workspace(root);
}

#[test]
fn shelved_cleanup_rolls_back_addition_when_pending_write_fails() {
    let (store, root, repo_root, file, original, archive) =
        shelved_binary_addition_fixture("shelf-addition-rollback");
    let addition_path = repo_root.join(&file.workspace_path);
    let pending_before = fs::read(store.pending_path()).required("read pending before rollback");
    let intermediate = b"intermediate bytes from failing writer".to_vec();
    let result = store.revert_opened_files_with_options(
        &repo_root,
        &[],
        Some("shelf"),
        PendingRevertOptions {
            all: true,
            shelved_archive: Some(&archive),
        },
        "cleanup-failure",
        |pending_path, _state| {
            fs::write(&addition_path, &intermediate).required("write intermediate addition bytes");
            Err(SidecarError::Write {
                path: pending_path.to_path_buf(),
                source: Box::new(io::Error::other("injected pending write failure")),
            })
        },
    );

    assert!(matches!(
        result,
        Err(WorkspaceStoreError::Sidecar(SidecarError::Write { .. }))
    ));
    assert_eq!(
        fs::read(&addition_path).required("read rolled back addition"),
        original
    );
    assert_eq!(
        fs::read(store.pending_path()).required("read rolled back pending bytes"),
        pending_before
    );
    remove_test_workspace(root);
}

fn commit_index(repository: &Repository, message: &str) -> git2::Oid {
    let mut index = repository.index().required("read test index");
    let tree_id = index.write_tree().required("write test tree");
    index.write().required("write test index");
    let tree = repository.find_tree(tree_id).required("find test tree");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").required("create test signature");
    let commit = match repository.head() {
        Ok(head) => {
            let parent = head.peel_to_commit().required("find test parent commit");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    message,
                    &tree,
                    &[&parent],
                )
                .required("create test commit")
        }
        Err(_) => repository
            .commit(Some("HEAD"), &signature, &signature, message, &tree, &[])
            .required("create initial test commit"),
    };
    commit
}

#[test]
fn typescript_ownership_state_blocks_native_chunk_mutation() {
    let (store, root) = test_store("typescript-ownership-guard");
    let mut state = store
        .read("2026-11-15T20:42:00.000Z")
        .required("read defaults");
    let mut ownership = BTreeMap::new();
    let unresolved = crate::sidecar::UnresolvedFileCheckpoint {
        base_identity: None,
        base: None,
        work: None,
        claims: vec![crate::sidecar::OwnershipClaim {
            id: "claim-1".to_owned(),
            cl: "feature".to_owned(),
        }],
        archive: None,
        revision: String::new(),
    };
    let unresolved = crate::sidecar::OwnershipCheckpoint::UnresolvedFile(unresolved);
    let revision = unresolved
        .digest()
        .required("compute unresolved checkpoint revision");
    let unresolved = match unresolved {
        crate::sidecar::OwnershipCheckpoint::UnresolvedFile(mut unresolved) => {
            unresolved.revision = revision;
            crate::sidecar::OwnershipCheckpoint::UnresolvedFile(unresolved)
        }
        crate::sidecar::OwnershipCheckpoint::Text(_) => unreachable!(),
    };
    ownership.insert("//depot/src/main.rs".to_owned(), unresolved);
    state.ownership = Some(ownership);
    sidecar::write_pending(&store.pending_path(), &state)
        .required("write TypeScript ownership state");

    let error = store
        .assign_chunk(ChunkAssignmentRequest {
            depot_path: "//depot/src/main.rs",
            head: b"a\n",
            work: b"A\n",
            index: 0,
            changelist: "feature",
            fallback_cl: DEFAULT_CHANGELIST,
            timestamp: "guarded",
        })
        .required_err("native chunk mutation must fail for TypeScript ownership");

    assert!(
        error
            .to_string()
            .contains("TypeScript ownership state requires the native ownership semantic port"),
        "unexpected guard error: {error}"
    );
    remove_test_workspace(root);
}

#[test]
fn typescript_ownership_state_blocks_native_file_assignment() {
    let (store, root) = test_store("typescript-file-assign-guard");
    store
        .open_file(DEFAULT_CHANGELIST, opened_file(), "opened")
        .required("open file");
    let mut state = store
        .read("2026-11-15T20:42:00.000Z")
        .required("read defaults");
    let unresolved = crate::sidecar::OwnershipCheckpoint::UnresolvedFile(
        crate::sidecar::UnresolvedFileCheckpoint {
            base_identity: None,
            base: None,
            work: None,
            claims: vec![crate::sidecar::OwnershipClaim {
                id: "claim-1".to_owned(),
                cl: "feature".to_owned(),
            }],
            archive: None,
            revision: String::new(),
        },
    );
    let revision = unresolved
        .digest()
        .required("compute unresolved checkpoint revision");
    let unresolved = match unresolved {
        crate::sidecar::OwnershipCheckpoint::UnresolvedFile(mut unresolved) => {
            unresolved.revision = revision;
            crate::sidecar::OwnershipCheckpoint::UnresolvedFile(unresolved)
        }
        crate::sidecar::OwnershipCheckpoint::Text(_) => unreachable!(),
    };
    state.ownership = Some(BTreeMap::from([(
        "//depot/src/main.rs".to_owned(),
        unresolved,
    )]));
    sidecar::write_pending(&store.pending_path(), &state)
        .required("write TypeScript ownership state");
    let before = fs::read(store.pending_path()).required("read pending after guard setup");

    let error = store
        .assign_file("src/main.rs", "feature", "guarded")
        .required_err("native file assignment must fail for TypeScript ownership");
    assert!(
        error
            .to_string()
            .contains("TypeScript ownership state requires the native ownership semantic port"),
        "unexpected guard error: {error}"
    );
    assert_eq!(
        fs::read(store.pending_path()).required("read pending after rejection"),
        before
    );
    remove_test_workspace(root);
}

#[test]
fn missing_pending_loads_defaults_and_persists_all_workspace_operations() {
    let (store, root) = test_store("positive");
    let state = store
        .read("2026-09-11T17:00:00.000Z")
        .required("read defaults");
    assert_eq!(state.version, PENDING_VERSION);
    assert!(state.changelists.contains_key(DEFAULT_CHANGELIST));
    assert!(!store.pending_path().exists());

    store
        .create_changelist("feature", "Feature work", "created")
        .required("create changelist");
    store
        .open_file("feature", opened_file(), "opened")
        .required("open file");
    store
        .reopen_file("src/main.rs", DEFAULT_CHANGELIST, "reopened")
        .required("reopen file");

    let head = b"a\nb\nc\n";
    let work = b"A\nb\nC\n";
    let request = ChunkAssignmentRequest {
        depot_path: "//depot/src/main.rs",
        head,
        work,
        index: 0,
        changelist: "feature",
        fallback_cl: DEFAULT_CHANGELIST,
        timestamp: "assigned",
    };
    assert_eq!(
        store.assign_chunk(request).required("assign one chunk").cl,
        "feature"
    );
    assert_eq!(
        store
            .assign_chunks(
                "//depot/src/main.rs",
                head,
                work,
                "feature",
                DEFAULT_CHANGELIST,
                "assigned-all",
            )
            .required("assign all chunks"),
        2
    );
    store
        .unassign_chunk("//depot/src/main.rs", head, work, 0, "unassigned")
        .required("unassign one chunk");

    let state = store
        .read("ignored-for-existing-file")
        .required("read persisted state");
    assert_eq!(
        state.changelists[DEFAULT_CHANGELIST].files[0].workspace_path,
        "src/main.rs"
    );
    assert_eq!(
        state
            .chunk_ownership
            .as_ref()
            .required("remaining chunk ownership")["//depot/src/main.rs"]
            .len(),
        1
    );
    remove_test_workspace(root);
}

#[test]
fn assign_file_persists_target_creation_and_normalized_move() {
    let (store, root) = test_store("assign-file");
    store
        .open_file(DEFAULT_CHANGELIST, opened_file(), "opened")
        .required("open file");

    store
        .assign_file(r"src\main.rs", "feature", "assigned")
        .required("assign file");

    let state = store.read("ignored").required("read assigned state");
    assert_eq!(state.changelists[DEFAULT_CHANGELIST].files.len(), 0);
    assert_eq!(state.changelists["feature"].files.len(), 1);
    assert_eq!(
        state.changelists["feature"].files[0].workspace_path,
        "src/main.rs"
    );
    assert_eq!(state.changelists["feature"].files[0].auto, Some(false));
    assert_eq!(state.changelists["feature"].updated_at, "assigned");
    remove_test_workspace(root);
}

#[test]
fn assign_files_moves_two_opened_files_in_one_batch() {
    let (store, root) = test_store("assign-files-success");
    let mut second_file = opened_file();
    second_file.workspace_path = "src/lib.rs".to_owned();
    second_file.depot_path = "//depot/src/lib.rs".to_owned();

    store
        .open_file(DEFAULT_CHANGELIST, opened_file(), "opened-first")
        .required("open first file");
    store
        .open_file(DEFAULT_CHANGELIST, second_file, "opened-second")
        .required("open second file");

    let paths = vec!["src/main.rs".to_owned(), "src/lib.rs".to_owned()];
    store
        .assign_files(&paths, "feature", "assigned")
        .required("assign files");

    let state = store.read("ignored").required("read assigned files");
    assert_eq!(state.changelists[DEFAULT_CHANGELIST].files.len(), 0);
    assert_eq!(
        state.changelists["feature"]
            .files
            .iter()
            .map(|file| file.workspace_path.as_str())
            .collect::<Vec<_>>(),
        vec!["src/main.rs", "src/lib.rs"]
    );
    remove_test_workspace(root);
}

#[test]
fn assign_files_rejects_unopened_member_without_mutating_pending_state() {
    let (store, root) = test_store("assign-files-rejected");
    let mut second_file = opened_file();
    second_file.workspace_path = "src/lib.rs".to_owned();
    second_file.depot_path = "//depot/src/lib.rs".to_owned();

    store
        .open_file(DEFAULT_CHANGELIST, opened_file(), "opened-first")
        .required("open first file");
    store
        .open_file(DEFAULT_CHANGELIST, second_file, "opened-second")
        .required("open second file");
    let before_bytes = fs::read(store.pending_path()).required("read pending before rejection");
    let before_state = store
        .read("ignored")
        .required("read state before rejection");

    let paths = vec!["src/main.rs".to_owned(), "src/missing.rs".to_owned()];
    let result = store.assign_files(&paths, "feature", "rejected");
    assert!(matches!(
        result,
        Err(WorkspaceStoreError::Workspace(
            WorkspaceOpError::FileNotOpened(path)
        )) if path == "src/missing.rs"
    ));
    assert_eq!(
        fs::read(store.pending_path()).required("read pending after rejection"),
        before_bytes
    );
    assert_eq!(
        store.read("ignored").required("read state after rejection"),
        before_state
    );
    let result = store.assign_files_with_description(
        &paths,
        "feature",
        Some("Rejected description"),
        "rejected-description",
    );
    assert!(matches!(
        result,
        Err(WorkspaceStoreError::Workspace(
            WorkspaceOpError::FileNotOpened(path)
        )) if path == "src/missing.rs"
    ));
    assert_eq!(
        store
            .read("ignored")
            .required("read state after description rejection"),
        before_state
    );
    assert_eq!(
        fs::read(store.pending_path()).required("read pending after description rejection"),
        before_bytes
    );
    remove_test_workspace(root);
}

#[test]
fn assign_aliases_source_selection_preserves_other_partial_owner() {
    let (store, root) = test_store("assign-source-partial");
    store
        .open_file(DEFAULT_CHANGELIST, opened_file(), "opened")
        .required("open partial");
    let mut state = store.read("seed").required("read pending");
    workspace_ops::create_changelist(&mut state, "selected", "", "opened")
        .required("create selected source");
    state.changelists["selected"].files.push(opened_file());
    let assignment = crate::chunks::ChunkAssignment {
        head_start: 0,
        head_lines: 1,
        cl: DEFAULT_CHANGELIST.to_owned(),
        sig: None,
    };
    state.chunk_ownership = Some(std::collections::BTreeMap::from([(
        opened_file().depot_path,
        vec![assignment.clone()],
    )]));
    sidecar::write_pending(&store.pending_path(), &state).required("seed source owners");
    store
        .assign_files_from_source(
            &["src/main.rs".to_owned()],
            "target",
            Some("selected"),
            "assigned",
        )
        .required("assign selected source");
    let after = store.read("read").required("read assigned state");
    let observed = (
        after
            .changelists
            .iter()
            .filter(|(_, change)| !change.files.is_empty())
            .map(|(name, _)| name.clone())
            .collect::<std::collections::BTreeSet<_>>(),
        after.chunk_ownership,
    );
    remove_test_workspace(root);
    assert_eq!(
        observed,
        (
            std::collections::BTreeSet::from([DEFAULT_CHANGELIST.to_owned(), "target".to_owned()]),
            Some(std::collections::BTreeMap::from([(
                opened_file().depot_path,
                vec![assignment]
            )])),
        )
    );
}

#[test]
fn assign_aliases_existing_target_updates_description() {
    let (store, root) = test_store("assign-alias-description");
    store
        .create_changelist("target", "", "opened")
        .required("create target");
    store
        .open_file("target", opened_file(), "opened")
        .required("open target");
    let mut pending = store.read("read").required("read pending");
    workspace_ops::create_changelist(&mut pending, "legacy", "", "opened")
        .required("create legacy owner");
    let mut alias = opened_file();
    alias.workspace_path = r"src\main.rs".to_owned();
    pending.changelists["legacy"].files.push(alias);
    sidecar::write_pending(&store.pending_path(), &pending).required("seed legacy pending");

    store
        .assign_files_with_description(
            &["src/main.rs".to_owned()],
            "target",
            Some("Merged ownership"),
            "assigned",
        )
        .required("assign aliases");
    let after = store.read("read").required("read assigned state");
    let observed = (
        after.changelists["target"].description.clone(),
        after
            .changelists
            .values()
            .flat_map(|change| change.files.iter())
            .count(),
    );
    remove_test_workspace(root);
    assert_eq!(observed, ("Merged ownership".to_owned(), 1));
}

#[cfg(windows)]
#[test]
fn assign_aliases_git_collision_reports_error_and_preserves_pending() {
    let (store, root) = test_store("assign-git-collision");
    let git_root = root.join("repo");
    let repository = Repository::init(&git_root).required("initialize Git fixture");
    let blob = repository.blob(b"same bytes\n").required("write blob");
    let mut builder = repository.treebuilder(None).required("create tree");
    builder
        .insert("Case.txt", blob, 0o100644)
        .required("insert first exact Git path");
    builder
        .insert("case.txt", blob, 0o100644)
        .required("insert second exact Git path");
    let tree_id = builder.write().required("write tree");
    let tree = repository.find_tree(tree_id).required("read tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "case collision",
            &tree,
            &[],
        )
        .required("commit fixture");
    let store = store.with_repository(&git_root);
    let mut file = opened_file();
    file.workspace_path = "Case.txt".to_owned();
    file.depot_path = "//depot/Case.txt".to_owned();
    file.have_rev = blob.to_string();
    store
        .open_file(DEFAULT_CHANGELIST, file, "opened")
        .required("open file");
    let before = fs::read(store.pending_path()).required("read before");

    let result = store
        .assign_file("Case.txt", "target", "assigned")
        .map_err(|e| e.to_string());
    let after = fs::read(store.pending_path()).required("read after");
    drop(tree);
    drop(builder);
    drop(repository);
    remove_test_workspace(root);
    assert_eq!(
        (result, after),
        (
            Err("multiple Git paths match 'Case.txt'".to_owned()),
            before
        )
    );
}

#[test]
#[cfg(windows)]
fn assign_git_identity_checks_index_and_accepts_case_only_rename() {
    let (store, root) = test_store("assign-index-identity");
    let git_root = root.join("repo");
    let repository = Repository::init(&git_root).required("initialize Git fixture");
    let blob = repository.blob(b"same bytes\n").required("write blob");
    let mut builder = repository.treebuilder(None).required("create tree");
    builder
        .insert("Case.txt", blob, 0o100644)
        .required("insert HEAD path");
    let head_tree_id = builder.write().required("write HEAD tree");
    let head_tree = repository
        .find_tree(head_tree_id)
        .required("read HEAD tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "index identity",
            &head_tree,
            &[],
        )
        .required("commit fixture");
    builder
        .insert("case.txt", blob, 0o100644)
        .required("insert colliding index path");
    let collision_tree_id = builder.write().required("write colliding tree");
    let collision_tree = repository
        .find_tree(collision_tree_id)
        .required("read colliding tree");
    let mut index = repository.index().required("open index");
    index
        .read_tree(&collision_tree)
        .required("seed colliding index");
    index.write().required("write colliding index");
    let store = store.with_repository(&git_root);
    let mut file = opened_file();
    file.workspace_path = "Case.txt".to_owned();
    file.depot_path = "//depot/Case.txt".to_owned();
    file.have_rev = blob.to_string();
    store
        .open_file(DEFAULT_CHANGELIST, file, "opened")
        .required("open file");
    let before = fs::read(store.pending_path()).required("read before");
    let rejected = store
        .assign_files(&["Case.txt".to_owned()], "target", "assigned")
        .map_err(|error| error.to_string());
    let after_rejection = fs::read(store.pending_path()).required("read rejected pending");
    builder
        .remove("Case.txt")
        .required("create case-only rename");
    let renamed_tree_id = builder.write().required("write renamed tree");
    let renamed_tree = repository
        .find_tree(renamed_tree_id)
        .required("read renamed tree");
    index
        .read_tree(&renamed_tree)
        .required("seed renamed index");
    index.write().required("write renamed index");
    store
        .assign_file("Case.txt", "target", "assigned")
        .required("assign renamed file");
    let assigned = store.read("read").required("read assigned file");
    let observed = (
        rejected,
        after_rejection,
        assigned.changelists["target"].files[0].auto,
    );
    drop(index);
    drop(renamed_tree);
    drop(collision_tree);
    drop(head_tree);
    drop(builder);
    drop(repository);
    remove_test_workspace(root);
    assert_eq!(
        observed,
        (
            Err("multiple Git paths match 'Case.txt'".to_owned()),
            before,
            Some(false),
        )
    );
}

#[test]
fn assign_git_identity_accepts_unborn_repository() {
    let (store, root) = test_store("assign-unborn-identity");
    let git_root = root.join("repo");
    let repository = Repository::init(&git_root).required("initialize unborn Git fixture");
    let store = store.with_repository(&git_root);
    store
        .open_file(DEFAULT_CHANGELIST, opened_file(), "opened")
        .required("open file");
    store
        .assign_file("src/main.rs", "target", "assigned")
        .required("assign unborn file");
    let assigned = store.read("read").required("read assigned file");
    let observed = assigned.changelists["target"].files[0].auto;
    drop(repository);
    remove_test_workspace(root);
    assert_eq!(observed, Some(false));
}

#[cfg(windows)]
#[test]
fn assign_nested_git_case_collision_rejected_by_repository_method() {
    let (store, root) = test_store("assign-nested-git-collision");
    let git_root = root.join("repo");
    let repository = Repository::init(&git_root).required("initialize nested Git fixture");
    let blob = repository.blob(b"nested\n").required("write nested blob");

    let mut src_builder = repository.treebuilder(None).required("create Src tree");
    src_builder
        .insert("Item.txt", blob, 0o100644)
        .required("insert Src/Item.txt");
    let src_id = src_builder.write().required("write Src tree");
    let src_tree = repository.find_tree(src_id).required("read Src tree");

    let mut lower_builder = repository.treebuilder(None).required("create src tree");
    lower_builder
        .insert("item.txt", blob, 0o100644)
        .required("insert src/item.txt");
    let lower_id = lower_builder.write().required("write src tree");
    let lower_tree = repository.find_tree(lower_id).required("read src tree");

    let mut root_builder = repository.treebuilder(None).required("create root tree");
    root_builder
        .insert("Src", src_id, git2::FileMode::Tree.into())
        .required("insert Src directory");
    root_builder
        .insert("src", lower_id, git2::FileMode::Tree.into())
        .required("insert src directory");
    let root_tree_id = root_builder.write().required("write root tree");
    let root_tree = repository
        .find_tree(root_tree_id)
        .required("read root tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create nested fixture signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "nested case collision",
            &root_tree,
            &[],
        )
        .required("commit nested fixture");

    let git_repository =
        crate::GitRepository::discover(&git_root).required("discover nested Git fixture");
    let store = store.with_repository(&git_root);
    let mut file = opened_file();
    file.workspace_path = "Src/Item.txt".to_owned();
    file.depot_path = "//depot/Src/Item.txt".to_owned();
    let result = store
        .open_and_assign_files_with_description_with_repository(
            &git_repository,
            &[file],
            &["Src/Item.txt".to_owned()],
            "target",
            Some("nested collision"),
            "2026-09-11T17:00:00.000Z",
        )
        .map_err(|error| error.to_string());

    drop(lower_tree);
    drop(src_tree);
    drop(root_tree);
    drop(root_builder);
    drop(lower_builder);
    drop(src_builder);
    drop(repository);
    remove_test_workspace(root);
    assert_eq!(
        result,
        Err("multiple Git paths match 'Src/Item.txt'".to_owned())
    );
}

#[test]
fn assign_nested_git_exact_paths_accepted_by_repository_method() {
    let (store, root) = test_store("assign-nested-git-exact");
    let git_root = root.join("repo");
    let repository = Repository::init(&git_root).required("initialize exact nested Git fixture");
    let item_blob = repository.blob(b"item\n").required("write exact Item blob");
    let other_blob = repository
        .blob(b"other\n")
        .required("write exact Other blob");
    let mut src_builder = repository
        .treebuilder(None)
        .required("create exact src tree");
    src_builder
        .insert("Item.txt", item_blob, 0o100644)
        .required("insert exact src/Item.txt");
    src_builder
        .insert("Other.txt", other_blob, 0o100644)
        .required("insert exact src/Other.txt");
    let src_id = src_builder.write().required("write exact src tree");
    let src_tree = repository.find_tree(src_id).required("read exact src tree");
    let mut root_builder = repository
        .treebuilder(None)
        .required("create exact root tree");
    root_builder
        .insert("src", src_id, git2::FileMode::Tree.into())
        .required("insert exact src directory");
    let root_tree_id = root_builder.write().required("write exact root tree");
    let root_tree = repository
        .find_tree(root_tree_id)
        .required("read exact root tree");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create exact fixture signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "exact nested paths",
            &root_tree,
            &[],
        )
        .required("commit exact nested fixture");

    let git_repository =
        crate::GitRepository::discover(&git_root).required("discover exact nested Git fixture");
    let store = store.with_repository(&git_root);
    let mut file = opened_file();
    file.workspace_path = "src/Item.txt".to_owned();
    file.depot_path = "//depot/src/Item.txt".to_owned();
    store
        .open_and_assign_files_with_description_with_repository(
            &git_repository,
            &[file],
            &["src/Item.txt".to_owned()],
            "target",
            Some("exact nested path"),
            "2026-09-11T17:00:00.000Z",
        )
        .required("assign exact nested path");

    drop(src_tree);
    drop(root_tree);
    drop(root_builder);
    drop(src_builder);
    drop(repository);
    remove_test_workspace(root);
}

#[test]
fn assign_files_rejects_empty_list_without_mutating_pending_state() {
    let (store, root) = test_store("assign-files-empty");
    store
        .open_file(DEFAULT_CHANGELIST, opened_file(), "opened")
        .required("open file");
    let before_bytes = fs::read(store.pending_path()).required("read pending before rejection");
    let before_state = store
        .read("ignored")
        .required("read state before rejection");
    let paths = Vec::new();

    let result = store.assign_files(&paths, "feature", "rejected");
    assert!(matches!(
        result,
        Err(WorkspaceStoreError::Workspace(
            WorkspaceOpError::AssignRequiresFiles
        ))
    ));
    assert_eq!(
        fs::read(store.pending_path()).required("read pending after rejection"),
        before_bytes
    );
    assert_eq!(
        store.read("ignored").required("read state after rejection"),
        before_state
    );
    remove_test_workspace(root);
}

#[test]
fn rejected_mutation_keeps_existing_pending_bytes_unchanged() {
    let (store, root) = test_store("rejected");
    let state = default_pending_state("initial");
    sidecar::write_pending(&store.pending_path(), &state).required("write initial pending");
    let before = fs::read(store.pending_path()).required("read initial pending");

    let result = store.create_changelist("feature/fix", "invalid", "rejected");
    assert!(matches!(
        result,
        Err(WorkspaceStoreError::Workspace(
            WorkspaceOpError::Changelist(_)
        ))
    ));
    assert_eq!(
        fs::read(store.pending_path()).required("read unchanged pending"),
        before
    );
    remove_test_workspace(root);
}

#[test]
fn malformed_pending_refuses_mutation_without_replacing_bytes() {
    let (store, root) = test_store("malformed");
    fs::create_dir_all(store.lock_path()).required("create worktree directory");
    fs::write(store.pending_path(), b"{ malformed pending").required("write malformed pending");
    let before = fs::read(store.pending_path()).required("read malformed pending");

    let result = store.create_changelist("feature", "should refuse", "rejected");
    assert!(matches!(
        result,
        Err(WorkspaceStoreError::Sidecar(SidecarError::Parse { .. }))
    ));
    assert_eq!(
        fs::read(store.pending_path()).required("read unchanged malformed pending"),
        before
    );
    remove_test_workspace(root);
}

#[test]
fn rollback_removes_nested_created_directories_after_files() {
    let (_store, root) = test_store("rollback-directories");
    let outer = root.join("dir");
    let inner = outer.join("nested");
    let outer_file = outer.join("sibling.txt");
    let inner_file = inner.join("file.txt");
    fs::create_dir_all(&inner).required("create rollback directories");
    fs::write(&outer_file, b"sibling").required("write rollback sibling");
    fs::write(&inner_file, b"nested").required("write rollback nested");

    WorkspaceStore::restore_files_and_directories(
        &[(outer_file.clone(), None), (inner_file.clone(), None)],
        &[outer.clone(), inner.clone()],
    )
    .required("restore rollback directories");

    assert!(!outer_file.exists());
    assert!(!inner_file.exists());
    assert!(!outer.exists());
    assert!(!inner.exists());
    remove_test_workspace(root);
}

#[test]
fn submitted_revert_rolls_back_all_state_when_pending_write_fails() {
    let (store, root) = test_store("submitted-rollback");
    let repo_root = root.join("repo");
    fs::create_dir_all(&repo_root).required("create submitted test repository");
    let repository = Repository::init(&repo_root).required("initialize submitted repository");

    commit_index(&repository, "initial");
    let worktree = repository
        .workdir()
        .required("submitted repository has a worktree");
    let sibling = Path::new("dir/sibling.txt");
    let nested = Path::new("dir/nested/file.txt");
    fs::create_dir_all(worktree.join("dir/nested")).required("create submitted files");
    fs::write(worktree.join(sibling), b"sibling\n").required("write submitted sibling");
    fs::write(worktree.join(nested), b"nested\n").required("write submitted nested");
    {
        let mut index = repository.index().required("read submitted add index");
        index.add_path(sibling).required("stage submitted sibling");
        index.add_path(nested).required("stage submitted nested");
        index.write().required("write submitted add index");
    }
    commit_index(&repository, "add files");
    fs::remove_file(worktree.join(sibling)).required("remove submitted sibling");
    fs::remove_file(worktree.join(nested)).required("remove submitted nested");
    fs::remove_dir(worktree.join("dir/nested")).required("remove submitted nested directory");
    fs::remove_dir(worktree.join("dir")).required("remove submitted directory");
    {
        let mut index = repository.index().required("read submitted delete index");
        index
            .remove_path(sibling)
            .required("stage submitted sibling delete");
        index
            .remove_path(nested)
            .required("stage submitted nested delete");
        index.write().required("write submitted delete index");
    }
    let target = commit_index(&repository, "delete files");
    let discovered = GitRepository::discover(&repo_root).required("discover submitted repository");
    let pending_before = store.pending_path();
    let counter_before = store.counter_path();
    sidecar::write_pending(&pending_before, &default_pending_state("before rollback"))
        .required("write submitted pending state");
    fs::write(&counter_before, b"41\n").required("write submitted counter");
    let pending_bytes_before = fs::read(&pending_before).required("read submitted pending");
    let counter_bytes_before = fs::read(&counter_before).required("read submitted counter");
    let result = store.revert_submitted_change_with_pending_writer(
        SubmittedRevertRequest {
            repo_root: &repo_root,
            repository: &discovered,
            clone_prefix: "main",
            target,
            force: false,
            timestamp: "rollback",
        },
        |path, _state| {
            fs::write(path, b"{corrupted pending state}")
                .required("corrupt pending state before failure");
            Err(SidecarError::Write {
                path: path.to_path_buf(),
                source: Box::new(io::Error::other("injected pending write failure")),
            })
        },
    );

    assert!(matches!(result, Err(WorkspaceStoreError::Sidecar(_))));
    assert!(!worktree.join(sibling).exists());
    assert!(!worktree.join(nested).exists());
    assert!(!worktree.join("dir").exists());
    assert_eq!(
        fs::read(&pending_before).required("read rolled back pending"),
        pending_bytes_before
    );
    assert_eq!(
        fs::read(&counter_before).required("read rolled back counter"),
        counter_bytes_before
    );
    remove_test_workspace(root);
}

#[test]
fn revert_named_cl_with_stale_chunk_assignment_refuses_instead_of_deleting_unassigned_edits() {
    let (store, root) = test_store("revert-stale-chunk");
    let repo_root = root.join("repo");
    fs::create_dir_all(&repo_root).required("create stale-chunk repo");
    let repository = Repository::init(&repo_root).required("init stale-chunk repo");
    let file = repo_root.join("shared.txt");
    let head_bytes = b"one\ntwo\nthree\nfour\nfive\n";
    fs::write(&file, head_bytes).required("write stale-chunk head file");
    let mut index = repository.index().required("read stale-chunk index");
    index
        .add_path(Path::new("shared.txt"))
        .required("stage stale-chunk file");
    index.write().required("persist stale-chunk index");
    let head_oid = commit_index(&repository, "initial");
    let discovered =
        GitRepository::discover(&repo_root).required("discover stale-chunk repository");

    // Worktree has two edits: line 1 was edited again after being assigned to `cl-a`
    // (making `cl-a`'s chunk assignment stale), and line 5 is an unassigned `default` edit.
    let working_bytes = b"one-mutated\ntwo\nthree\nfour\nfive-default\n";
    fs::write(&file, working_bytes).required("write mutated shared file");

    let mut pending = default_pending_state("stale-chunk-seed");
    pending.changelists.insert(
        "cl-a".to_owned(),
        crate::sidecar::PendingChangelist {
            description: "stale chunk cl".to_owned(),
            files: vec![OpenedFile {
                workspace_path: "shared.txt".to_owned(),
                depot_path: "//depot/shared.txt".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: head_oid.to_string(),
                opened_at: "stale-chunk-seed".to_owned(),
                auto: None,
                moved_from: None,
            }],
            created_at: "stale-chunk-seed".to_owned(),
            updated_at: "stale-chunk-seed".to_owned(),
            blocks: None,
        },
    );
    pending.chunk_ownership = Some(std::collections::BTreeMap::from([(
        "//depot/shared.txt".to_owned(),
        vec![ChunkAssignment {
            head_start: 10,
            head_lines: 1,
            cl: "cl-a".to_owned(),
            sig: Some("stale-signature-that-matches-nothing".to_owned()),
        }],
    )]));
    sidecar::write_pending(&store.pending_path(), &pending)
        .required("write stale-chunk pending state");
    drop(discovered);

    let result =
        store.revert_opened_files(&repo_root, &[], Some("cl-a"), true, "stale-chunk-revert");

    let error = result.required_err(
        "reverting a changelist whose chunk ownership cannot be resolved must refuse instead of discarding unassigned edits",
    );
    let message = error.to_string();
    assert!(
        message.contains("unresolved") || message.contains("chunk ownership"),
        "expected unresolved chunk ownership error, got: {message}"
    );
    assert_eq!(
        fs::read(&file).required("read shared.txt after refused revert"),
        working_bytes
    );
    remove_test_workspace(root);
}

#[test]
fn reconcile_retries_cleanly_after_mid_refresh_state_write_failure() {
    let (store, root) = test_store("reconcile-retry");
    let repo_root = root.join("repo");
    fs::create_dir_all(&repo_root).required("create repo root");
    let raw = Repository::init(&repo_root).required("init repo");
    raw.config()
        .required("open config")
        .set_bool("core.autocrlf", false)
        .required("disable autocrlf");
    let sig = Signature::now("Marcus Markiewicz", "marcusm@example.invalid").required("signature");
    fs::write(repo_root.join("tracked.txt"), b"from-bytes\n").required("write from");
    let mut idx = raw.index().required("open index");
    idx.add_path(Path::new("tracked.txt"))
        .required("stage from");
    idx.write().required("write index");
    let t1 = raw
        .find_tree(idx.write_tree().required("tree 1"))
        .required("find t1");
    let from = raw
        .commit(Some("refs/heads/main"), &sig, &sig, "from", &t1, &[])
        .required("commit from");
    raw.set_head("refs/heads/main").required("set head");

    let b2 = raw.blob(b"to-bytes\n").required("blob to");
    let mut tb = raw.treebuilder(Some(&t1)).required("treebuilder");
    tb.insert("tracked.txt", b2, 0o100644).required("insert to");
    let t2 = raw
        .find_tree(tb.write().required("tree 2"))
        .required("find t2");
    let parent = raw.find_commit(from).required("find from");
    let to = raw
        .commit(Some("refs/heads/main"), &sig, &sig, "to", &t2, &[&parent])
        .required("commit to");
    drop(parent);
    drop(t2);
    drop(tb);
    drop(t1);
    drop(idx);
    drop(raw);

    // Seed state.json with stale_checkout = from -> to while worktree is still at `from`.
    let seeded_state = WorkspaceState {
        version: STATE_VERSION,
        last_known_head: Some(from.to_string()),
        last_reconcile_at: Some("seed".to_owned()),
        stale_checkout: Some(crate::sidecar::StaleCheckout {
            from: from.to_string(),
            to: to.to_string(),
        }),
    };
    let state_path = store.paths.state_path(&store.worktree);
    sidecar::write_state(&state_path, &seeded_state).required("write seeded state");

    let discovered = GitRepository::discover(&repo_root).required("discover repo");
    let err = store
        .reconcile_with_writers(
            &discovered,
            "first-try",
            default_pending_state("first-try"),
            WorkspaceState {
                version: STATE_VERSION,
                last_known_head: None,
                last_reconcile_at: None,
                stale_checkout: None,
            },
            sidecar::write_pending,
            |path, _| {
                Err(SidecarError::Write {
                    path: path.to_path_buf(),
                    source: Box::new(std::io::Error::other("injected state write failure")),
                })
            },
        )
        .required_err("first reconcile must fail on injected state write error");
    assert!(err.to_string().contains("injected state write failure"));
    // Worktree already moved to `to`, while state.json still holds stale_checkout.
    assert_eq!(
        fs::read(repo_root.join("tracked.txt")).required("read refreshed worktree"),
        b"to-bytes\n"
    );
    let (persisted, _) = sidecar::read_state_strict(&state_path, seeded_state.clone())
        .required("read persisted state");
    assert!(persisted.stale_checkout.is_some());

    // Retry must converge cleanly instead of wedging with StaleCheckout.
    let report = store
        .reconcile(&discovered, "retry")
        .required("retry reconcile must converge cleanly");
    assert!(report.stale_checkout_refreshed);
    let (converged, _) =
        sidecar::read_state_strict(&state_path, seeded_state).required("read converged state");
    assert!(converged.stale_checkout.is_none());
    assert_eq!(converged.last_known_head, Some(to.to_string()));
    drop(discovered);
    remove_test_workspace(root);
}

#[test]
fn move_revert_destination_distinction_respects_repository_case_sensitivity() {
    assert!(
        move_revert_destination_is_distinct("foo.txt", "Foo.txt", false),
        "case-sensitive repos must treat Foo.txt and foo.txt as distinct files"
    );
    assert!(
        !move_revert_destination_is_distinct("foo.txt", "Foo.txt", true),
        "case-insensitive repos treat Foo.txt and foo.txt as the same physical slot"
    );
    assert!(
        !move_revert_destination_is_distinct("caf\u{00e9}.txt", "Caf\u{00e9}.txt", true),
        "case-insensitive repos must fold non-ASCII case-only renames to one slot"
    );
    assert!(
        move_revert_destination_is_distinct("caf\u{00e9}.txt", "Caf\u{00e9}.txt", false),
        "case-sensitive repos must keep non-ASCII case variants distinct"
    );
    assert!(
        !move_revert_destination_is_distinct("same.txt", "same.txt", false),
        "identical paths are never distinct"
    );
}
