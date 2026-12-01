use super::*;
use crate::conflicts::{self, CarriedConflict};

trait TestValue {
    type Output;

    fn test_value(self, context: &str) -> Self::Output;
}

impl<T, E: std::fmt::Debug> TestValue for Result<T, E> {
    type Output = T;

    fn test_value(self, context: &str) -> Self::Output {
        match self {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error:?}"),
        }
    }
}

impl<T> TestValue for Option<T> {
    type Output = T;

    fn test_value(self, context: &str) -> Self::Output {
        match self {
            Some(value) => value,
            None => panic!("{context}"),
        }
    }
}

struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn conflict_marker_scan_requires_marker_lines() {
    assert!(!conflicts::contains_conflict_marker(
        b"let marker = b\"<<<<<<< current\\n\";\n"
    ));
    assert!(!conflicts::contains_conflict_marker(
        b"marker.extend_from_slice(b\">>>>>>> incoming\\n\");\n"
    ));
    assert!(conflicts::contains_conflict_marker(
        b"<<<<<<< current\nline\n=======\nother\n>>>>>>> incoming\n"
    ));
}

#[test]
fn chunk_cli_request_names_a_chunk_and_ref_identity() {
    let args = ["tracked.txt", "-c", "chunk-id", "-a", "refs/heads/main"].map(str::to_owned);
    let request = parse_request(&args).test_value("valid chunk request");
    assert_eq!(request.file, "tracked.txt");
    match request.choice {
        Choice::Chunk { id, reference } => {
            assert_eq!(id, "chunk-id");
            assert_eq!(reference, "refs/heads/main");
        }
        _ => panic!("expected chunk choice"),
    }
    for args in [
        ["tracked.txt", "-c", "chunk-id", "-u"],
        ["tracked.txt", "-u", "-c", "chunk-id"],
    ] {
        let args = args.map(str::to_owned);
        let request = parse_request(&args).test_value("role flag and chunk are valid");
        assert!(matches!(
            request.choice,
            Choice::Chunk { id, reference } if id == "chunk-id" && reference == "current"
        ));
    }
}

