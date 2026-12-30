use super::*;
use crate::checkout_form::CheckoutFormError;
use crate::git_engine::GitRepositoryError;
use crate::sidecar::PENDING_VERSION;
use crate::test_support::{Required, RequiredErr};
use crate::workspace::{default_pending_state, ChangelistNameError, DEFAULT_CHANGELIST};
use git2::{Repository, Signature};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn revert_directory_selectors_preserve_each_changelist_owner() {
    let mut state = default_pending_state("seed");
    for name in ["feature", "other"] {
        create_changelist(&mut state, name, "", "seed").required("create selector owner");
        state
            .changelists
            .get_mut(name)
            .required("selector owner")
            .files
            .push(OpenedFile {
                workspace_path: "src/main.rs".to_owned(),
                depot_path: "//depot/src/main.rs".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "seed".to_owned(),
                opened_at: "seed".to_owned(),
                auto: None,
                moved_from: None,
            });
    }
    let targets = select_revert_targets(
        &state,
        &[
            ".".to_owned(),
            "src/...".to_owned(),
            "src/main.rs".to_owned(),
        ],
        None,
        false,
    )
    .required("select each directory owner once");
    assert_eq!(
        targets
            .iter()
            .map(|target| target.changelist.as_str())
            .collect::<Vec<_>>(),
        vec!["feature", "other"]
    );
}

struct TestRepository {
    path: PathBuf,
}

impl TestRepository {
    fn new(name: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("system clock is before Unix epoch")
            .as_nanos();
        let path = PathBuf::from("target")
            .join("workspace-ops-tests")
            .join(format!("{name}-{unique}"));
        fs::create_dir_all(&path).required("create workspace ops test repository");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestRepository {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).required("remove workspace ops test repository");
    }
}

fn committed_test_repository(name: &str) -> (TestRepository, Repository) {
    let test_repository = TestRepository::new(name);
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").required("create test signature");
    let tree_id = repository
        .treebuilder(None)
        .required("create empty tree builder")
        .write()
        .required("write empty tree");
    let tree = repository.find_tree(tree_id).required("find empty tree");
    repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .required("create initial commit");
    drop(tree);
    (test_repository, repository)
}

fn commit_file(repository: &Repository, path: &str, contents: &[u8]) {
    let worktree = repository
        .workdir()
        .required("test repository has a worktree");
    let path = Path::new(path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(worktree.join(parent)).required("create test file directory");
    }
    fs::write(worktree.join(path), contents).required("write test file");
    let mut index = repository.index().required("read test index");
    index.add_path(path).required("stage test file");
    let tree_id = index.write_tree().required("write test tree");
    index.write().required("write test index");
    let tree = repository.find_tree(tree_id).required("find test tree");
    let parent = repository
        .head()
        .required("read test HEAD")
        .peel_to_commit()
        .required("find test parent");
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

fn stage_path(repository: &Repository, path: &str) {
    let mut index = repository.index().required("read test index for staging");
    index.add_path(Path::new(path)).required("stage test path");
    index.write().required("write staged test index");
}

fn remove_from_index(repository: &Repository, path: &str) {
    let mut index = repository.index().required("read test index for deletion");
    index
        .remove_path(Path::new(path))
        .required("remove test path from index");
    index.write().required("write deletion test index");
}

fn add_index_conflict(repository: &Repository, path: &str) {
    let ancestor = repository
        .blob(b"ancestor")
        .required("create ancestor conflict blob");
    let ours = repository
        .blob(b"ours")
        .required("create ours conflict blob");
    let theirs = repository
        .blob(b"theirs")
        .required("create theirs conflict blob");
    let entry = |oid, stage: u16| git2::IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: 0o100644,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: oid,
        flags: stage << 12,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    };
    let ancestor = entry(ancestor, 1);
    let ours = entry(ours, 2);
    let theirs = entry(theirs, 3);
    let mut index = repository.index().required("read test index for conflict");
    index.add(&ancestor).required("add ancestor conflict entry");
    index.add(&ours).required("add ours conflict entry");
    index.add(&theirs).required("add theirs conflict entry");
    index.write().required("write conflicted test index");
}

fn file(workspace_path: &str, depot_path: &str) -> OpenedFile {
    OpenedFile {
        workspace_path: workspace_path.to_owned(),
        depot_path: depot_path.to_owned(),
        action: "edit".to_owned(),
        file_type: "text".to_owned(),
        have_rev: "1".to_owned(),
        opened_at: "2026-09-11T00:00:00Z".to_owned(),
        auto: None,
        moved_from: None,
    }
}

fn state() -> PendingState {
    let mut state = default_pending_state("initial");
    create_changelist(&mut state, "feature", "Feature", "initial")
        .required("create feature changelist");
    state
}

#[test]
fn submit_targets_deduplicate_case_variant_workspace_paths() {
    let mut state = state();
    let value = state
        .changelists
        .get_mut("feature")
        .required("feature changelist");
    value.files.extend([
        OpenedFile {
            workspace_path: "Cargo.lock".to_owned(),
            depot_path: "//depot/Cargo.lock".to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "1".to_owned(),
            opened_at: "initial".to_owned(),
            auto: None,
            moved_from: None,
        },
        OpenedFile {
            workspace_path: "cargo.lock".to_owned(),
            depot_path: "//depot/cargo.lock".to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "1".to_owned(),
            opened_at: "initial".to_owned(),
            auto: None,
            moved_from: None,
        },
    ]);

    let targets = select_submit_targets(&state, "feature").required("deduplicate submit targets");
    #[cfg(windows)]
    {
        assert_eq!(
            targets.len(),
            1,
            "case variants of one physical file must submit once"
        );
        assert_eq!(
            targets[0].file.workspace_path, "Cargo.lock",
            "the canonical case variant wins"
        );
    }
    #[cfg(not(windows))]
    {
        assert_eq!(
            targets.len(),
            2,
            "case-sensitive hosts keep distinct path casings as separate submit targets"
        );
    }
}

