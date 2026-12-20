use std::fs;
use std::path::Path;

use git2::{Repository, Signature};
use serde_json::json;
use uuid::Uuid;

use soda_rs::review_app::ReviewApp;
use soda_rs::review_providers::ReviewDiffOptions;
use soda_rs::review_source::{ResolvedReviewSource, ReviewActiveSource, ReviewSourceKind};
use soda_rs::sidecar::OpenedFile;
use soda_rs::workspace_paths::WorkspacePaths;
use soda_rs::workspace_store::WorkspaceStore;

fn fixture() -> (
    std::path::PathBuf,
    WorkspaceStore,
    soda_rs::review_providers::ReviewProviderOptions,
) {
    let root = std::env::temp_dir().join(format!("soda-review-app-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create review fixture");
    let repository = Repository::init(&root).expect("initialize Git");
    let mut config = repository.config().expect("read fixture Git config");
    config
        .set_str("user.name", "Review Test")
        .expect("set fixture author name");
    config
        .set_str("user.email", "review@example.invalid")
        .expect("set fixture author email");
    for file in ["first.txt", "second.txt"] {
        fs::write(root.join(file), "before\n").expect("write tracked fixture");
    }
    let mut index = repository.index().expect("read index");
    for file in ["first.txt", "second.txt"] {
        index.add_path(Path::new(file)).expect("stage fixture");
    }
    index.write().expect("persist index");
    let tree = repository
        .find_tree(index.write_tree().expect("write tree"))
        .expect("read tree");
    let signature = Signature::now("Review Test", "review@example.invalid").expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "before", &tree, &[])
        .expect("commit fixture");
    let have_rev = tree
        .get_path(Path::new("first.txt"))
        .expect("read fixture file blob")
        .id()
        .to_string();
    soda_rs::workspace_init::initialize(&root, "2026-09-30T00:00:00.000Z")
        .expect("initialize Soda");
    let status = soda_rs::status::run(&["--summary".to_owned()], &root)
        .expect("read review workspace status");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("review worktree name");
    let options =
        soda_rs::review_providers::ReviewProviderOptions::for_repository(&root, &root, worktree);
    let store = WorkspaceStore::new(
        WorkspacePaths::new(&options.workspace_dir),
        &options.wt_name,
    );
    for file in ["first.txt", "second.txt"] {
        fs::write(root.join(file), "after\n").expect("change worktree");
        store
            .open_file(
                "default",
                OpenedFile {
                    workspace_path: file.to_owned(),
                    depot_path: format!("//depot/{file}"),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: have_rev.clone(),
                    opened_at: "2026-09-30T00:00:00.000Z".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "2026-09-30T00:00:00.000Z",
            )
            .expect("open reviewed file");
    }
    (root, store, options)
}

#[test]
fn review_assigns_two_files_in_one_source_bound_mutation() {
    let (root, store, options) = fixture();
    let app = ReviewApp::new(options, ReviewActiveSource::WorkingTree);
    let records = app
        .dispatch(
            &json!({"action": "assign", "cl": "reviewed", "files": ["first.txt", "second.txt"]}),
        )
        .expect("assign reviewed files");
    let state = store.read("now").expect("read assigned state");
    assert_eq!(state.changelists["reviewed"].files.len(), 2);
    assert!(records
        .iter()
        .any(|record| { record["kind"] == "file" && record["path"] == "first.txt" }));
    fs::remove_dir_all(root).expect("remove review fixture");
}

#[test]
fn review_refuses_read_only_and_stale_sources_before_mutation() {
    let (root, store, options) = fixture();
    let before = fs::read(store.pending_path()).expect("read pending bytes");
    let action = json!({"action": "assign", "cl": "reviewed", "files": ["first.txt"]});
    for source in [
        ReviewActiveSource::Commit("abc123".to_owned()),
        ReviewActiveSource::PendingChangelist("vanished".to_owned()),
    ] {
        let error = ReviewApp::new(options.clone(), source)
            .dispatch(&action)
            .expect_err("source has no mutation authority");
        assert!(error.contains("read-only") || error.contains("stale"));
        assert_eq!(
            fs::read(store.pending_path()).expect("read pending after refusal"),
            before
        );
    }
    fs::remove_dir_all(root).expect("remove review fixture");
}

#[test]
fn pending_source_cannot_assign_a_file_from_another_changelist() {
    let (root, store, mut options) = fixture();
    store
        .assign_files(&["first.txt".to_owned()], "reviewed", "assigned")
        .expect("create selected changelist");
    options.active_diff_options = ReviewDiffOptions {
        c: Some("reviewed".to_owned()),
        stream: None,
    };
    let before = fs::read(store.pending_path()).expect("read pending before refusal");
    let error = ReviewApp::new(
        options,
        ReviewActiveSource::PendingChangelist("reviewed".to_owned()),
    )
    .dispatch(&json!({"action": "assign", "cl": "other", "files": ["second.txt"]}))
    .expect_err("selected changelist may not mutate another source's file");
    assert!(error.contains("source changelist"));
    assert_eq!(
        fs::read(store.pending_path()).expect("read pending after refusal"),
        before
    );
    fs::remove_dir_all(root).expect("remove review fixture");
}

#[test]
fn pending_source_assigns_only_its_own_file_chunk() {
    let (root, store, mut options) = fixture();
    store
        .assign_files(&["first.txt".to_owned()], "reviewed", "assigned")
        .expect("create selected changelist");
    options.active_diff_options = ReviewDiffOptions {
        c: Some("reviewed".to_owned()),
        stream: None,
    };
    let app = ReviewApp::new(
        options,
        ReviewActiveSource::PendingChangelist("reviewed".to_owned()),
    );
    let before = fs::read(store.pending_path()).expect("read pending before refusal");
    let error = app
        .dispatch(&json!({"action": "chunk", "cl": "other", "file": "second.txt", "line": 1}))
        .expect_err("selected source cannot move another file's chunk");
    assert!(error.contains("source changelist"));
    assert_eq!(
        fs::read(store.pending_path()).expect("read pending after refusal"),
        before
    );
    app.dispatch(&json!({"action": "chunk", "cl": "other", "file": "first.txt", "line": 1}))
        .expect("assign selected source chunk");
    let state = store.read("now").expect("read chunk assignment");
    assert_eq!(
        state.chunk_ownership.as_ref().unwrap()["//depot/first.txt"][0].cl,
        "other"
    );
    let before = fs::read(store.pending_path()).expect("read pending with chunk in other");
    let error = app
        .dispatch(&json!({"action": "chunk", "cl": "third", "file": "first.txt", "line": 1}))
        .expect_err("source cannot move a chunk already owned by another changelist");
    assert!(error.contains("source changelist"));
    assert_eq!(
        fs::read(store.pending_path()).expect("read pending after chunk refusal"),
        before
    );
    fs::remove_dir_all(root).expect("remove review fixture");
}

#[test]
fn moving_the_last_file_from_a_selected_source_reports_applied_mutation() {
    let (root, store, mut options) = fixture();
    store
        .assign_files(&["first.txt".to_owned()], "reviewed", "assigned")
        .expect("create selected changelist");
    options.active_diff_options = ReviewDiffOptions {
        c: Some("reviewed".to_owned()),
        stream: None,
    };
    options.resolved_source = Some(ResolvedReviewSource {
        kind: ReviewSourceKind::Changelist,
        id: "reviewed".to_owned(),
        stream: None,
        c: Some("reviewed".to_owned()),
        dpk_path: None,
    });
    options.committed_preview_mode = true;
    let records = ReviewApp::new(
        options,
        ReviewActiveSource::PendingChangelist("reviewed".to_owned()),
    )
    .dispatch(&json!({"action": "assign", "cl": "default", "files": ["first.txt"]}))
    .expect("successful assignment must not report a refresh failure");
    assert!(records.iter().any(|record| record["kind"] == "meta"));
    let state = store.read("now").expect("read assigned state");
    assert!(state.changelists["default"]
        .files
        .iter()
        .any(|file| file.workspace_path == "first.txt"));
    fs::remove_dir_all(root).expect("remove review fixture");
}

#[test]
fn review_reverts_selected_files_through_native_workspace_protection() {
    let (root, _store, options) = fixture();
    let records = ReviewApp::new(options, ReviewActiveSource::WorkingTree)
        .dispatch(&json!({"action": "revert", "files": ["first.txt", "second.txt"]}))
        .expect("revert reviewed files");
    assert_eq!(
        fs::read(root.join("first.txt")).expect("read restored first file"),
        b"before\n"
    );
    assert_eq!(
        fs::read(root.join("second.txt")).expect("read restored second file"),
        b"before\n"
    );
    assert!(records.iter().any(|record| record["kind"] == "meta"));
    fs::remove_dir_all(root).expect("remove review fixture");
}

#[test]
fn review_reverts_an_entire_named_changelist() {
    let (root, store, options) = fixture();
    store
        .assign_files(
            &["first.txt".to_owned(), "second.txt".to_owned()],
            "reviewed",
            "assigned",
        )
        .expect("create reviewed changelist");
    let records = ReviewApp::new(options, ReviewActiveSource::WorkingTree)
        .dispatch(&json!({"action": "revertCl", "cl": "reviewed"}))
        .expect("revert reviewed changelist");
    assert_eq!(
        fs::read(root.join("first.txt")).expect("read restored first file"),
        b"before\n"
    );
    assert_eq!(
        fs::read(root.join("second.txt")).expect("read restored second file"),
        b"before\n"
    );
    assert!(records.iter().any(|record| record["kind"] == "meta"));
    fs::remove_dir_all(root).expect("remove review fixture");
}

#[test]
fn review_submits_the_selected_changelist_through_native_commit() {
    let (root, store, options) = fixture();
    store
        .assign_files(&["first.txt".to_owned()], "reviewed", "assigned")
        .expect("create reviewed changelist");
    ReviewApp::new(options, ReviewActiveSource::WorkingTree)
        .dispatch(&json!({"action": "submitCl", "cl": "reviewed"}))
        .expect("submit reviewed changelist");
    let repository = Repository::open(&root).expect("read submitted repository");
    let head = repository
        .head()
        .expect("read submitted HEAD")
        .peel_to_commit()
        .expect("read submitted commit");
    let first = head
        .tree()
        .expect("read submitted tree")
        .get_path(Path::new("first.txt"))
        .expect("find submitted file")
        .id();
    assert_eq!(
        repository
            .find_blob(first)
            .expect("read submitted blob")
            .content(),
        b"after\n"
    );
    // The repository can keep the submitted pack mapped until it is dropped.
    drop(head);
    drop(repository);
    fs::remove_dir_all(root).expect("remove review fixture");
}

#[test]
fn review_assigns_the_changed_line_to_a_named_changelist() {
    let (root, store, options) = fixture();
    ReviewApp::new(options, ReviewActiveSource::WorkingTree)
        .dispatch(&json!({"action": "chunk", "cl": "reviewed", "file": "first.txt", "line": 1}))
        .expect("assign reviewed line");
    let state = store.read("now").expect("read chunk ownership");
    assert!(state
        .chunk_ownership
        .as_ref()
        .expect("persisted chunk ownership")
        .values()
        .flatten()
        .any(|assignment| assignment.cl == "reviewed"));
    fs::remove_dir_all(root).expect("remove review fixture");
}

#[test]
fn review_accepts_a_stored_conflict_side_by_ref_identity() {
    let (root, _store, options) = fixture();
    let conflicts = WorkspacePaths::new(&options.workspace_dir).conflicts_path(&options.wt_name);
    fs::create_dir_all(conflicts.parent().expect("conflicts parent"))
        .expect("create conflicts directory");
    fs::write(
        &conflicts,
        json!({
            "version": 3,
            "conflicts": [{
                "path": "first.txt",
                "cls": ["default"],
                "createdAt": "2026-09-30T00:00:00.000Z",
                "origin": "branch-divergence",
                "base": "YmVmb3JlCg==",
                "ours": "cmVzb2x2ZWQK",
                "theirs": "aW5jb21pbmcK",
                "baseMode": "100644",
                "oursMode": "100644",
                "theirsMode": "100644",
                "currentRef": {
                    "ref": "refs/heads/main",
                    "name": "main",
                    "kind": "stream",
                    "location": "local",
                    "current": true,
                    "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "otherRef": {
                    "ref": "refs/heads/topic",
                    "name": "topic",
                    "kind": "stream",
                    "location": "local",
                    "current": false,
                    "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                }
            }]
        })
        .to_string(),
    )
    .expect("write carried conflict");
    let records = ReviewApp::new(options, ReviewActiveSource::WorkingTree)
        .dispatch(&json!({
            "action": "resolveTakeRef",
            "path": "first.txt",
            "ref": "refs/heads/main"
        }))
        .expect("accept stored side");
    assert_eq!(
        fs::read(root.join("first.txt")).expect("read selected side"),
        b"resolved\n"
    );
    assert!(records
        .iter()
        .any(|record| record["kind"] == "file" && record["path"] == "first.txt"));
    fs::remove_dir_all(root).expect("remove review fixture");
}

#[test]
fn review_resolves_a_canonical_chunk_by_content_identity() {
    let (root, _store, options) = fixture();
    let conflicts = WorkspacePaths::new(&options.workspace_dir).conflicts_path(&options.wt_name);
    fs::create_dir_all(conflicts.parent().expect("conflicts parent"))
        .expect("create conflicts directory");
    fs::write(
        &conflicts,
        json!({
            "version": 3,
            "conflicts": [{
                "path": "first.txt",
                "cls": ["default"],
                "createdAt": "2026-09-30T00:00:00.000Z",
                "origin": "branch-divergence",
                "base": "YmVmb3JlCg==",
                "ours": "cmVzb2x2ZWQK",
                "theirs": "aW5jb21pbmcK",
                "baseMode": "100644",
                "oursMode": "100644",
                "theirsMode": "100644",
                "currentRef": {
                    "ref": "refs/heads/main",
                    "name": "main",
                    "kind": "stream",
                    "location": "local",
                    "current": true,
                    "commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "otherRef": {
                    "ref": "refs/heads/topic",
                    "name": "topic",
                    "kind": "stream",
                    "location": "local",
                    "current": false,
                    "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                }
            }]
        })
        .to_string(),
    )
    .expect("write canonical conflict");
    let chunk = soda_rs::conflicts::conflict_chunk_id(
        Some(b"before\n"),
        Some(b"resolved\n"),
        Some(b"incoming\n"),
    );
    let app = ReviewApp::new(options, ReviewActiveSource::WorkingTree);
    let before = fs::read(&conflicts).expect("read canonical store");
    let error = app
        .dispatch(&json!({
            "action": "resolveTakeChunk",
            "path": "first.txt",
            "chunk": "incorrect",
            "ref": "refs/heads/main"
        }))
        .expect_err("unknown content identity must not resolve");
    assert!(error.contains("no conflict chunk"));
    assert_eq!(fs::read(&conflicts).expect("read rejected store"), before);
    let records = app
        .dispatch(&json!({
            "action": "resolveTakeChunk",
            "path": "first.txt",
            "chunk": chunk,
            "ref": "refs/heads/main"
        }))
        .expect("accept selected chunk");
    assert_eq!(
        fs::read(root.join("first.txt")).expect("read resolved chunk"),
        b"resolved\n"
    );
    assert!(records
        .iter()
        .any(|record| record["kind"] == "file" && record["path"] == "first.txt"));
    fs::remove_dir_all(root).expect("remove review fixture");
}