#[test]
fn chunk_resolution_guards_invalid_requests_and_persists_partial_then_final() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .test_value("system clock is after the Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("soda-review-chunk-resolution-{unique}"));
    let _cleanup = TempRoot(root.clone());
    let paths = WorkspacePaths::from_repo_root(&root);
    let conflict_path = paths.conflicts_path("main");
    fs::create_dir_all(
        conflict_path
            .parent()
            .test_value("conflict store has a parent directory"),
    )
    .test_value("create conflict store directory");
    let conflict = CarriedConflict {
        path: "tracked.txt".to_owned(),
        current_ref: Some(conflicts::SideRef {
            r#ref: "refs/heads/main".to_owned(),
            name: "main".to_owned(),
            kind: "branch".to_owned(),
            location: "local".to_owned(),
            current: true,
            commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            extra: std::collections::BTreeMap::new(),
        }),
        other_ref: Some(conflicts::SideRef {
            r#ref: "refs/heads/topic".to_owned(),
            name: "topic".to_owned(),
            kind: "branch".to_owned(),
            location: "local".to_owned(),
            current: false,
            commit: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
            extra: std::collections::BTreeMap::new(),
        }),
        cls: vec!["default".to_owned()],
        base: Some(conflicts::encode_base64(b"top\nORIG\nmid\nORIG2\nbot\n")),
        ours: Some(conflicts::encode_base64(b"top\nAAA\nmid\nXXX\nbot\n")),
        theirs: Some(conflicts::encode_base64(b"top\nBBB\nmid\nYYY\nbot\n")),
        base_mode: Some("100644".to_owned()),
        ours_mode: Some("100644".to_owned()),
        theirs_mode: Some("100644".to_owned()),
        materialized: None,
        view_flushed: None,
        created_at: "2026-09-29T00:00:00.000Z".to_owned(),
        origin: Some("carry".to_owned()),
        triple_hash: Some("test-triple".to_owned()),
        decisions: None,
        extra: std::collections::BTreeMap::new(),
    };
    conflicts::write_conflict_store(&conflict_path, vec![conflict])
        .test_value("write conflict store fixture");
    let file = root.join("tracked.txt");
    fs::write(&file, b"original view\n").test_value("write original worktree view");
    let original_record = fs::read(&conflict_path).test_value("read original conflict store");
    let first = "2aa5a044316fef5200fea83f8712c2fd358fef2d";
    let second = "60b29b5dd7f80b16c4211c8ea70fddfaa575d105";
    fs::write(
        paths.carry_journal_path("main"),
        serde_json::to_vec(&json!({"version": 1, "files": []}))
            .test_value("serialize incomplete carry journal fixture"),
    )
    .test_value("write incomplete carry journal fixture");
    let blocked = resolve_carried_chunk_locked(
        &paths,
        "main",
        &root,
        "tracked.txt",
        first,
        "refs/heads/main",
    )
    .expect_err("incomplete carry must block resolution");
    assert!(blocked.to_string().contains("carry journal"));
    assert_eq!(
        fs::read(&conflict_path).test_value("read unchanged conflict store"),
        original_record
    );
    assert_eq!(
        fs::read(&file).test_value("read unchanged worktree view"),
        b"original view\n"
    );
    fs::remove_file(paths.carry_journal_path("main"))
        .test_value("remove incomplete carry journal fixture");
    assert!(resolve_carried_chunk_locked(
        &paths,
        "main",
        &root,
        "tracked.txt",
        "missing",
        "refs/heads/main"
    )
    .is_err());
    assert!(
        resolve_carried_chunk_locked(&paths, "main", &root, "tracked.txt", first, "not-a-ref")
            .is_err()
    );
    assert_eq!(
        fs::read(&conflict_path).test_value("read unchanged conflict store"),
        original_record
    );
    assert_eq!(
        fs::read(&file).test_value("read unchanged worktree view"),
        b"original view\n"
    );

    fs::remove_file(&file).test_value("remove worktree view fixture");
    fs::create_dir(&file).test_value("create blocking directory fixture");
    let failure = resolve_carried_chunk_locked(
        &paths,
        "main",
        &root,
        "tracked.txt",
        first,
        "refs/heads/main",
    )
    .expect_err("directory must block marker materialization");
    assert!(failure.to_string().contains("merge path is a directory"));
    let (unflushed, _) =
        conflicts::read_conflict_store(&conflict_path).test_value("read unflushed conflict store");
    assert_eq!(unflushed.conflicts[0].view_flushed, Some(false));
    assert_eq!(
        unflushed.conflicts[0]
            .decisions
            .as_ref()
            .test_value("partial chunk decision exists")
            .len(),
        1
    );
    fs::remove_dir(&file).test_value("remove blocking directory fixture");

    let partial_result = resolve_carried_chunk_locked(
        &paths,
        "main",
        &root,
        "tracked.txt",
        first,
        "refs/heads/main",
    )
    .test_value("resolve first conflict chunk");
    assert_eq!(
        partial_result,
        json!([{
            "status": "resolved",
            "path": "tracked.txt",
            "chunk": first,
            "accepted": "refs/heads/main"
        }])
    );
    assert_eq!(
        fs::read(&file).test_value("read partially resolved worktree"),
        b"top\nAAA\nmid\n<<<<<<< refs/heads/main\nXXX\n=======\nYYY\n>>>>>>> refs/heads/topic\nbot\n"
    );
    let (partial, _) = conflicts::read_conflict_store(&conflict_path)
        .test_value("read partially resolved conflict store");
    assert_eq!(partial.conflicts[0].view_flushed, Some(true));
    assert_eq!(
        partial.conflicts[0].materialized.as_deref(),
        Some(
            conflicts::encode_base64(
                &fs::read(&file).test_value("read materialized conflict view"),
            )
            .as_str()
        )
    );
    assert_eq!(
        partial.conflicts[0]
            .decisions
            .as_ref()
            .test_value("partial chunk decision exists")
            .len(),
        1
    );

    let final_result = resolve_carried_chunk_locked(
        &paths,
        "main",
        &root,
        "tracked.txt",
        second,
        "refs/heads/topic",
    )
    .test_value("resolve final conflict chunk");
    assert_eq!(
        final_result,
        json!([{
            "status": "resolved",
            "path": "tracked.txt",
            "chunk": second,
            "accepted": "refs/heads/topic"
        }])
    );
    assert_eq!(
        fs::read(&file).test_value("read fully resolved worktree"),
        b"top\nAAA\nmid\nYYY\nbot\n"
    );
    assert!(conflicts::read_conflict_store(&conflict_path)
        .test_value("read resolved conflict store")
        .0
        .conflicts
        .is_empty());
    let cache = resolution_cache::read_workspace_resolution_cache(&paths)
        .test_value("read workspace resolution cache");
    assert!(cache.entries.contains_key("file:test-triple"));
    assert!(cache.entries.contains_key(&format!("chunk:{first}")));
    assert!(cache.entries.contains_key(&format!("chunk:{second}")));
}