fn assigned_state(changelist: &str) -> PendingState {
    let mut state = state();
    state.chunk_ownership = Some(BTreeMap::from([(
        "//depot/src/main.rs".to_owned(),
        vec![ChunkAssignment {
            head_start: 0,
            head_lines: 1,
            cl: changelist.to_owned(),
            sig: Some(chunk_signature(&[b"a\n".as_slice()], &[b"A\n".as_slice()])),
        }],
    )]));
    state
}

fn repository_visibility_state(changelist: &str, depot_path: &str) -> PendingState {
    let mut state = state();
    state.chunk_ownership = Some(BTreeMap::from([(
        depot_path.to_owned(),
        vec![ChunkAssignment {
            head_start: 0,
            head_lines: 1,
            cl: changelist.to_owned(),
            sig: None,
        }],
    )]));
    state
}

#[test]
fn changelist_and_opened_operations_preserve_sidecar_types() {
    let mut state = state();
    assert_eq!(
        changelists(&state),
        vec![DEFAULT_CHANGELIST.to_owned(), "feature".to_owned()]
    );
    open_file(
        &mut state,
        "default",
        file("src/main.rs", "//depot/src/main.rs"),
        "opened",
    )
    .required("open file");

    let opened = opened_files(&state, Some("default")).required("list opened files");
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].file.workspace_path, "src/main.rs");
    assert_eq!(state.changelists[DEFAULT_CHANGELIST].updated_at, "opened");
    assert_eq!(state.version, PENDING_VERSION);
}

#[test]
fn open_refuses_missing_changelists_and_duplicate_paths() {
    let mut state = state();
    let opened = file("src/main.rs", "//depot/src/main.rs");
    assert_eq!(
        open_file(&mut state, "missing", opened.clone(), "now"),
        Err(WorkspaceOpError::MissingChangelist("missing".to_owned()))
    );
    open_file(&mut state, "default", opened.clone(), "now").required("open first file");
    assert_eq!(
        open_file(&mut state, "feature", opened, "later"),
        Err(WorkspaceOpError::AlreadyOpened("src/main.rs".to_owned()))
    );
}

#[test]
fn reopen_moves_files_and_refuses_same_or_missing_destinations() {
    let mut state = state();
    open_file(
        &mut state,
        "default",
        file("src/main.rs", "//depot/src/main.rs"),
        "opened",
    )
    .required("open file");
    assert_eq!(
        reopen_file(&mut state, "src/main.rs", "missing", "moved"),
        Err(WorkspaceOpError::MissingChangelist("missing".to_owned()))
    );
    assert_eq!(
        reopen_file(&mut state, "src/main.rs", "default", "moved"),
        Err(WorkspaceOpError::AlreadyInChangelist("default".to_owned()))
    );
    reopen_file(&mut state, r"src\main.rs", "feature", "moved").required("reopen file");
    assert!(state.changelists["default"].files.is_empty());
    assert_eq!(
        state.changelists["feature"].files[0].workspace_path,
        "src/main.rs"
    );
    assert_eq!(state.changelists["feature"].updated_at, "moved");
}

#[test]
fn assign_files_gives_the_same_state_as_one_assign_for_each_file() {
    let mut start = assigned_state("feature");
    for (changelist, path) in [
        ("default", "a.txt"),
        ("feature", "b.txt"),
        ("review", "c.txt"),
        ("default", "stay.txt"),
    ] {
        if !start.changelists.contains_key(changelist) {
            create_changelist(&mut start, changelist, "", "created").required("create");
        }
        let opened = file(path, &format!("//depot/{path}"));
        open_file(&mut start, changelist, opened, "opened").required("open file");
    }
    if crate::workspace::find_opened_file(&start, "src/main.rs").is_none() {
        let opened = file("src/main.rs", "//depot/src/main.rs");
        open_file(&mut start, "default", opened, "opened").required("open file");
    }
    let paths = ["b.txt", "src/main.rs", "a.txt", "c.txt", "a.txt"].map(str::to_owned);

    let mut one_by_one = start.clone();
    for path in &paths {
        assign_file(&mut one_by_one, path, "review", "assigned").required("assign file");
    }
    let mut together = start.clone();
    assert!(
        assign_files_from_source(&mut together, &paths, "review", None, "assigned")
            .required("assign files")
    );

    assert_eq!(together, one_by_one);
    assert_eq!(together.changelists["review"].files.len(), 4);

    create_changelist(&mut start, "empty", "", "created").required("create");
    let mut unchanged = start.clone();
    let settled = ["c.txt".to_owned()];
    assert!(
        !assign_files_from_source(&mut unchanged, &settled, "review", None, "assigned")
            .required("assign settled file")
    );
    assert_eq!(unchanged, start, "an empty changelist must stay");
    let missing = ["a.txt".to_owned(), "missing.txt".to_owned()];
    assert!(assign_files_from_source(&mut start, &missing, "review", None, "assigned").is_err());
}

