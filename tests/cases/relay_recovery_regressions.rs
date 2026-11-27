use git2::{Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use soda_rs::sidecar::{self, OpenedFile};
use soda_rs::workspace::{default_pending_state, DEFAULT_CHANGELIST};
use soda_rs::workspace_ops;
use soda_rs::workspace_paths::WorkspacePaths;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const TEST_TIMESTAMP: &str = "2026-10-21T00:00:00.000Z";

struct DisposableRepository {
    root: PathBuf,
}

impl DisposableRepository {
    fn with_initial_files(files: &[(&str, &[u8])]) -> Self {
        let root = std::env::temp_dir().join(format!("soda-recovery-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).expect("create disposable repository directory");

        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository =
            Repository::init_opts(&root, &options).expect("initialize disposable git repository");
        let mut config = repository.config().expect("read disposable git config");
        config
            .set_str("user.name", "Soda Regression")
            .expect("set test git user name");
        config
            .set_str("user.email", "soda-regression@example.invalid")
            .expect("set test git user email");

        for (path, contents) in files {
            let path = root.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create initial file parent directory");
            }
            fs::write(path, contents).expect("write initial repository file");
        }

        let mut index = repository.index().expect("open initial git index");
        for (path, _) in files {
            index
                .add_path(Path::new(path))
                .expect("stage initial repository file");
        }
        index.write().expect("write initial git index");
        let tree_id = index.write_tree().expect("write initial git tree");
        let tree = repository
            .find_tree(tree_id)
            .expect("read initial git tree");
        let signature = Signature::now("Soda Regression", "soda-regression@example.invalid")
            .expect("create initial commit signature");
        repository
            .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .expect("create initial repository commit");

        Self { root }
    }

    fn invoke(&self, args: &[&str]) -> soda_rs::CliOutput {
        soda_rs::render_at(&self.root, args.iter().copied())
    }

    fn head(&self) -> git2::Oid {
        Repository::open(&self.root)
            .expect("open disposable repository")
            .head()
            .expect("read repository HEAD")
            .target()
            .expect("read repository HEAD target")
    }

    fn advance_head_for_path(&self, path: &str, contents: &[u8]) {
        let repository = Repository::open(&self.root).expect("open disposable repository");
        let parent = repository
            .head()
            .expect("read repository HEAD")
            .peel_to_commit()
            .expect("read HEAD commit");
        let parent_tree = parent.tree().expect("read HEAD tree");
        let file_mode = parent_tree
            .get_path(Path::new(path))
            .expect("find tracked path in HEAD tree")
            .filemode();
        let blob_id = repository
            .blob(contents)
            .expect("write advanced tracked-file blob");
        let mut tree_builder = repository
            .treebuilder(Some(&parent_tree))
            .expect("build advanced HEAD tree");
        tree_builder
            .insert(path, blob_id, file_mode)
            .expect("insert advanced tracked-file blob");
        let tree_id = tree_builder.write().expect("write advanced HEAD tree");
        let tree = repository
            .find_tree(tree_id)
            .expect("read advanced HEAD tree");
        let signature = Signature::now("Soda Regression", "soda-regression@example.invalid")
            .expect("create advanced commit signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "advance tracked file",
                &tree,
                &[&parent],
            )
            .expect("advance HEAD without changing the worktree");
    }

    fn initialize_soda(&self) {
        let output = self.invoke(&["init"]);
        assert_eq!(
            output.exit_code, 0,
            "Soda workspace initialization failed: {}{}",
            output.stdout, output.stderr
        );
    }

    fn write_pending(&self, entries: &[(&str, &str, &str)]) {
        let mut pending = default_pending_state(TEST_TIMESTAMP.to_owned());
        for (changelist, path, action) in entries {
            if *changelist != DEFAULT_CHANGELIST && !pending.changelists.contains_key(*changelist) {
                workspace_ops::create_changelist(
                    &mut pending,
                    changelist,
                    changelist,
                    TEST_TIMESTAMP,
                )
                .expect("create test changelist");
            }
            pending
                .changelists
                .get_mut(*changelist)
                .expect("find test changelist")
                .files
                .push(OpenedFile {
                    workspace_path: (*path).to_owned(),
                    depot_path: format!("//depot/{path}"),
                    action: (*action).to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: if *action == "add" {
                        "0".to_owned()
                    } else {
                        "1".to_owned()
                    },
                    opened_at: TEST_TIMESTAMP.to_owned(),
                    auto: None,
                    moved_from: None,
                });
        }

        let workspace = WorkspacePaths::from_repo_root(&self.root);
        let pending_path = workspace.pending_path("main");
        fs::create_dir_all(pending_path.parent().expect("pending parent"))
            .expect("create workspace pending directory");
        sidecar::write_pending(&pending_path, &pending).expect("write test pending state");
    }
}

impl Drop for DisposableRepository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn require_expected_command_error(
    output: &soda_rs::CliOutput,
    diagnostic: &str,
    context: &str,
) -> bool {
    if output.exit_code == 0 {
        return true;
    }

    let combined = format!("{}{}", output.stdout, output.stderr);
    assert!(
        combined.contains(diagnostic),
        "{context} failed outside the expected regression diagnostic: {combined}"
    );
    false
}

fn shelf_cleanup_after_sibling_submit_case() -> bool {
    let repository = DisposableRepository::with_initial_files(&[(
        "shelf.txt",
        b"base first line\nunchanged middle\nbase last line\n",
    )]);
    repository.initialize_soda();

    fs::write(
        repository.root.join("shelf.txt"),
        b"shelved first line\nunchanged middle\nsubmitted last line\n",
    )
    .expect("write separated shelf and submit ranges");
    let shelf_chunk = repository.invoke(&["chunk", "-c", "shelf-work", "shelf.txt:1-1"]);
    assert_eq!(
        shelf_chunk.exit_code, 0,
        "assign shelf range failed: {}{}",
        shelf_chunk.stdout, shelf_chunk.stderr
    );
    let sibling_chunk = repository.invoke(&["chunk", "-c", "sibling-submit", "shelf.txt:3-3"]);
    assert_eq!(
        sibling_chunk.exit_code, 0,
        "assign sibling range failed: {}{}",
        sibling_chunk.stdout, sibling_chunk.stderr
    );

    let old_head = repository.head();
    let submit = repository.invoke(&[
        "submit",
        "-c",
        "sibling-submit",
        "-d",
        "submit sibling range",
    ]);
    assert_eq!(
        submit.exit_code, 0,
        "sibling changelist submit failed: {}{}",
        submit.stdout, submit.stderr
    );
    assert_ne!(
        repository.head(),
        old_head,
        "sibling submit did not advance HEAD"
    );

    let save = repository.invoke(&["shelf", "save", "shelf-work"]);
    let workspace = WorkspacePaths::from_repo_root(&repository.root);
    let manifest: Value = serde_json::from_slice(
        &fs::read(workspace.shelf_manifest_path()).expect("read saved shelf manifest"),
    )
    .expect("parse saved shelf manifest");
    let shelves = manifest["shelves"]
        .as_object()
        .expect("shelf manifest has a shelves object");
    assert!(
        !shelves.is_empty(),
        "shelf save did not preserve the shelf artifact"
    );
    for shelf_id in shelves.keys() {
        assert!(
            workspace.shelf_archive_path(shelf_id).is_file(),
            "shelf archive {shelf_id} was not preserved"
        );
    }

    require_expected_command_error(&save, "cleanup verification failed", "shelf save")
}

fn whole_file_shelf_cleanup_case() -> bool {
    let opening_contents = b"recorded opening revision\n";
    let shelved_contents = b"whole-file shelved revision\n";
    let repository = DisposableRepository::with_initial_files(&[
        ("shelf.txt", opening_contents),
        ("tracked.txt", b"tracked content\n"),
    ]);
    repository.initialize_soda();

    fs::write(repository.root.join("shelf.txt"), shelved_contents)
        .expect("write whole-file shelf contents");
    let assign = repository.invoke(&["assign", "-c", DEFAULT_CHANGELIST, "shelf.txt"]);
    assert_eq!(
        assign.exit_code, 0,
        "assign whole-file shelf failed: {}{}",
        assign.stdout, assign.stderr
    );
    repository.advance_head_for_path("shelf.txt", b"advanced HEAD revision\n");
    assert_eq!(
        fs::read(repository.root.join("shelf.txt")).expect("read whole-file shelf contents"),
        shelved_contents,
        "advancing HEAD changed the shelved worktree contents"
    );

    let save = repository.invoke(&["shelf", "save", DEFAULT_CHANGELIST]);
    assert_eq!(
        save.exit_code, 0,
        "whole-file shelf save failed: {}{}",
        save.stdout, save.stderr
    );
    assert_eq!(
        fs::read(repository.root.join("shelf.txt")).expect("read restored opening revision"),
        opening_contents,
        "whole-file shelf save did not restore the recorded opening revision bytes"
    );
    true
}

fn unsubmit_crlf_new_file_case() -> bool {
    let repository = DisposableRepository::with_initial_files(&[
        (".gitattributes", b"new.txt text eol=lf\n"),
        ("tracked.txt", b"tracked content\n"),
    ]);
    repository.initialize_soda();

    fs::write(
        repository.root.join("new.txt"),
        b"first line\nsecond line\n",
    )
    .expect("write new file before submit");
    repository.write_pending(&[("new-file", "new.txt", "add")]);

    let submit = repository.invoke(&["submit", "-c", "new-file", "-d", "add CRLF file"]);
    assert_eq!(
        submit.exit_code, 0,
        "new-file submit failed: {}{}",
        submit.stdout, submit.stderr
    );

    // Simulate the CRLF worktree image produced by a Windows checkout of a
    // normalized text blob. Git still considers it clean under .gitattributes.
    fs::write(
        repository.root.join("new.txt"),
        b"first line\r\nsecond line\r\n",
    )
    .expect("write Windows-style CRLF worktree image");

    let unsubmit = repository.invoke(&["unsubmit"]);
    assert_eq!(
        unsubmit.exit_code, 0,
        "CRLF unsubmit failed: {}{}",
        unsubmit.stdout, unsubmit.stderr
    );
    assert_eq!(
        fs::read(repository.root.join("new.txt")).expect("read unsubmitted CRLF worktree image"),
        b"first line\r\nsecond line\r\n",
        "unsubmit changed the CRLF worktree image"
    );
    true
}

#[test]
fn shelf_cleanup_after_sibling_submit() {
    assert!(
        shelf_cleanup_after_sibling_submit_case(),
        "shelf cleanup verification failed"
    );
}

#[test]
fn unsubmit_crlf_new_file() {
    assert!(
        unsubmit_crlf_new_file_case(),
        "unsubmit no longer matches old tip"
    );
}

fn set_core_autocrlf(repository: &DisposableRepository) {
    Repository::open(&repository.root)
        .expect("open repository to configure autocrlf")
        .config()
        .expect("read repository config")
        .set_bool("core.autocrlf", true)
        .expect("enable core.autocrlf for recovery regression");
}

fn unsubmit_binary_new_file_case() -> bool {
    let repository =
        DisposableRepository::with_initial_files(&[("tracked.txt", b"tracked content\n")]);
    repository.initialize_soda();
    set_core_autocrlf(&repository);

    let contents = b"binary\0payload\nwith bytes";
    fs::write(repository.root.join("binary.dat"), contents)
        .expect("write NUL-containing binary file before submit");
    repository.write_pending(&[("binary-file", "binary.dat", "add")]);

    let submit = repository.invoke(&["submit", "-c", "binary-file", "-d", "add binary file"]);
    assert_eq!(
        submit.exit_code, 0,
        "binary-file submit failed: {}{}",
        submit.stdout, submit.stderr
    );

    let unsubmit = repository.invoke(&["unsubmit"]);
    assert_eq!(
        unsubmit.exit_code, 0,
        "binary unsubmit failed: {}{}",
        unsubmit.stdout, unsubmit.stderr
    );
    assert_eq!(
        fs::read(repository.root.join("binary.dat")).expect("read unsubmitted binary file"),
        contents,
        "binary unsubmit did not preserve the submitted bytes"
    );
    true
}

fn unsubmit_minus_text_new_file_case() -> bool {
    let repository = DisposableRepository::with_initial_files(&[
        (".gitattributes", b"no-text.txt -text eol=crlf\n"),
        ("tracked.txt", b"tracked content\n"),
    ]);
    repository.initialize_soda();
    set_core_autocrlf(&repository);

    let contents = b"first line\nsecond line\n";
    fs::write(repository.root.join("no-text.txt"), contents)
        .expect("write -text file before submit");
    repository.write_pending(&[("no-text-file", "no-text.txt", "add")]);

    let submit = repository.invoke(&["submit", "-c", "no-text-file", "-d", "add -text file"]);
    assert_eq!(
        submit.exit_code, 0,
        "-text-file submit failed: {}{}",
        submit.stdout, submit.stderr
    );

    let unsubmit = repository.invoke(&["unsubmit"]);
    assert_eq!(
        unsubmit.exit_code, 0,
        "-text unsubmit failed: {}{}",
        unsubmit.stdout, unsubmit.stderr
    );
    assert_eq!(
        fs::read(repository.root.join("no-text.txt")).expect("read unsubmitted -text file"),
        contents,
        "-text unsubmit did not preserve the submitted bytes"
    );
    true
}

#[test]
fn whole_file_shelf_cleanup() {
    assert!(
        whole_file_shelf_cleanup_case(),
        "whole-file shelf cleanup verification failed"
    );
}

#[test]
fn unsubmit_binary_new_file() {
    assert!(
        unsubmit_binary_new_file_case(),
        "unsubmit binary no longer matches old tip"
    );
}

#[test]
fn unsubmit_minus_text_new_file() {
    assert!(
        unsubmit_minus_text_new_file_case(),
        "unsubmit -text no longer matches old tip"
    );
}

#[test]
fn completed_range_unsubmit_receipt_allows_pull_after_head_advances() {
    let repository = DisposableRepository::with_initial_files(&[
        (".gitattributes", b"tracked.txt -text\n"),
        ("tracked.txt", b"base\n"),
    ]);
    let base = repository.head();
    repository.advance_head_for_path("tracked.txt", b"first unpublished change\n");
    repository.advance_head_for_path("tracked.txt", b"second unpublished change\n");
    let old_tip = repository.head();
    let git = Repository::open(&repository.root).expect("open receipt fixture");
    git.find_reference("refs/heads/main")
        .expect("find branch before completed unsubmit")
        .set_target(base, "completed unsubmit fixture")
        .expect("restore unsubmit base");
    repository.advance_head_for_path("tracked.txt", b"later local commit\n");
    git.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .expect("check out later local commit");

    let upstream = DisposableRepository {
        root: std::env::temp_dir().join(format!("soda-recovery-upstream-{}", Uuid::new_v4())),
    };
    Repository::clone(
        repository.root.to_str().expect("fixture clone source"),
        &upstream.root,
    )
    .expect("clone local upstream");
    upstream.advance_head_for_path("tracked.txt", b"incoming remote change\n");
    let incoming = upstream.head();
    git.remote(
        "origin",
        upstream.root.to_str().expect("local upstream path"),
    )
    .expect("configure local upstream")
    .fetch(&["refs/heads/main:refs/remotes/origin/main"], None, None)
    .expect("fetch local upstream");
    git.find_branch("main", git2::BranchType::Local)
        .expect("find local branch")
        .set_upstream(Some("origin/main"))
        .expect("bind local upstream");
    repository.initialize_soda();

    let operation_id = "e715b81c-4bb7-4706-ad90-39f46f7c8d59";
    let recovery_ref = format!("refs/sd/recovery/unsubmit/{operation_id}");
    git.reference(
        &recovery_ref,
        old_tip,
        false,
        "retain completed unsubmit tip",
    )
    .expect("create recovery ref");
    let blob_at = |commit| {
        git.find_commit(commit)
            .expect("find receipt commit")
            .tree()
            .expect("read receipt commit tree")
            .get_path(Path::new("tracked.txt"))
            .expect("find receipt path")
            .id()
            .to_string()
    };
    let receipt = serde_json::json!({
        "version": 2,
        "operationId": operation_id,
        "mode": "range",
        "base": base.to_string(),
        "removedCommits": 2,
        "expected": [{
            "path": "tracked.txt",
            "action": "edit",
            "oldBlob": blob_at(old_tip),
            "parentBlob": blob_at(base),
            "type": "text"
        }],
        "changelist": "a4e6.1",
        "recoveryRef": recovery_ref,
        "targetRef": "refs/heads/main",
        "stream": null,
        "oldTip": old_tip.to_string(),
        "phase": "complete",
        "createdAt": "2026-10-01T23:13:53.166Z",
        "updatedAt": "2026-10-01T23:13:55.448Z"
    });
    let paths = WorkspacePaths::from_repo_root(&repository.root);
    sidecar::write_json_atomic(&paths.unsubmit_transaction_path("main"), &receipt)
        .expect("write retained completed receipt");

    let pull = repository.invoke(&["pull"]);
    assert_eq!(
        (
            pull.exit_code,
            repository.head(),
            fs::read(repository.root.join("tracked.txt")).expect("read pulled file")
        ),
        (0, incoming, b"incoming remote change\n".to_vec()),
        "a completed unsubmit receipt must allow the later pull: {}{}",
        pull.stdout,
        pull.stderr
    );
}