#[test]
fn whole_file_carried_resolution_heals_before_accepting_worktree() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .test_value("system clock is after the Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("soda-review-whole-resolution-{unique}"));
    let _cleanup = TempRoot(root.clone());
    fs::create_dir_all(&root).test_value("create repository fixture directory");
    git2::Repository::init(&root).test_value("initialize repository fixture");
    let repository = GitRepository::discover(&root).test_value("discover repository fixture");
    let paths = WorkspacePaths::from_repo_root(&root);
    let conflict_path = paths.conflicts_path("main");
    fs::create_dir_all(
        conflict_path
            .parent()
            .test_value("conflict store has a parent directory"),
    )
    .test_value("create conflict store directory");
    let markers = b"<<<<<<< main\nours\n=======\ntheirs\n>>>>>>> topic\n";
    let record = CarriedConflict {
        path: "tracked.txt".to_owned(),
        current_ref: Some(conflicts::SideRef {
            r#ref: "refs/heads/main".to_owned(),
            name: "main".to_owned(),
            kind: "branch".to_owned(),
            location: "local".to_owned(),
            current: true,
            commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            extra: std::collections::BTreeMap::new(),
        }),
        other_ref: Some(conflicts::SideRef {
            r#ref: "refs/heads/topic".to_owned(),
            name: "topic".to_owned(),
            kind: "branch".to_owned(),
            location: "local".to_owned(),
            current: false,
            commit: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
            extra: std::collections::BTreeMap::new(),
        }),
        cls: vec!["default".to_owned()],
        base: Some(conflicts::encode_base64(b"base\n")),
        ours: Some(conflicts::encode_base64(b"ours\n")),
        theirs: Some(conflicts::encode_base64(b"theirs\n")),
        base_mode: Some("100644".to_owned()),
        ours_mode: Some("100644".to_owned()),
        theirs_mode: Some("100644".to_owned()),
        materialized: Some(conflicts::encode_base64(markers)),
        view_flushed: Some(false),
        created_at: "2026-09-29T00:00:00.000Z".to_owned(),
        origin: Some("carry".to_owned()),
        triple_hash: Some("whole-test".to_owned()),
        decisions: None,
        extra: std::collections::BTreeMap::new(),
    };
    conflicts::write_conflict_store(&conflict_path, vec![record])
        .test_value("write conflict store fixture");
    fs::write(root.join("tracked.txt"), b"base\n").test_value("write base worktree fixture");
    let worktree_request = ResolveRequest {
        file: "tracked.txt".to_owned(),
        choice: Choice::Worktree,
    };
    let (store, existed) =
        conflicts::read_conflict_store(&conflict_path).test_value("read conflict store fixture");
    let failed = resolve_locked(
        ResolveExecution {
            repository: &repository,
            repo_root: &root,
            request: &worktree_request,
            relative: "tracked.txt",
            conflict_path: Some(&conflict_path),
            cache_paths: Some(&paths),
            worktree: Some("main"),
        },
        store,
        existed,
    )
    .err()
    .test_value("healed markers must prevent accepting stale base bytes");
    assert!(failed.to_string().contains("conflict markers remain"));
    assert_eq!(
        fs::read(root.join("tracked.txt")).test_value("read healed worktree"),
        markers
    );
    let (healed, _) =
        conflicts::read_conflict_store(&conflict_path).test_value("read healed conflict store");
    assert_eq!(healed.conflicts[0].view_flushed, Some(true));

    let ref_request = ResolveRequest {
        file: "tracked.txt".to_owned(),
        choice: Choice::Reference("refs/heads/topic".to_owned()),
    };
    let result = resolve_locked(
        ResolveExecution {
            repository: &repository,
            repo_root: &root,
            request: &ref_request,
            relative: "tracked.txt",
            conflict_path: Some(&conflict_path),
            cache_paths: Some(&paths),
            worktree: Some("main"),
        },
        healed,
        true,
    )
    .test_value("whole-file ref resolution without index stages");
    assert_eq!(
        result,
        json!([{
            "status": "resolved",
            "path": "tracked.txt"
        }])
    );
    assert_eq!(
        fs::read(root.join("tracked.txt")).test_value("read resolved worktree"),
        b"theirs\n"
    );
    assert!(conflicts::read_conflict_store(&conflict_path)
        .test_value("read resolved conflict store")
        .0
        .conflicts
        .is_empty());
}