#[test]
fn assign_file_creates_target_and_moves_normalized_file() {
    let mut state = state();
    let mut opened = file("src/main.rs", "//depot/src/main.rs");
    opened.auto = Some(true);
    open_file(&mut state, "default", opened, "opened").required("open file");

    assign_file(&mut state, r"src\main.rs", "review", "assigned").required("assign file");

    let review = state
        .changelists
        .get("review")
        .required("review changelist");
    assert_eq!(review.description, "");
    assert_eq!(review.created_at, "assigned");
    assert_eq!(review.updated_at, "assigned");
    assert_eq!(review.files.len(), 1);
    assert_eq!(review.files[0].workspace_path, "src/main.rs");
    assert_eq!(review.files[0].auto, Some(false));
    assert_eq!(state.changelists[DEFAULT_CHANGELIST].updated_at, "assigned");
}

#[cfg(windows)]
#[test]
fn legacy_alias_assign_transfers_all_physical_file_owners() {
    let (_test_repository, repository) = committed_test_repository("legacy-alias-assign");
    let canonical_path = "src/features/integrations/IntegrationsContent.tsx";
    let legacy_path = "src/features/integrations/integrationscontent.tsx";
    let base_bytes = b"synthetic base content\n";
    commit_file(&repository, canonical_path, base_bytes);
    let worktree = repository
        .workdir()
        .required("test repository has a worktree");
    let _base_bytes_through_legacy_spelling = fs::read(worktree.join(legacy_path))
        .required("read base bytes through lowercase filesystem spelling");
    let head = repository.head().required("read tracked blob HEAD");
    let commit = head.peel_to_commit().required("find tracked blob commit");
    let tree = commit.tree().required("read tracked blob tree");
    let tracked_blob = tree
        .get_path(Path::new(canonical_path))
        .required("find tracked file blob")
        .id()
        .to_string();

    let mut state = default_pending_state("opened");
    create_changelist(
        &mut state,
        "photon-manual-verified",
        "Verified manually",
        "opened",
    )
    .required("create photon manual verified changelist");

    let mut canonical_file = file(canonical_path, &format!("//depot/{canonical_path}"));
    canonical_file.have_rev = tracked_blob.clone();
    state
        .changelists
        .get_mut(DEFAULT_CHANGELIST)
        .required("default changelist")
        .files
        .push(canonical_file);

    let mut legacy_file = file(legacy_path, &format!("//depot/{legacy_path}"));
    legacy_file.have_rev = tracked_blob;
    state
        .changelists
        .get_mut("photon-manual-verified")
        .required("photon manual verified changelist")
        .files
        .push(legacy_file);

    assign_file(
        &mut state,
        canonical_path,
        "imessage-owner-controls-verified",
        "assigned",
    )
    .required("assign canonical file");

    let owners = state
        .changelists
        .iter()
        .filter(|(_, changelist)| {
            changelist.files.iter().any(|opened| {
                opened.workspace_path == canonical_path || opened.workspace_path == legacy_path
            })
        })
        .map(|(name, _)| name.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        owners,
        BTreeSet::from(["imessage-owner-controls-verified".to_owned()]),
        "legacy physical file must have one whole-file owner"
    );
}

#[test]
fn assign_file_same_changelist_is_a_no_op() {
    let mut state = state();
    open_file(
        &mut state,
        "feature",
        file("src/main.rs", "//depot/src/main.rs"),
        "opened",
    )
    .required("open file");
    let before = state.clone();

    assign_file(&mut state, r"src\main.rs", "feature", "ignored")
        .required("assign already placed file");

    assert_eq!(state, before);
}

#[test]
fn assign_aliases_already_targeted_converges_to_one_manual_owner() {
    let mut state = state();
    create_changelist(&mut state, "target", "", "opened").required("create target");
    open_file(
        &mut state,
        "target",
        file("src/main.rs", "//depot/src/main.rs"),
        "opened",
    )
    .required("open target");
    create_changelist(&mut state, "legacy", "", "opened").required("create legacy owner");
    state.changelists["legacy"]
        .files
        .push(file(r"src\main.rs", "//depot/src/main.rs"));

    assign_file(&mut state, "src/main.rs", "target", "assigned").required("assign aliases");
    let rows = state
        .changelists
        .iter()
        .flat_map(|(name, change)| {
            change
                .files
                .iter()
                .map(move |file| (name.clone(), file.clone()))
        })
        .collect::<Vec<_>>();
    let mut expected = file("src/main.rs", "//depot/src/main.rs");
    expected.auto = Some(false);
    assert_eq!(rows, vec![("target".to_owned(), expected)]);
}

#[test]
fn assign_aliases_preserves_other_explicit_chunk_owner() {
    let mut state = state();
    let opened = file("src/main.rs", "//depot/src/main.rs");
    open_file(&mut state, DEFAULT_CHANGELIST, opened.clone(), "opened").required("open default");
    create_changelist(&mut state, "legacy", "", "opened").required("create legacy owner");
    state.changelists["legacy"]
        .files
        .push(file(r"src\main.rs", "//depot/src/main.rs"));
    create_changelist(&mut state, "partial", "", "opened").required("create partial owner");
    state.changelists["partial"].files.push(opened.clone());
    let assignments = Some(BTreeMap::from([(
        "//depot/src/main.rs".to_owned(),
        vec![ChunkAssignment {
            head_start: 0,
            head_lines: 1,
            cl: "partial".to_owned(),
            sig: None,
        }],
    )]));
    state.chunk_ownership = assignments.clone();

    assign_file(&mut state, "src/main.rs", "target", "assigned").required("assign aliases");
    let owners = state
        .changelists
        .iter()
        .filter(|(_, change)| !change.files.is_empty())
        .map(|(name, _)| name.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        (
            owners,
            state.chunk_ownership,
            state.changelists["partial"].files.clone()
        ),
        (
            BTreeSet::from(["partial".to_owned(), "target".to_owned()]),
            assignments,
            vec![opened]
        ),
    );
}

#[test]
fn assign_aliases_conflicting_metadata_reports_error_and_preserves_state() {
    let mut state = state();
    open_file(
        &mut state,
        DEFAULT_CHANGELIST,
        file("src/main.rs", "//depot/src/main.rs"),
        "opened",
    )
    .required("open default");
    create_changelist(&mut state, "legacy", "", "opened").required("create legacy owner");
    let mut legacy = file(r"src\main.rs", "//depot/src/main.rs");
    legacy.have_rev = "different-base".to_owned();
    state.changelists["legacy"].files.push(legacy);
    let before = state.clone();

    let result = assign_file(&mut state, "src/main.rs", "target", "assigned")
        .map_err(|error| error.to_string());
    // Conflicting base metadata must be reported before ownership is changed.
    assert_eq!(
        (result, state),
        (
            Err("conflicting opened aliases for 'src/main.rs'".to_owned()),
            before
        ),
    );
}

#[test]
fn assign_file_cleans_source_assignments_and_empty_named_source() {
    let mut state = state();
    let mut opened = file("src/main.rs", "//depot/src/main.rs");
    opened.auto = Some(true);
    open_file(&mut state, "feature", opened, "opened").required("open file");
    state.chunk_ownership = Some(BTreeMap::from([(
        "//depot/src/main.rs".to_owned(),
        vec![
            ChunkAssignment {
                head_start: 0,
                head_lines: 1,
                cl: "feature".to_owned(),
                sig: None,
            },
            ChunkAssignment {
                head_start: 1,
                head_lines: 1,
                cl: DEFAULT_CHANGELIST.to_owned(),
                sig: None,
            },
        ],
    )]));

    assign_file(&mut state, "src/main.rs", DEFAULT_CHANGELIST, "assigned").required("assign file");

    assert_eq!(
        state.changelists.keys().cloned().collect::<Vec<_>>(),
        vec![DEFAULT_CHANGELIST.to_owned()]
    );
    assert_eq!(state.changelists[DEFAULT_CHANGELIST].files.len(), 1);
    assert_eq!(
        state.changelists[DEFAULT_CHANGELIST].files[0].auto,
        Some(false)
    );
    assert_eq!(state.chunk_ownership, None);
}

#[test]
fn assign_file_missing_preserves_state() {
    let state_before = state();
    let mut state = state_before.clone();

    assert_eq!(
        assign_file(&mut state, "src/missing.rs", "review", "rejected"),
        Err(WorkspaceOpError::FileNotOpened("src/missing.rs".to_owned()))
    );
    assert_eq!(state, state_before);
}

#[test]
fn chunks_assignments_and_refusals_use_existing_chunk_semantics() {
    let mut state = state();
    let head = b"a\nb\nc\n";
    let work = b"A\nb\nC\n";
    let depot_path = "//depot/src/main.rs";
    let chunks = chunks_for_file(&state, depot_path, head, work, DEFAULT_CHANGELIST);
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].cl, DEFAULT_CHANGELIST);
    assert_eq!(
        chunk_for_file(&state, depot_path, head, work, 2, DEFAULT_CHANGELIST),
        Err(WorkspaceOpError::InvalidChunkIndex {
            index: 2,
            available: 2
        })
    );

    let assigned = assign_chunk(
        &mut state,
        ChunkAssignmentRequest {
            depot_path,
            head,
            work,
            index: 0,
            changelist: "feature",
            fallback_cl: DEFAULT_CHANGELIST,
            timestamp: "assigned",
        },
    )
    .required("assign first chunk");
    assert_eq!(assigned.cl, "feature");
    assert_eq!(
        state.chunk_ownership.as_ref().required("ownership")[depot_path].len(),
        1
    );
    assert_eq!(
        chunks_for_file(&state, depot_path, head, work, DEFAULT_CHANGELIST)[0].cl,
        "feature"
    );

    assert_eq!(
        unassign_chunk(&mut state, depot_path, head, work, 1, "unassigned"),
        Err(WorkspaceOpError::ChunkNotAssigned {
            depot_path: depot_path.to_owned(),
            index: 1
        })
    );
    unassign_chunk(&mut state, depot_path, head, work, 0, "unassigned")
        .required("unassign first chunk");
    assert_eq!(state.chunk_ownership, None);

    assert_eq!(
        assign_chunks(
            &mut state,
            depot_path,
            head,
            work,
            "feature",
            DEFAULT_CHANGELIST,
            "all-assigned",
        ),
        Ok(2)
    );
    assert!(
        chunks_for_file(&state, depot_path, head, work, DEFAULT_CHANGELIST)
            .iter()
            .all(|chunk| chunk.cl == "feature")
    );
}

#[test]
fn file_visibility_preserves_unassigned_and_non_text_defaults() {
    let state = state();
    let unassigned = file("src/main.rs", "//depot/src/main.rs");
    assert!(file_visible_for_changelist(
        &state,
        "feature",
        &unassigned,
        Some(b"a\n"),
        Some(b"A\n")
    ));
    assert!(!file_has_visible_chunks_for_changelist(
        &state,
        "feature",
        &unassigned,
        Some(b"a\n"),
        Some(b"A\n")
    ));

    let mut binary = file("src/main.rs", "//depot/src/main.rs");
    binary.file_type = "binary".to_owned();
    let state = assigned_state("feature");
    assert!(file_visible_for_changelist(
        &state,
        "feature",
        &binary,
        Some(b"a\n"),
        Some(b"A\n")
    ));
    assert!(file_has_visible_chunks_for_changelist(
        &state,
        "feature",
        &binary,
        Some(b"a\n"),
        Some(b"A\n")
    ));
}