fn legacy_record(path: &str) -> Value {
    json!({
        "path": path,
        "currentRef": "refs/heads/main",
        "otherRef": "refs/heads/topic",
        "base": "YmFzZQo=",
        "ours": "b3Vycwo=",
        "theirs": "dGhlaXJzCg==",
        "baseMode": 33188,
        "oursMode": 33188,
        "theirsMode": 33188,
        "tripleHash": "legacy-decimal-triple",
        "futureRecordField": {"retained": true}
    })
}

#[test]
fn resolve_rejects_legacy_conflict_store_with_doctor_hint_without_mutating() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .test_value("system clock is after the Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("soda-legacy-reject-{unique}"));
    let _cleanup = TempRoot(root.clone());
    fs::create_dir_all(&root).test_value("create repository fixture directory");
    git2::Repository::init(&root).test_value("initialize repository fixture");
    crate::workspace_init::initialize_workspace(&root, "2026-09-29T00:00:00.000Z")
        .test_value("init workspace");
    let paths = WorkspacePaths::from_repo_root(&root);
    let conflict_path = paths.conflicts_path("main");
    let input = json!({
        "version": 3,
        "conflicts": [legacy_record("tracked.txt")]
    });
    let raw_bytes = serde_json::to_vec(&input).test_value("serialize conflict store fixture");
    fs::write(&conflict_path, &raw_bytes).test_value("write conflict store fixture");
    let file = root.join("tracked.txt");
    fs::write(&file, b"before\n").test_value("write worktree fixture");

    let error = run(&["tracked.txt".to_owned(), "-i".to_owned()], &root)
        .err()
        .test_value("normal resolve must reject legacy conflict store");

    assert!(
        error.to_string().contains("sd doctor fix"),
        "unexpected error: {error}"
    );
    assert_eq!(
        fs::read(&conflict_path).test_value("read unchanged conflict store"),
        raw_bytes
    );
    assert_eq!(
        fs::read(&file).test_value("read unchanged worktree"),
        b"before\n"
    );
}

fn staged_apply_fixture(
    name: &str,
) -> (
    PathBuf,
    TempRoot,
    GitRepository,
    WorkspacePaths,
    CarriedConflict,
) {
    use std::collections::BTreeMap;
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .test_value("system clock is after the Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("soda-staged-apply-{name}-{unique}"));
    let cleanup = TempRoot(root.clone());
    fs::create_dir_all(&root).test_value("create staged apply fixture root");
    git2::Repository::init(&root).test_value("init git repo for staged apply fixture");
    let repository = GitRepository::discover(&root).test_value("discover git repo");
    let paths = WorkspacePaths::from_repo_root(&root);
    let conflict_path = paths.conflicts_path("main");
    fs::create_dir_all(
        conflict_path
            .parent()
            .test_value("conflict path has parent"),
    )
    .test_value("create conflict store parent");
    let conflict = CarriedConflict {
        path: "tracked.txt".to_owned(),
        current_ref: Some(conflicts::SideRef {
            r#ref: "refs/heads/main".to_owned(),
            name: "main".to_owned(),
            kind: "branch".to_owned(),
            location: "local".to_owned(),
            current: true,
            commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            extra: BTreeMap::new(),
        }),
        other_ref: Some(conflicts::SideRef {
            r#ref: "refs/heads/topic".to_owned(),
            name: "topic".to_owned(),
            kind: "branch".to_owned(),
            location: "local".to_owned(),
            current: false,
            commit: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
            extra: BTreeMap::new(),
        }),
        cls: vec!["default".to_owned()],
        base: Some(conflicts::encode_base64(b"top\nORIG\nmid\nORIG2\nbot\n")),
        ours: Some(conflicts::encode_base64(b"top\nAAA\nmid\nXXX\nbot\n")),
        theirs: Some(conflicts::encode_base64(b"top\nBBB\nmid\nYYY\nbot\n")),
        base_mode: Some("100644".to_owned()),
        ours_mode: Some("100644".to_owned()),
        theirs_mode: Some("100644".to_owned()),
        materialized: None,
        view_flushed: None,
        created_at: "2026-09-29T00:00:00.000Z".to_owned(),
        origin: Some("carry".to_owned()),
        triple_hash: Some("staged-triple-hash".to_owned()),
        decisions: None,
        extra: BTreeMap::new(),
    };
    conflicts::write_conflict_store(&conflict_path, vec![conflict.clone()])
        .test_value("write staged apply conflict fixture");
    fs::write(
        root.join("tracked.txt"),
        b"<<<<<<< ours\nAAA\n=======\nBBB\n>>>>>>> theirs\n",
    )
    .test_value("write initial conflicted worktree");
    (root, cleanup, repository, paths, conflict)
}

#[test]
fn staged_apply_succeeds_and_records_cache_only_on_apply() {
    let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("happy");
    let worktree_bytes = fs::read(root.join("tracked.txt")).test_value("read worktree");
    let guard = capture_staged_conflict_guard(&conflict, Some(&worktree_bytes))
        .test_value("capture staged guard");
    assert_eq!(guard.expected_unresolved_chunks.len(), 2);
    // No cache entry exists before Apply.
    assert!(!paths.resolution_cache_path().exists());

    let resolved = b"top\nAAA\nBBB\nmid\nYYY\nbot\n".to_vec();
    let input = StagedResolutionInput {
        file: "tracked.txt".to_owned(),
        guard: guard.clone(),
        resolved_bytes: Some(resolved.clone()),
        resolved_chunks: guard.expected_unresolved_chunks.clone(),
        provenance: "staged-resolve".to_owned(),
    };
    let receipt =
        apply_staged_resolution_locked(&repository, &paths, "main", &root, "tracked.txt", &input)
            .test_value("guarded staged apply should succeed");
    assert_eq!(receipt[0]["status"], "resolved");
    assert_eq!(receipt[0]["accepted"], "staged-resolve");
    assert_eq!(
        fs::read(root.join("tracked.txt")).test_value("read resolved worktree"),
        resolved
    );
    let (store, _) = conflicts::read_conflict_store(&paths.conflicts_path("main"))
        .test_value("read cleared conflict store");
    assert!(store.conflicts.is_empty());
    let cache = resolution_cache::read_workspace_resolution_cache(&paths)
        .test_value("read resolution cache after apply");
    let cached = cache.entries.get("file:staged-triple-hash");
    match cached {
        Some(resolution_cache::ResolutionCacheValue::Whole(entry)) => {
            assert_eq!(entry.provenance, "staged-resolve");
            assert_eq!(
                entry
                    .decoded_resolution("file:staged-triple-hash")
                    .test_value("decode cached bytes"),
                Some(resolved)
            );
        }
        other => panic!("expected whole-file cache entry after accepted Apply, got {other:?}"),
    }
}

#[test]
fn staged_apply_rejects_external_worktree_edit_under_lock() {
    let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("ext-edit");
    let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
    let guard =
        capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");
    // External editor modifies worktree after draft capture.
    fs::write(root.join("tracked.txt"), b"external manual edit\n")
        .test_value("write external edit");
    let input = StagedResolutionInput {
        file: "tracked.txt".to_owned(),
        guard: guard.clone(),
        resolved_bytes: Some(b"top\nAAA\nmid\nXXX\nbot\n".to_vec()),
        resolved_chunks: guard.expected_unresolved_chunks.clone(),
        provenance: "staged-resolve".to_owned(),
    };
    let error =
        apply_staged_resolution_locked(&repository, &paths, "main", &root, "tracked.txt", &input)
            .expect_err("external worktree edit must fail Apply");
    assert!(error.to_string().contains("worktree"));
    assert_eq!(
        fs::read(root.join("tracked.txt")).test_value("read preserved external edit"),
        b"external manual edit\n"
    );
    let (store, _) = conflicts::read_conflict_store(&paths.conflicts_path("main"))
        .test_value("read unchanged conflict store");
    assert_eq!(store.conflicts.len(), 1);
    assert!(!paths.resolution_cache_path().exists());
}

#[test]
fn staged_apply_rejects_concurrent_decision_and_finalization() {
    let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("concurrent");
    let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
    let guard =
        capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");
    let first_chunk = guard.expected_unresolved_chunks[0].clone();

    // Concurrent CLI chunk decision modifies decisions while keeping file present.
    let mut updated = conflict.clone();
    let mut decisions = std::collections::BTreeMap::new();
    decisions.insert(
        first_chunk,
        conflicts::ChunkDecision {
            kind: "take-ref".to_owned(),
            r#ref: "ours".to_owned(),
        },
    );
    updated.decisions = Some(decisions);
    conflicts::write_conflict_store(&paths.conflicts_path("main"), vec![updated])
        .test_value("write concurrent decision");

    let input = StagedResolutionInput {
        file: "tracked.txt".to_owned(),
        guard: guard.clone(),
        resolved_bytes: Some(b"top\nAAA\nmid\nXXX\nbot\n".to_vec()),
        resolved_chunks: guard.expected_unresolved_chunks.clone(),
        provenance: "staged-resolve".to_owned(),
    };
    let decision_err =
        apply_staged_resolution_locked(&repository, &paths, "main", &root, "tracked.txt", &input)
            .expect_err("concurrent chunk decision must reject stale Apply");
    assert!(decision_err.to_string().contains("decisions"));
    assert!(!paths.resolution_cache_path().exists());

    // Concurrent finalization removes the conflict record completely.
    conflicts::write_conflict_store(&paths.conflicts_path("main"), vec![])
        .test_value("clear conflict store concurrently");
    let gone_err =
        apply_staged_resolution_locked(&repository, &paths, "main", &root, "tracked.txt", &input)
            .expect_err("concurrently finalized conflict must reject Apply");
    assert!(gone_err.to_string().contains("finalized"));
    assert_eq!(
        fs::read(root.join("tracked.txt")).test_value("worktree unchanged"),
        original
    );
    assert!(!paths.resolution_cache_path().exists());
}

#[test]
fn staged_apply_rejects_incomplete_chunks_and_markers() {
    let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("incomplete");
    let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
    let guard =
        capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");

    let incomplete = StagedResolutionInput {
        file: "tracked.txt".to_owned(),
        guard: guard.clone(),
        resolved_bytes: Some(b"top\nAAA\nmid\nXXX\nbot\n".to_vec()),
        resolved_chunks: vec![guard.expected_unresolved_chunks[0].clone()],
        provenance: "staged-resolve".to_owned(),
    };
    let incomplete_err = apply_staged_resolution_locked(
        &repository,
        &paths,
        "main",
        &root,
        "tracked.txt",
        &incomplete,
    )
    .expect_err("missing unresolved chunk must reject Apply");
    assert!(incomplete_err.to_string().contains("incomplete"));

    let marked = StagedResolutionInput {
        file: "tracked.txt".to_owned(),
        guard: guard.clone(),
        resolved_bytes: Some(b"<<<<<<< ours\nAAA\n=======\nBBB\n>>>>>>> theirs\n".to_vec()),
        resolved_chunks: guard.expected_unresolved_chunks.clone(),
        provenance: "staged-resolve".to_owned(),
    };
    let marker_err =
        apply_staged_resolution_locked(&repository, &paths, "main", &root, "tracked.txt", &marked)
            .expect_err("conflict markers must reject Apply");
    assert!(marker_err.to_string().contains("conflict markers"));
    assert_eq!(
        fs::read(root.join("tracked.txt")).test_value("worktree unchanged"),
        original
    );
    assert!(!paths.resolution_cache_path().exists());
}

#[test]
fn staged_apply_rolls_back_worktree_and_conflict_store_on_cache_write_failure() {
    let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("cache-rollback");
    let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
    let original_store_bytes =
        fs::read(paths.conflicts_path("main")).test_value("read original conflict store");
    let guard =
        capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");

    // Block resolution-cache.json with a directory so Step C fails after worktree + store writes.
    let cache_path = paths.resolution_cache_path();
    fs::create_dir_all(&cache_path).test_value("create blocking cache directory");

    let input = StagedResolutionInput {
        file: "tracked.txt".to_owned(),
        guard: guard.clone(),
        resolved_bytes: Some(b"top\nAAA\nmid\nXXX\nbot\n".to_vec()),
        resolved_chunks: guard.expected_unresolved_chunks.clone(),
        provenance: "staged-resolve".to_owned(),
    };
    let error =
        apply_staged_resolution_locked(&repository, &paths, "main", &root, "tracked.txt", &input)
            .expect_err("cache write failure must fail Apply and roll back");
    assert!(!error.to_string().is_empty());
    assert_eq!(
        fs::read(root.join("tracked.txt")).test_value("worktree restored after cache failure"),
        original
    );
    let (restored_store, _) = conflicts::read_conflict_store(&paths.conflicts_path("main"))
        .test_value("conflict store restored after cache failure");
    assert_eq!(restored_store.conflicts.len(), 1);
    assert_eq!(restored_store.conflicts[0].path, "tracked.txt");
    assert!(!original_store_bytes.is_empty());
}

#[test]
fn staged_apply_rolls_back_worktree_on_conflict_store_write_failure() {
    let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("store-rollback");
    let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
    let guard =
        capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");
    let input = StagedResolutionInput {
        file: "tracked.txt".to_owned(),
        guard: guard.clone(),
        resolved_bytes: Some(b"top\nAAA\nmid\nXXX\nbot\n".to_vec()),
        resolved_chunks: guard.expected_unresolved_chunks.clone(),
        provenance: "staged-resolve".to_owned(),
    };

    let error = apply_staged_resolution_locked_with_writer(
        &repository,
        &paths,
        "main",
        &root,
        "tracked.txt",
        &input,
        |_path, _store| {
            Err(ResolveError::Failed(
                "injected store write failure".to_owned(),
            ))
        },
    )
    .expect_err("store write failure must fail Apply and roll back worktree");
    assert!(error.to_string().contains("injected store write failure"));
    assert_eq!(
        fs::read(root.join("tracked.txt")).test_value("worktree restored after store failure"),
        original
    );
    let (store, _) = conflicts::read_conflict_store(&paths.conflicts_path("main"))
        .test_value("conflict store preserved after store write failure");
    assert_eq!(store.conflicts.len(), 1);
    assert!(
        !paths.resolution_cache_path().exists(),
        "cache must not be written when conflict store persistence fails"
    );
}

#[test]
fn staged_apply_supports_delete_resolution_and_keeps_sibling_conflicts() {
    let (root, _cleanup, repository, paths, conflict) = staged_apply_fixture("delete-res");
    let original = fs::read(root.join("tracked.txt")).test_value("read worktree");
    let guard =
        capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");
    let conflict_path = paths.conflicts_path("main");
    let mut second = conflict.clone();
    second.path = "other.txt".to_owned();
    conflicts::write_conflict_store(&conflict_path, vec![conflict, second])
        .test_value("write two-conflict store");

    let delete_input = StagedResolutionInput {
        file: "tracked.txt".to_owned(),
        guard: guard.clone(),
        resolved_bytes: None,
        resolved_chunks: guard.expected_unresolved_chunks.clone(),
        provenance: "staged-resolve".to_owned(),
    };
    let receipt = apply_staged_resolution_locked(
        &repository,
        &paths,
        "main",
        &root,
        "tracked.txt",
        &delete_input,
    )
    .test_value("staged delete resolution should succeed");
    assert_eq!(receipt[0]["status"], "resolved");
    assert!(!root.join("tracked.txt").exists());
    let (remaining, _) =
        conflicts::read_conflict_store(&conflict_path).test_value("read remaining conflict store");
    assert_eq!(remaining.conflicts.len(), 1);
    assert_eq!(remaining.conflicts[0].path, "other.txt");
    assert!(!original.is_empty());
}

#[test]
fn run_chunk_rolls_back_worktree_when_resolution_cache_write_fails() {
    use crate::test_support::RequiredErr;
    let (root, _cleanup, _repository, paths, mut conflict) = staged_apply_fixture("chunk-fail");
    fs::remove_dir_all(paths.root()).test_value("reset partial .sd before init");
    crate::workspace_init::initialize(&root, "chunk-fail").test_value("init soda workspace");
    let original = fs::read(root.join("tracked.txt")).test_value("read original worktree");
    let guard =
        capture_staged_conflict_guard(&conflict, Some(&original)).test_value("capture guard");
    let chunk_ids = guard.expected_unresolved_chunks;
    assert!(chunk_ids.len() >= 2, "fixture must have multiple chunks");
    // Decide all chunks except the last one so resolving the last chunk completes the file.
    let mut decisions = std::collections::BTreeMap::new();
    for id in &chunk_ids[..chunk_ids.len() - 1] {
        decisions.insert(
            id.clone(),
            conflicts::ChunkDecision {
                kind: "take-ref".to_owned(),
                r#ref: "ours".to_owned(),
            },
        );
    }
    conflict.decisions = Some(decisions);
    let conflict_path = paths.conflicts_path("main");
    conflicts::write_conflict_store(&conflict_path, vec![conflict])
        .test_value("write pre-decided conflict");
    // Obstruct resolution-cache.json with a directory so cache write fails.
    fs::create_dir_all(paths.resolution_cache_path()).test_value("obstruct cache path");

    let last_chunk = &chunk_ids[chunk_ids.len() - 1];
    let error = run_chunk("tracked.txt", last_chunk, "current", &root)
        .required_err("run_chunk must fail when resolution cache write fails");
    assert!(
        error.to_string().contains("resolution-cache.json"),
        "expected resolution-cache failure, got: {error}"
    );

    assert_eq!(
        fs::read(root.join("tracked.txt")).test_value("read worktree after failed chunk"),
        original,
        "worktree must be rolled back when chunk resolution commit fails"
    );
    let (store, _) =
        conflicts::read_conflict_store(&conflict_path).test_value("read conflict store");
    assert_eq!(
        store.conflicts.len(),
        1,
        "conflict record must remain intact after failed chunk resolution"
    );
}

#[test]
fn resolve_carried_whole_rolls_back_worktree_when_resolution_cache_write_fails() {
    use crate::test_support::RequiredErr;
    let (root, _cleanup, _repository, paths, conflict) = staged_apply_fixture("whole-fail");
    fs::remove_dir_all(paths.root()).test_value("reset partial .sd before init");
    crate::workspace_init::initialize(&root, "whole-fail").test_value("init soda workspace");
    let original = fs::read(root.join("tracked.txt")).test_value("read original worktree");
    let conflict_path = paths.conflicts_path("main");
    conflicts::write_conflict_store(&conflict_path, vec![conflict]).test_value("write conflict");
    // Obstruct resolution-cache.json with a directory so cache write fails.
    fs::create_dir_all(paths.resolution_cache_path()).test_value("obstruct cache path");

    let args = vec!["tracked.txt".to_owned(), "-u".to_owned()];
    let error = run(&args, &root)
        .required_err("carried whole resolve must fail when resolution cache write fails");
    assert!(
        error.to_string().contains("resolution-cache.json"),
        "expected resolution-cache failure, got: {error}"
    );

    assert_eq!(
        fs::read(root.join("tracked.txt")).test_value("read worktree after failed whole"),
        original,
        "worktree must be rolled back when carried whole resolve commit fails"
    );
    let (store, _) =
        conflicts::read_conflict_store(&conflict_path).test_value("read conflict store");
    assert_eq!(
        store.conflicts.len(),
        1,
        "conflict record must remain intact after failed carried whole resolve"
    );
}