#[test]
fn file_visibility_treats_missing_bytes_as_visible() {
    let state = assigned_state("feature");
    let opened = file("src/main.rs", "//depot/src/main.rs");
    assert!(file_visible_for_changelist(
        &state,
        "feature",
        &opened,
        None,
        Some(b"A\n")
    ));
    assert!(file_has_visible_chunks_for_changelist(
        &state,
        "feature",
        &opened,
        Some(b"a\n"),
        None
    ));
}

#[test]
fn file_visibility_matches_requested_chunk_owner() {
    let state = assigned_state("feature");
    let opened = file("src/main.rs", "//depot/src/main.rs");
    assert!(file_visible_for_changelist(
        &state,
        "feature",
        &opened,
        Some(b"a\n"),
        Some(b"A\n")
    ));
    assert!(file_has_visible_chunks_for_changelist(
        &state,
        "feature",
        &opened,
        Some(b"a\n"),
        Some(b"A\n")
    ));
    assert!(!file_visible_for_changelist(
        &state,
        "default",
        &opened,
        Some(b"a\n"),
        Some(b"A\n")
    ));
    assert!(!file_has_visible_chunks_for_changelist(
        &state,
        "default",
        &opened,
        Some(b"a\n"),
        Some(b"A\n")
    ));
}

#[test]
fn file_visible_for_changelist_from_repository_matches_owned_and_non_owned_changelists() {
    let (test_repository, repository) = committed_test_repository("visibility-owned-and-non-owned");
    commit_file(&repository, "src/main.rs", b"a\n");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree");
    fs::write(worktree.join("src/main.rs"), b"A\n").required("write changed worktree file");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let state = repository_visibility_state("feature", "//depot/src/main.rs");
    let opened = file("src/main.rs", "//depot/src/main.rs");

    assert!(
        file_visible_for_changelist_from_repository(&state, "feature", &opened, &discovered)
            .required("read owned visibility")
    );
    assert!(file_has_visible_chunks_for_changelist_from_repository(
        &state,
        "feature",
        &opened,
        &discovered
    )
    .required("read owned chunk visibility"));
    assert!(!file_visible_for_changelist_from_repository(
        &state,
        DEFAULT_CHANGELIST,
        &opened,
        &discovered
    )
    .required("read non-owned visibility"));
}

#[test]
fn file_visible_for_changelist_from_repository_treats_missing_bytes_as_visible() {
    let (missing_head_repository, missing_head_git) =
        committed_test_repository("visibility-missing-head");
    let missing_head = GitRepository::discover(missing_head_repository.path())
        .required("discover missing HEAD repository");
    let missing_head_state = repository_visibility_state("feature", "//depot/missing.txt");
    let missing_head_file = file("missing.txt", "//depot/missing.txt");
    assert!(file_visible_for_changelist_from_repository(
        &missing_head_state,
        "feature",
        &missing_head_file,
        &missing_head
    )
    .required("read missing HEAD visibility"));
    drop(missing_head_git);

    let (missing_worktree_repository, missing_worktree_git) =
        committed_test_repository("visibility-missing-worktree");
    commit_file(&missing_worktree_git, "tracked.txt", b"stored\n");
    let worktree = missing_worktree_git
        .workdir()
        .required("test repository has a worktree");
    fs::remove_file(worktree.join("tracked.txt")).required("remove missing worktree file");
    let missing_worktree = GitRepository::discover(missing_worktree_repository.path())
        .required("discover missing worktree repository");
    let missing_worktree_state = repository_visibility_state("feature", "//depot/tracked.txt");
    let missing_worktree_file = file("tracked.txt", "//depot/tracked.txt");
    assert!(file_visible_for_changelist_from_repository(
        &missing_worktree_state,
        "feature",
        &missing_worktree_file,
        &missing_worktree
    )
    .required("read missing worktree visibility"));
}

#[test]
fn file_visible_for_changelist_from_repository_compares_checkout_form_eol_bytes() {
    let (test_repository, repository) = committed_test_repository("visibility-checkout-form");
    commit_file(&repository, "tracked.txt", b"first\nsecond\n");
    commit_file(&repository, ".gitattributes", b"tracked.txt eol=crlf\n");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree");
    fs::write(worktree.join("tracked.txt"), b"first\r\nsecond\r\n")
        .required("write CRLF worktree file");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let state = repository_visibility_state("feature", "//depot/tracked.txt");
    let opened = file("tracked.txt", "//depot/tracked.txt");

    assert!(
        !file_visible_for_changelist_from_repository(&state, "feature", &opened, &discovered)
            .required("compare checkout-form bytes")
    );
}

#[test]
fn file_visible_for_changelist_from_repository_compares_configured_filter_bytes() {
    let prefix = crate::test_filter_fixture::checkout_filter_command_prefix();
    for process in [false, true] {
        let (test_repository, repository) =
            committed_test_repository("visibility-configured-filter");
        let mut config = repository
            .config()
            .required("read config")
            .open_level(git2::ConfigLevel::Local)
            .required("open repository-local config");
        config
            .set_bool("core.autocrlf", false)
            .required("disable automatic EOL conversion");
        config
            .set_str(
                "filter.lfs.process",
                &if process {
                    format!("{prefix} process")
                } else {
                    String::new()
                },
            )
            .required("override ambient process driver");
        config
            .set_str("filter.lfs.clean", &format!("{prefix} clean"))
            .required("configure owned clean driver");
        config
            .set_str("filter.lfs.smudge", &format!("{prefix} smudge"))
            .required("configure owned smudge driver");
        config
            .set_bool("filter.lfs.required", true)
            .required("require owned driver");
        commit_file(&repository, "tracked.txt", b"stored\n");
        commit_file(
            &repository,
            ".gitattributes",
            b"tracked.txt -text filter=lfs\n",
        );
        let worktree = repository.workdir().required("test worktree");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let state = repository_visibility_state("feature", "//depot/tracked.txt");
        let opened = file("tracked.txt", "//depot/tracked.txt");
        for (work, visible) in [
            (b"WORK:stored\n".as_slice(), false),
            (b"WORK:changed\n".as_slice(), true),
        ] {
            fs::write(worktree.join("tracked.txt"), work).required("write filtered worktree");
            let snapshot = || {
                (
                    fs::read(worktree.join("tracked.txt")).required("read worktree"),
                    fs::read(worktree.join(".gitattributes")).required("read attributes"),
                    fs::read(repository.path().join("index")).required("read index"),
                    fs::read(repository.path().join("config")).required("read config"),
                    repository.head().required("read HEAD").target(),
                    serde_json::to_vec(&state).required("read pending state"),
                )
            };
            let before = snapshot();
            assert_eq!(
                discovered
                    .read_head_worktree_form("tracked.txt")
                    .required("smudge HEAD"),
                Some(b"WORK:stored\n".to_vec())
            );
            assert_eq!(
                file_visible_for_changelist_from_repository(
                    &state,
                    "feature",
                    &opened,
                    &discovered
                )
                .required("read configured-filter visibility"),
                visible
            );
            assert_eq!(
                file_has_visible_chunks_for_changelist_from_repository(
                    &state,
                    "feature",
                    &opened,
                    &discovered
                )
                .required("read configured-filter chunk visibility"),
                visible
            );
            assert_eq!(snapshot(), before);
        }
    }
}

#[test]
fn file_visible_for_changelist_from_repository_preserves_optional_unconfigured_filter_bytes() {
    let (test_repository, repository) = committed_test_repository("visibility-optional-filter");
    let mut config = repository
        .config()
        .required("read config")
        .open_level(git2::ConfigLevel::Local)
        .required("open repository-local config");
    config
        .set_bool("core.autocrlf", false)
        .required("disable automatic EOL conversion");
    for key in [
        "filter.lfs.process",
        "filter.lfs.clean",
        "filter.lfs.smudge",
    ] {
        config.set_str(key, "").required("override ambient driver");
    }
    config
        .set_bool("filter.lfs.required", false)
        .required("make unconfigured driver optional");
    commit_file(&repository, "tracked.txt", b"stored\n");
    commit_file(
        &repository,
        ".gitattributes",
        b"tracked.txt -text filter=lfs\n",
    );
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let state = repository_visibility_state("feature", "//depot/tracked.txt");
    let opened = file("tracked.txt", "//depot/tracked.txt");
    let worktree = repository.workdir().required("test worktree");
    for (work, visible) in [
        (b"stored\n".as_slice(), false),
        (b"changed\n".as_slice(), true),
    ] {
        fs::write(worktree.join("tracked.txt"), work).required("write unfiltered worktree");
        let snapshot = || {
            (
                fs::read(worktree.join("tracked.txt")).required("read worktree"),
                fs::read(worktree.join(".gitattributes")).required("read attributes"),
                fs::read(repository.path().join("index")).required("read index"),
                fs::read(repository.path().join("config")).required("read config"),
                repository.head().required("read HEAD").target(),
                serde_json::to_vec(&state).required("read pending state"),
            )
        };
        let before = snapshot();
        assert_eq!(
            discovered
                .read_head_worktree_form("tracked.txt")
                .required("read unfiltered HEAD"),
            Some(b"stored\n".to_vec())
        );
        assert_eq!(
            file_visible_for_changelist_from_repository(&state, "feature", &opened, &discovered)
                .required("read optional-filter visibility"),
            visible
        );
        assert_eq!(
            file_has_visible_chunks_for_changelist_from_repository(
                &state,
                "feature",
                &opened,
                &discovered
            )
            .required("read optional-filter chunk visibility"),
            visible
        );
        assert_eq!(snapshot(), before);
    }
}

#[test]
fn file_visible_for_changelist_from_repository_propagates_required_filter_failures() {
    let prefix = crate::test_filter_fixture::checkout_filter_command_prefix();
    for (command, reason) in [
        (String::new(), "no filter command is configured"),
        (
            format!("{prefix} fail"),
            "exit 23: owned required filter failed",
        ),
    ] {
        let (test_repository, repository) = committed_test_repository("visibility-required-filter");
        let mut config = repository
            .config()
            .required("read config")
            .open_level(git2::ConfigLevel::Local)
            .required("open repository-local config");
        config
            .set_bool("core.autocrlf", false)
            .required("disable automatic EOL conversion");
        for key in ["filter.lfs.process", "filter.lfs.clean"] {
            config.set_str(key, "").required("override ambient driver");
        }
        config
            .set_str("filter.lfs.smudge", &command)
            .required("configure required smudge");
        config
            .set_bool("filter.lfs.required", true)
            .required("require driver");
        commit_file(&repository, "tracked.txt", b"stored\n");
        commit_file(
            &repository,
            ".gitattributes",
            b"tracked.txt -text filter=lfs\n",
        );
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let state = repository_visibility_state("feature", "//depot/tracked.txt");
        let opened = file("tracked.txt", "//depot/tracked.txt");
        let snapshot = || {
            (
                fs::read(test_repository.path().join("tracked.txt")).required("read worktree"),
                fs::read(test_repository.path().join(".gitattributes")).required("read attributes"),
                fs::read(repository.path().join("index")).required("read index"),
                fs::read(repository.path().join("config")).required("read config"),
                repository.head().required("read HEAD").target(),
                serde_json::to_vec(&state).required("read pending state"),
            )
        };
        let before = snapshot();
        for result in [
            file_visible_for_changelist_from_repository(&state, "feature", &opened, &discovered),
            file_has_visible_chunks_for_changelist_from_repository(
                &state,
                "feature",
                &opened,
                &discovered,
            ),
        ] {
            let error = result.required_err("propagate required smudge failure");
            assert!(matches!(
                error,
                GitRepositoryError::CheckoutForm(CheckoutFormError::FilterFailed {
                    filter, operation, reason: actual
                }) if filter == "lfs" && operation == "smudge" && actual == reason
            ));
        }
        assert_eq!(snapshot(), before);
    }
}

#[test]
fn staged_index_reports_normal_and_conflicted_paths_and_refuses_invalid_use() {
    let entries = vec![
        GitIndexEntry {
            path: "src/main.rs".to_owned(),
            oid: git2::Oid::ZERO_SHA1,
            mode: 0o100644,
            stage: 0,
        },
        GitIndexEntry {
            path: "src/conflict.rs".to_owned(),
            oid: git2::Oid::ZERO_SHA1,
            mode: 0o100644,
            stage: 1,
        },
        GitIndexEntry {
            path: "src/conflict.rs".to_owned(),
            oid: git2::Oid::ZERO_SHA1,
            mode: 0o100644,
            stage: 2,
        },
    ];
    let view = staged_index(&entries).required("summarize index");
    assert_eq!(view.staged_paths, vec!["src/main.rs"]);
    assert_eq!(view.conflicted_paths, vec!["src/conflict.rs"]);
    require_staged_index(&entries, r"src\main.rs").required("staged path");
    assert_eq!(
        require_staged_index(&entries, "src/conflict.rs"),
        Err(WorkspaceOpError::ConflictedIndexPath(
            "src/conflict.rs".to_owned()
        ))
    );
    assert_eq!(
        require_staged_index(&entries, "src/missing.rs"),
        Err(WorkspaceOpError::MissingStagedPath(
            "src/missing.rs".to_owned()
        ))
    );
    assert_eq!(
        staged_index(&[GitIndexEntry {
            path: "src/invalid.rs".to_owned(),
            oid: git2::Oid::ZERO_SHA1,
            mode: 0,
            stage: 4,
        }]),
        Err(WorkspaceOpError::InvalidIndexStage {
            path: "src/invalid.rs".to_owned(),
            stage: 4
        })
    );
}

#[test]
fn staged_opened_files_filters_opened_views_by_stage_zero_entries() {
    let mut state = state();
    open_file(
        &mut state,
        "feature",
        file("src/main.rs", "//depot/src/main.rs"),
        "opened",
    )
    .required("open file");
    open_file(
        &mut state,
        "feature",
        file("src/other.rs", "//depot/src/other.rs"),
        "opened",
    )
    .required("open second file");
    let entries = vec![GitIndexEntry {
        path: "src/main.rs".to_owned(),
        oid: git2::Oid::ZERO_SHA1,
        mode: 0o100644,
        stage: 0,
    }];

    let staged =
        staged_opened_files(&state, &entries, Some("feature")).required("list staged files");
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].file.workspace_path, "src/main.rs");
}

#[test]
fn repository_staged_opened_files_includes_staged_modification() {
    let (test_repository, repository) = committed_test_repository("staged-modification");
    commit_file(&repository, "src/main.rs", b"head\n");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree");
    fs::write(worktree.join("src/main.rs"), b"staged\n").required("write staged modification");
    stage_path(&repository, "src/main.rs");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let mut state = state();
    open_file(
        &mut state,
        "feature",
        file("src/main.rs", "//depot/src/main.rs"),
        "opened",
    )
    .required("open staged modification");

    let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
        .required("list staged modification");
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].file.workspace_path, "src/main.rs");
}

#[test]
fn repository_staged_opened_files_includes_staged_add() {
    let (test_repository, repository) = committed_test_repository("staged-add");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree");
    fs::create_dir_all(worktree.join("src")).required("create staged add directory");
    fs::write(worktree.join("src/added.rs"), b"added\n").required("write staged add");
    stage_path(&repository, "src/added.rs");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let mut state = state();
    open_file(
        &mut state,
        "feature",
        file("src/added.rs", "//depot/src/added.rs"),
        "opened",
    )
    .required("open staged add");

    let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
        .required("list staged add");
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].file.workspace_path, "src/added.rs");
}

#[test]
fn repository_staged_opened_files_includes_staged_deletion() {
    let (test_repository, repository) = committed_test_repository("staged-deletion");
    commit_file(&repository, "src/deleted.rs", b"deleted\n");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree");
    fs::remove_file(worktree.join("src/deleted.rs")).required("remove staged deletion");
    remove_from_index(&repository, "src/deleted.rs");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let mut state = state();
    open_file(
        &mut state,
        "feature",
        file("src/deleted.rs", "//depot/src/deleted.rs"),
        "opened",
    )
    .required("open staged deletion");

    let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
        .required("list staged deletion");
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].file.workspace_path, "src/deleted.rs");
}

#[test]
fn repository_staged_opened_files_excludes_unstaged_only_change() {
    let (test_repository, repository) = committed_test_repository("unstaged-only");
    commit_file(&repository, "src/main.rs", b"head\n");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree");
    fs::write(worktree.join("src/main.rs"), b"unstaged\n").required("write unstaged change");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let mut state = state();
    open_file(
        &mut state,
        "feature",
        file("src/main.rs", "//depot/src/main.rs"),
        "opened",
    )
    .required("open unstaged change");

    let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
        .required("list unstaged-only change");
    assert!(staged.is_empty());
}

#[test]
fn repository_staged_opened_files_excludes_unchanged_index_entry() {
    let (test_repository, repository) = committed_test_repository("unchanged-index");
    commit_file(&repository, "src/main.rs", b"head\n");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let mut state = state();
    open_file(
        &mut state,
        "feature",
        file("src/main.rs", "//depot/src/main.rs"),
        "opened",
    )
    .required("open unchanged index entry");

    let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
        .required("list unchanged index entry");
    assert!(staged.is_empty());
}

#[test]
fn repository_staged_opened_files_excludes_conflicted_path() {
    let (test_repository, repository) = committed_test_repository("conflicted-path");
    commit_file(&repository, "src/conflict.rs", b"base\n");
    add_index_conflict(&repository, "src/conflict.rs");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let mut state = state();
    open_file(
        &mut state,
        "feature",
        file("src/conflict.rs", "//depot/src/conflict.rs"),
        "opened",
    )
    .required("open conflicted path");

    let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
        .required("list conflicted path");
    assert!(staged.is_empty());
}

#[test]
fn repository_staged_opened_files_filters_changelist() {
    let (test_repository, repository) = committed_test_repository("changelist-filter");
    commit_file(&repository, "src/main.rs", b"head\n");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree");
    fs::write(worktree.join("src/main.rs"), b"staged\n").required("write changelist filter change");
    stage_path(&repository, "src/main.rs");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let mut state = state();
    open_file(
        &mut state,
        "default",
        file("src/main.rs", "//depot/src/main.rs"),
        "opened",
    )
    .required("open default file");
    open_file(
        &mut state,
        "feature",
        file("src/other.rs", "//depot/src/other.rs"),
        "opened",
    )
    .required("open feature file");

    let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
        .required("filter staged changelist");
    assert!(staged.is_empty());
    let staged = staged_opened_files_from_repository(&state, &discovered, Some("default"))
        .required("filter default changelist");
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].changelist, "default");
}

#[test]
fn repository_staged_opened_files_normalizes_absolute_workspace_path() {
    let (test_repository, repository) = committed_test_repository("absolute-path");
    commit_file(&repository, "src/main.rs", b"head\n");
    let worktree = repository
        .workdir()
        .required("test repository has a worktree");
    fs::write(worktree.join("src/main.rs"), b"staged\n").required("write absolute-path change");
    stage_path(&repository, "src/main.rs");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let absolute_path = worktree.join("src/main.rs").to_string_lossy().into_owned();
    let mut state = state();
    open_file(
        &mut state,
        "feature",
        file(&absolute_path, "//depot/src/main.rs"),
        "opened",
    )
    .required("open absolute-path file");

    let staged = staged_opened_files_from_repository(&state, &discovered, Some("feature"))
        .required("list absolute-path file");
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].file.workspace_path, absolute_path);
}

#[test]
fn changelist_creation_refuses_invalid_names() {
    let mut state = state();
    assert_eq!(
        create_changelist(&mut state, "feature/fix", "bad", "now"),
        Err(WorkspaceOpError::Changelist(ChangelistError::InvalidName(
            ChangelistNameError::PathLike
        )))
    );
}

#[test]
fn assign_chunks_batches_many_chunks_in_single_pass_preserving_membership() {
    let mut state = state();
    open_file(
        &mut state,
        DEFAULT_CHANGELIST,
        file("src/big.rs", "//depot/src/big.rs"),
        "t0",
    )
    .required("open big file");

    let chunk_count = 250usize;
    let mut head = Vec::new();
    let mut work = Vec::new();
    for index in 0..chunk_count {
        head.extend_from_slice(format!("keep-{index:04}\nold-{index:04}\n").as_bytes());
        work.extend_from_slice(format!("keep-{index:04}\nnew-{index:04}\n").as_bytes());
    }

    let assigned = assign_chunks(
        &mut state,
        "//depot/src/big.rs",
        &head,
        &work,
        "feature",
        DEFAULT_CHANGELIST,
        "t1",
    )
    .required("assign all chunks");
    assert_eq!(assigned, chunk_count);

    let ownership = state
        .chunk_ownership
        .as_ref()
        .and_then(|map| map.get("//depot/src/big.rs"))
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let views = crate::chunks::chunk_views(&head, &work, ownership, DEFAULT_CHANGELIST);
    assert_eq!(views.len(), chunk_count);
    assert!(views.iter().all(|view| view.cl == "feature"));
    assert!(state
        .changelists
        .get("feature")
        .required("feature cl")
        .files
        .iter()
        .any(|entry| entry.depot_path == "//depot/src/big.rs" && entry.auto == Some(false)));
    assert_eq!(
        state
            .changelists
            .get("feature")
            .required("feature cl")
            .updated_at,
        "t1"
    );
}
