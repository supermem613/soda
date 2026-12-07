use super::{run, run_stream, StreamOpsError};
use crate::dpk::{self, DpkAction, DpkFileType};
use crate::git_engine::GitRepository;
use crate::sidecar::PendingState;
use crate::test_support::Required;
use git2::{Oid, Repository, Signature};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

struct TestRepository {
    path: PathBuf,
}

impl TestRepository {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("soda-stream-ops-{name}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).required("create stream operations test repository");
        let repository =
            Repository::init(&path).required("initialize stream operations repository");
        fs::write(path.join(".git").join("info").join("exclude"), b".sd/\n")
            .required("ignore stream operations workspace");
        let mut config = repository
            .config()
            .required("read stream operations repository config");
        config
            .set_str("user.name", "Soda Stream Operations Test")
            .required("configure stream operations user name");
        config
            .set_str("user.email", "stream-ops@example.invalid")
            .required("configure stream operations user email");
        let fixture = Self { path };
        fixture.commit_file(b"base\n");
        fixture
    }

    fn commit_file(&self, contents: &[u8]) -> git2::Oid {
        self.commit_path("file.txt", contents)
    }

    fn commit_path(&self, path: &str, contents: &[u8]) -> git2::Oid {
        let repository =
            Repository::open(&self.path).required("open stream operations test repository");
        fs::write(self.path.join(path), contents).required("write stream operations commit file");
        let mut index = repository
            .index()
            .required("read stream operations test index");
        index
            .add_path(Path::new(path))
            .required("stage stream operations commit file");
        let tree_id = index
            .write_tree()
            .required("write stream operations commit tree");
        index
            .write()
            .required("persist stream operations test index");
        let tree = repository
            .find_tree(tree_id)
            .required("find stream operations commit tree");
        let signature = Signature::now("Soda Stream Operations Test", "stream-ops@example.invalid")
            .required("create stream operations test signature");
        let parents = match repository.head() {
            Ok(head) => vec![head
                .peel_to_commit()
                .required("read stream operations parent commit")],
            Err(_) => Vec::new(),
        };
        let parent_refs = parents.iter().collect::<Vec<_>>();
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "stream operations test commit",
                &tree,
                &parent_refs,
            )
            .required("create stream operations test commit")
    }

    fn delete_path(&self, path: &str) -> git2::Oid {
        let repository =
            Repository::open(&self.path).required("open stream operations test repository");
        fs::remove_file(self.path.join(path)).required("remove stream operations commit file");
        let mut index = repository
            .index()
            .required("read stream operations test index");
        index
            .remove_path(Path::new(path))
            .required("stage stream operations file deletion");
        let tree_id = index
            .write_tree()
            .required("write stream operations deletion tree");
        index
            .write()
            .required("persist stream operations deletion index");
        let tree = repository
            .find_tree(tree_id)
            .required("find stream operations deletion tree");
        let signature = Signature::now("Soda Stream Operations Test", "stream-ops@example.invalid")
            .required("create stream operations deletion signature");
        let parent = repository
            .head()
            .required("read stream operations deletion parent")
            .peel_to_commit()
            .required("read stream operations deletion parent commit");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "stream operations deletion commit",
                &tree,
                &[&parent],
            )
            .required("create stream operations deletion commit")
    }

    fn head(&self) -> git2::Oid {
        Repository::open(&self.path)
            .required("open stream operations head repository")
            .head()
            .required("read stream operations HEAD")
            .target()
            .required("read stream operations HEAD target")
    }

    fn stream(&self, args: &[String]) -> Result<Value, StreamOpsError> {
        run_stream(args, &self.path)
    }

    fn operation(&self, command: &str, args: &[String]) -> Result<Value, StreamOpsError> {
        run(command, args, &self.path)
    }

    fn state(&self) -> Value {
        let contents = fs::read_to_string(self.path.join(".sd").join("streams.json"))
            .required("read stream operations state");
        serde_json::from_str(&contents).required("parse stream operations state")
    }

    fn set_profile_dir(&self) -> PathBuf {
        let profile = self.path.join("test-profile");
        fs::create_dir_all(&profile).required("create stream operations profile");
        fs::write(
            self.path.join(".sd").join("config.json"),
            serde_json::to_vec(&json!({ "profileDir": profile }))
                .required("serialize profile config"),
        )
        .required("write stream operations profile config");
        profile
    }
}

impl Drop for TestRepository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn normalize_line_endings(bytes: &[u8]) -> Vec<u8> {
    let mut normalized = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
            normalized.push(b'\n');
            index += 2;
        } else {
            normalized.push(bytes[index]);
            index += 1;
        }
    }
    normalized
}

#[test]
fn commit_block_allows_compact_preview_but_refuses_forced_execution(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = TestRepository::new("compact-policy");
    let base = fixture.head();
    let old_tip = fixture.commit_file(b"compact policy content\n");
    crate::workspace_init::initialize(&fixture.path, "compact-policy")?;
    crate::config::run_cli(&fixture.path, &strings(&["set", "commit.blocked", "true"]))
        .required("enable compact commit policy");
    let preview = fixture.stream(&strings(&["compact", "-n", "-b", &base.to_string()]))?;
    assert_eq!(preview["dryRun"], true);
    assert_eq!(preview["oldTip"], old_tip.to_string());
    let repository = Repository::open(&fixture.path)?;
    let index = fs::read(repository.path().join("index"))?;
    let contents = fs::read(fixture.path.join("file.txt"))?;
    let refusal = match fixture.stream(&strings(&["compact", "-f", "-b", &base.to_string()])) {
        Err(error) => error,
        Ok(value) => panic!("blocked compact succeeded: {value}"),
    };
    assert!(refusal.to_string().contains("commit.blocked=true"));
    assert_eq!(fixture.head(), old_tip);
    assert_eq!(fs::read(repository.path().join("index"))?, index);
    assert_eq!(fs::read(fixture.path.join("file.txt"))?, contents);
    crate::config::run_cli(&fixture.path, &strings(&["set", "commit.blocked", "false"]))
        .required("disable compact commit policy");
    let compacted = fixture.stream(&strings(&["compact", "-f", "-b", &base.to_string()]))?;
    assert_eq!(compacted["dryRun"], false);
    assert_eq!(compacted["oldTip"], old_tip.to_string());
    assert_eq!(compacted["newTip"], fixture.head().to_string());
    Ok(())
}

#[test]
fn compact_preview_reports_threshold_hits_and_force_preserves_old_tip() {
    let fixture = TestRepository::new("compact");
    let base = fixture.head();
    let old_tip = fixture.commit_file(b"large enough blob\n");

    let preview_args = vec![
        "compact".to_owned(),
        "-n".to_owned(),
        "-b".to_owned(),
        base.to_string(),
        "-t".to_owned(),
        "4".to_owned(),
    ];
    let preview = fixture
        .stream(&preview_args)
        .required("compact preview should succeed");
    assert_eq!(preview["dryRun"], true);
    assert_eq!(preview["base"], base.to_string());
    assert_eq!(preview["oldTip"], old_tip.to_string());
    assert_eq!(preview["droppedCommits"], 1);
    let oversized = preview["oversizedObjects"]
        .as_array()
        .required("compact preview oversized object list");
    let file_object = oversized
        .iter()
        .find(|object| object["path"] == "file.txt")
        .required("compact preview file object");
    assert!(
        file_object["bytes"]
            .as_u64()
            .required("compact object size")
            >= 4
    );
    assert_eq!(file_object["severity"], "warn");
    assert_eq!(fixture.head(), old_tip);

    let refusal = match fixture.stream(&strings(&["compact", "-b", &base.to_string()])) {
        Err(error) => error,
        Ok(value) => panic!("compact without reason or force succeeded: {value}"),
    };
    assert!(matches!(refusal, StreamOpsError::Invalid(_)));
    assert_eq!(fixture.head(), old_tip);

    let forced = fixture
        .stream(&strings(&[
            "compact",
            "-f",
            "-b",
            &base.to_string(),
            "-t",
            "4",
        ]))
        .required("forced compact should succeed");
    let new_tip = Oid::from_str(forced["newTip"].as_str().required("forced compact new tip"))
        .required("parse forced compact new tip");
    let recovery_ref = forced["recoveryRef"]
        .as_str()
        .required("forced compact recovery ref");
    let recovery_path = PathBuf::from(
        forced["recoveryPath"]
            .as_str()
            .required("forced compact recovery path"),
    );
    assert_eq!(forced["dryRun"], false);
    assert_eq!(forced["reason"], "forced stream compact");
    assert_ne!(new_tip, old_tip);
    assert_eq!(fixture.head(), new_tip);
    assert_eq!(
        Repository::open(&fixture.path)
            .required("open compact recovery repository")
            .find_reference(recovery_ref)
            .required("read compact recovery ref")
            .target(),
        Some(old_tip)
    );
    assert!(recovery_path.is_file());
    let recovery: Value = serde_json::from_str(
        &fs::read_to_string(recovery_path).required("read compact recovery sidecar"),
    )
    .required("parse compact recovery sidecar");
    assert_eq!(recovery["oldTip"], old_tip.to_string());
}

#[test]
fn rewind_updates_head_bytes_and_pending_state_without_moving_ref() {
    let fixture = TestRepository::new("rewind");
    let base = fixture.head();
    let tip = fixture.commit_file(b"tip\n");

    let rewind = fixture
        .operation("rewind", &[format!("file.txt@{base}")])
        .required("rewind should succeed");
    assert_eq!(rewind[0]["status"], "rewound");
    assert_eq!(rewind[0]["path"], "file.txt");
    assert_eq!(rewind[0]["rev"], base.to_string());
    assert_eq!(
        normalize_line_endings(
            &fs::read(fixture.path.join("file.txt")).required("read rewound file"),
        ),
        b"base\n"
    );
    assert_eq!(fixture.head(), tip);

    let pending_path = fixture
        .path
        .join(".sd")
        .join("worktrees")
        .join("main")
        .join("pending.json");
    let pending: PendingState = serde_json::from_str(
        &fs::read_to_string(&pending_path).required("read rewind pending state"),
    )
    .required("parse rewind pending state");
    let default_files = &pending.changelists["default"].files;
    assert_eq!(default_files.len(), 1);
    assert_eq!(default_files[0].workspace_path, "file.txt");
    assert_eq!(default_files[0].action, "edit");

    let refusal = match fixture.operation("rewind", &strings(&["file.txt"])) {
        Err(error) => error,
        Ok(value) => panic!("opened file rewind succeeded without force: {value}"),
    };
    assert!(refusal.to_string().contains("opened file"));
    assert_eq!(
        normalize_line_endings(
            &fs::read(fixture.path.join("file.txt")).required("read refused rewind file"),
        ),
        b"base\n"
    );
    assert_eq!(fixture.head(), tip);

    let forced = fixture
        .operation("rewind", &strings(&["-f", "file.txt"]))
        .required("forced rewind should succeed");
    assert_eq!(forced[0]["status"], "rewound");
    assert_eq!(
        normalize_line_endings(
            &fs::read(fixture.path.join("file.txt")).required("read forced rewind file"),
        ),
        b"tip\n"
    );
    let pending: PendingState = serde_json::from_str(
        &fs::read_to_string(&pending_path).required("read forced rewind pending state"),
    )
    .required("parse forced rewind pending state");
    assert_eq!(pending.changelists["default"].files.len(), 1);
    assert_eq!(fixture.head(), tip);
}

#[test]
fn rewind_reads_target_tree_and_preserves_binary_pending_type() {
    let fixture = TestRepository::new("rewind-target-tree");
    let current = fixture.commit_path("payload.bin", &[0, 255, 1, 2]);
    fs::write(fixture.path.join("payload.bin"), [3_u8, 4, 5])
        .required("write binary rewind worktree bytes");

    let rewind = fixture
        .operation("rewind", &[format!("payload.bin@{current}")])
        .required("binary rewind should succeed");
    assert_eq!(rewind[0]["status"], "rewound");
    assert_eq!(
        fs::read(fixture.path.join("payload.bin")).required("read rewound binary file"),
        [0_u8, 255, 1, 2]
    );

    let pending_path = fixture
        .path
        .join(".sd")
        .join("worktrees")
        .join("main")
        .join("pending.json");
    let pending: PendingState = serde_json::from_str(
        &fs::read_to_string(&pending_path).required("read binary rewind pending state"),
    )
    .required("parse binary rewind pending state");
    let file = &pending.changelists["default"].files[0];
    assert_eq!(file.action, "edit");
    assert_eq!(file.file_type, "binary");
}

#[test]
fn rewind_matches_paths_from_the_target_tree_when_current_head_deleted_them() {
    let fixture = TestRepository::new("rewind-target-add");
    let base = fixture.head();
    let deleted = fixture.delete_path("file.txt");
    assert_ne!(base, deleted);
    assert!(!fixture.path.join("file.txt").exists());

    let rewind = fixture
        .operation("rewind", &[format!("file.txt@{base}")])
        .required("rewind should restore target-only path");
    assert_eq!(rewind[0]["status"], "rewound");
    assert_eq!(
        normalize_line_endings(
            &fs::read(fixture.path.join("file.txt")).required("read restored target-only file"),
        ),
        b"base\n"
    );

    let pending_path = fixture
        .path
        .join(".sd")
        .join("worktrees")
        .join("main")
        .join("pending.json");
    let pending: PendingState = serde_json::from_str(
        &fs::read_to_string(&pending_path).required("read target-only rewind pending state"),
    )
    .required("parse target-only rewind pending state");
    let file = &pending.changelists["default"].files[0];
    assert_eq!(file.action, "add");
    assert_eq!(file.file_type, "text");
    assert_eq!(fixture.head(), deleted);
}

#[test]
fn rewind_rollback_restores_a_previously_missing_tracked_file() {
    let fixture = TestRepository::new("rewind-rollback-missing");
    let head = fixture.commit_file(b"tip\n");
    let context = crate::workspace_init::cli_workspace(&fixture.path, "rollback")
        .required("initialize rewind rollback workspace");
    fs::remove_file(fixture.path.join("file.txt")).required("remove original tracked file");
    context
        .repository
        .checkout_path_at(head, Path::new("file.txt"))
        .required("apply rewind target before rollback");

    let mut original = BTreeMap::new();
    original.insert("file.txt".to_owned(), None);
    super::rollback_rewind(&context, head, &["file.txt".to_owned()], &original)
        .required("rollback should restore original absence");

    assert!(!fixture.path.join("file.txt").exists());
}

#[test]
fn clean_preview_lists_files_and_archives_bytes_before_deletion() {
    let fixture = TestRepository::new("clean");
    let _ = fixture
        .stream(&strings(&["list"]))
        .required("initialize clean workspace");
    let profile = fixture.set_profile_dir();
    fs::create_dir_all(profile.join("clean-recovery")).required("create clean recovery directory");
    fs::create_dir_all(fixture.path.join("nested")).required("create clean nested directory");
    fs::write(fixture.path.join("scratch.txt"), b"scratch\n").required("write clean scratch file");
    fs::write(
        fixture.path.join("nested").join("data.bin"),
        [0_u8, 0xff, 1, 2, 3],
    )
    .required("write clean binary file");

    let preview = fixture
        .operation("clean", &strings(&["-n"]))
        .required("clean preview should succeed");
    assert_eq!(preview["dryRun"], true);
    let planned = preview["planned"]
        .as_array()
        .required("clean preview planned files");
    assert_eq!(preview["count"].as_u64(), Some(planned.len() as u64));
    assert!(planned.iter().any(|path| path == "scratch.txt"));
    assert!(planned.iter().any(|path| path == "nested/data.bin"));
    assert_eq!(preview["plannedDirs"], json!(["nested"]));
    assert_eq!(preview["removedDirs"], json!([]));
    let preview_recovery = PathBuf::from(
        preview["recovery"]
            .as_str()
            .required("preview recovery path"),
    );
    assert_eq!(
        preview_recovery.parent(),
        Some(profile.join("clean-recovery").as_path())
    );
    let preview_name = preview_recovery
        .file_name()
        .and_then(|name| name.to_str())
        .required("preview recovery file name");
    assert!(preview_name.starts_with("clean-main-"));
    assert!(preview_name.ends_with(".dpk"));
    assert!(!preview_recovery.exists());
    assert!(fixture.path.join("scratch.txt").is_file());
    assert!(fixture.path.join("nested").join("data.bin").is_file());

    let cleaned = fixture
        .operation("clean", &[])
        .required("clean should archive and remove files");
    assert_eq!(cleaned["dryRun"], false);
    assert_eq!(cleaned["count"], 2);
    let removed = cleaned["removed"]
        .as_array()
        .required("clean removed files");
    assert!(removed.iter().any(|path| path == "scratch.txt"));
    assert!(removed.iter().any(|path| path == "nested/data.bin"));
    assert_eq!(cleaned["plannedDirs"], json!(["nested"]));
    assert_eq!(cleaned["removedDirs"], json!(["nested"]));
    assert!(!fixture.path.join("scratch.txt").exists());
    assert!(!fixture.path.join("nested").exists());

    let recovery_path = PathBuf::from(cleaned["recovery"].as_str().required("clean recovery path"));
    assert!(recovery_path.is_file());
    let archive = dpk::read_archive(&recovery_path).required("read clean recovery archive");
    assert_eq!(archive.manifest.records.len(), 2);
    let scratch = archive
        .manifest
        .records
        .iter()
        .find(|record| record.mapped_path == "scratch.txt")
        .required("find archived scratch file");
    assert_eq!(scratch.action, DpkAction::Add);
    assert_eq!(scratch.base_rev, 0);
    assert_eq!(scratch.changed.as_deref(), Some(b"scratch\n".as_slice()));
    let binary = archive
        .manifest
        .records
        .iter()
        .find(|record| record.mapped_path == "nested/data.bin")
        .required("find archived binary file");
    assert_eq!(binary.action, DpkAction::Add);
    assert_eq!(binary.file_type, DpkFileType::Binary);
    assert_eq!(binary.base_rev, 0);
    assert_eq!(
        binary.changed.as_deref(),
        Some([0_u8, 0xff, 1, 2, 3].as_slice())
    );
}

#[test]
fn clean_empty_plan_has_no_recovery_artifact() {
    let fixture = TestRepository::new("clean-empty");
    let _ = fixture
        .stream(&strings(&["list"]))
        .required("initialize empty clean workspace");
    let profile = fixture.set_profile_dir();

    let cleaned = fixture
        .operation("clean", &[])
        .required("empty clean should succeed");

    assert_eq!(cleaned["dryRun"], false);
    assert_eq!(cleaned["planned"], json!([]));
    assert_eq!(cleaned["plannedDirs"], json!([]));
    assert_eq!(cleaned["removed"], json!([]));
    assert_eq!(cleaned["removedDirs"], json!([]));
    assert_eq!(cleaned["count"], 0);
    assert!(cleaned["recovery"].is_null());
    assert!(!profile.join("clean-recovery").exists());
}

#[test]
fn clean_removes_standalone_and_nested_empty_directories_and_reports_them() {
    let fixture = TestRepository::new("clean-empty-dirs");
    let _ = fixture
        .stream(&strings(&["list"]))
        .required("initialize clean empty dirs workspace");
    let _profile = fixture.set_profile_dir();
    fs::create_dir_all(fixture.path.join("tracked")).required("create tracked dir");
    fixture.commit_path("tracked/keep.txt", b"keep\n");
    fs::create_dir_all(fixture.path.join("empty_top")).required("create empty top dir");
    fs::create_dir_all(fixture.path.join("deep/mid/leaf")).required("create nested empty dirs");
    fs::create_dir_all(fixture.path.join("tracked/empty_child"))
        .required("create tracked empty child dir");
    fs::create_dir_all(fixture.path.join("mixed/sub")).required("create mixed sub dir");
    fs::create_dir_all(fixture.path.join("mixed/empty_sibling"))
        .required("create mixed empty sibling dir");
    fs::write(fixture.path.join("mixed/sub/temp.txt"), b"temp\n")
        .required("write mixed untracked file");

    let expected_dirs = json!([
        "deep",
        "deep/mid",
        "deep/mid/leaf",
        "empty_top",
        "mixed",
        "mixed/empty_sibling",
        "mixed/sub",
        "tracked/empty_child"
    ]);

    let preview = fixture
        .operation("clean", &strings(&["-n"]))
        .required("clean preview should succeed");
    assert_eq!(preview["dryRun"], true);
    assert_eq!(preview["planned"], json!(["mixed/sub/temp.txt"]));
    assert_eq!(preview["plannedDirs"], expected_dirs);
    assert_eq!(preview["removed"], json!([]));
    assert_eq!(preview["removedDirs"], json!([]));
    assert_eq!(preview["count"], 1);
    assert!(preview["recovery"].is_string());
    assert!(fixture.path.join("deep/mid/leaf").is_dir());
    assert!(fixture.path.join("mixed/sub/temp.txt").is_file());

    let cleaned = fixture
        .operation("clean", &[])
        .required("clean should remove files and empty dirs");
    assert_eq!(cleaned["dryRun"], false);
    assert_eq!(cleaned["planned"], json!(["mixed/sub/temp.txt"]));
    assert_eq!(cleaned["plannedDirs"], expected_dirs);
    assert_eq!(cleaned["removed"], json!(["mixed/sub/temp.txt"]));
    assert_eq!(cleaned["removedDirs"], expected_dirs);
    assert_eq!(cleaned["count"], 1);
    assert!(cleaned["recovery"].is_string());

    assert!(!fixture.path.join("empty_top").exists());
    assert!(!fixture.path.join("deep").exists());
    assert!(!fixture.path.join("mixed").exists());
    assert!(!fixture.path.join("tracked/empty_child").exists());
    assert!(fixture.path.join("tracked/keep.txt").is_file());
}

#[test]
fn clean_empty_dirs_only_removes_them_without_writing_recovery_archive() {
    let fixture = TestRepository::new("clean-dirs-only");
    let _ = fixture
        .stream(&strings(&["list"]))
        .required("initialize dirs-only clean workspace");
    let profile = fixture.set_profile_dir();
    fs::create_dir_all(fixture.path.join("a/b/c")).required("create nested empty dirs");

    let expected_dirs = json!(["a", "a/b", "a/b/c"]);
    let preview = fixture
        .operation("clean", &strings(&["-n"]))
        .required("dirs-only preview should succeed");
    assert_eq!(preview["dryRun"], true);
    assert_eq!(preview["planned"], json!([]));
    assert_eq!(preview["plannedDirs"], expected_dirs);
    assert_eq!(preview["removed"], json!([]));
    assert_eq!(preview["removedDirs"], json!([]));
    assert_eq!(preview["count"], 0);
    assert!(preview["recovery"].is_null());
    assert!(fixture.path.join("a/b/c").is_dir());

    let cleaned = fixture
        .operation("clean", &[])
        .required("dirs-only clean should remove empty dirs");
    assert_eq!(cleaned["dryRun"], false);
    assert_eq!(cleaned["planned"], json!([]));
    assert_eq!(cleaned["plannedDirs"], expected_dirs);
    assert_eq!(cleaned["removed"], json!([]));
    assert_eq!(cleaned["removedDirs"], expected_dirs);
    assert_eq!(cleaned["count"], 0);
    assert!(cleaned["recovery"].is_null());
    assert!(!profile.join("clean-recovery").exists());
    assert!(!fixture.path.join("a").exists());
}

#[test]
fn clean_preserves_gitignored_empty_directories_unless_include_ignored() {
    let fixture = TestRepository::new("clean-ignored-dirs");
    let _ = fixture
        .stream(&strings(&["list"]))
        .required("initialize ignored dirs clean workspace");
    let _profile = fixture.set_profile_dir();
    fixture.commit_path(
        ".gitignore",
        b"ignored_slash/\nignored_plain\n*.ignored_dir/\nparent/ignored_child/\n*.log\n",
    );

    fs::create_dir_all(fixture.path.join("ignored_slash/nested_empty"))
        .required("create ignored slash dir");
    fs::create_dir_all(fixture.path.join("ignored_plain")).required("create ignored plain dir");
    fs::create_dir_all(fixture.path.join("foo.ignored_dir"))
        .required("create wildcard ignored dir");
    fs::create_dir_all(fixture.path.join("parent/ignored_child"))
        .required("create nested ignored child dir");
    fs::create_dir_all(fixture.path.join("parent/unignored_empty"))
        .required("create unignored empty child dir");
    fs::create_dir_all(fixture.path.join("logs/empty_sub")).required("create logs empty subdir");
    fs::write(fixture.path.join("logs/app.log"), b"ignored log\n")
        .required("write ignored log file");
    fs::create_dir_all(fixture.path.join("not_ignored_empty"))
        .required("create unignored empty dir");

    let cleaned = fixture
        .operation("clean", &[])
        .required("default clean should preserve ignored paths");
    assert_eq!(cleaned["includeIgnored"], false);
    assert_eq!(cleaned["removed"], json!([]));
    assert_eq!(
        cleaned["removedDirs"],
        json!([
            "logs/empty_sub",
            "not_ignored_empty",
            "parent/unignored_empty"
        ])
    );
    assert!(fixture.path.join("ignored_slash/nested_empty").is_dir());
    assert!(fixture.path.join("ignored_plain").is_dir());
    assert!(fixture.path.join("foo.ignored_dir").is_dir());
    assert!(fixture.path.join("parent/ignored_child").is_dir());
    assert!(fixture.path.join("logs/app.log").is_file());
    assert!(!fixture.path.join("not_ignored_empty").exists());
    assert!(!fixture.path.join("parent/unignored_empty").exists());
    assert!(!fixture.path.join("logs/empty_sub").exists());

    let cleaned_all = fixture
        .operation("clean", &strings(&["-x"]))
        .required("clean -x should remove ignored files and dirs");
    assert_eq!(cleaned_all["includeIgnored"], true);
    assert_eq!(cleaned_all["removed"], json!(["logs/app.log"]));
    assert_eq!(
        cleaned_all["removedDirs"],
        json!([
            "foo.ignored_dir",
            "ignored_plain",
            "ignored_slash",
            "ignored_slash/nested_empty",
            "logs",
            "parent",
            "parent/ignored_child"
        ])
    );
    assert!(!fixture.path.join("ignored_slash").exists());
    assert!(!fixture.path.join("ignored_plain").exists());
    assert!(!fixture.path.join("foo.ignored_dir").exists());
    assert!(!fixture.path.join("parent").exists());
    assert!(!fixture.path.join("logs").exists());
    assert!(fixture.path.join(".git").is_dir());
    assert!(fixture.path.join(".sd").is_dir());
}

#[test]
fn clean_skips_protected_roots_and_nested_git_directories() {
    let fixture = TestRepository::new("clean-protected-dirs");
    let _ = fixture
        .stream(&strings(&["list"]))
        .required("initialize protected dirs clean workspace");
    let in_repo_profile = fixture.path.join("soda-profile");
    fs::create_dir_all(in_repo_profile.join("empty_inside_profile"))
        .required("create in-repo profile dir");
    fs::write(
        fixture.path.join(".sd").join("config.json"),
        json!({ "profileDir": in_repo_profile }).to_string(),
    )
    .required("configure in-repo profile dir");
    fs::create_dir_all(fixture.path.join("nested_repo/.git/branches"))
        .required("create nested git directory");
    fs::create_dir_all(fixture.path.join("nested_repo/empty_sub"))
        .required("create empty dir inside nested git repo");
    fs::create_dir_all(fixture.path.join("removable_empty")).required("create removable empty dir");

    let cleaned = fixture
        .operation("clean", &[])
        .required("clean should skip protected and nested git dirs");
    assert_eq!(cleaned["removedDirs"], json!(["removable_empty"]));
    assert!(in_repo_profile.join("empty_inside_profile").is_dir());
    assert!(fixture.path.join("nested_repo/.git/branches").is_dir());
    assert!(fixture.path.join("nested_repo/empty_sub").is_dir());
    assert!(fixture.path.join(".git").is_dir());
    assert!(fixture.path.join(".sd").is_dir());
    assert!(!fixture.path.join("removable_empty").exists());
}

#[test]
fn repository_default_metadata_covers_attached_and_detached_bindings() {
    let fixture = TestRepository::new("bindings");
    let repository = Repository::open(&fixture.path).required("open binding repository");
    repository
        .config()
        .required("read binding repository config")
        .set_str("init.defaultBranch", "main")
        .required("set binding repository default branch");
    let remote_fixture = TestRepository {
        path: fixture.path.with_extension("remote"),
    };
    let remote = Repository::clone(
        fixture.path.to_str().required("binding fixture path"),
        &remote_fixture.path,
    )
    .required("clone binding remote");
    remote
        .reference("refs/heads/topic", fixture.head(), false, "binding fixture")
        .required("create remote topic branch");
    for name in ["origin", "upstream"] {
        repository
            .remote(
                name,
                remote_fixture.path.to_str().required("binding remote path"),
            )
            .required("configure binding remote");
    }

    let bound = fixture
        .stream(&strings(&["bind", "origin/topic"]))
        .required("bind attached default stream");
    assert_eq!(bound[0]["name"], "default");
    assert_eq!(bound[0]["remote"], "origin");
    assert_eq!(bound[0]["remoteBranch"], "topic");
    assert!(GitRepository::discover(&fixture.path)
        .required("discover attached binding repository")
        .info()
        .head_name
        .is_some());

    let unbound = fixture
        .stream(&strings(&["unbind"]))
        .required("unbind attached default stream");
    assert_eq!(unbound[0]["remoteBranch"], "main");
    let state = fixture.state();
    assert_eq!(state["defaultBranch"], "main");
    assert_eq!(state["streams"]["default"]["remoteBranch"], "main");

    fixture
        .stream(&strings(&["create", "feature"]))
        .required("create detached binding stream");
    assert!(Repository::open(&fixture.path)
        .required("discover detached binding repository")
        .head_detached()
        .required("read detached binding HEAD"));
    fixture
        .stream(&strings(&["bind", "upstream/topic"]))
        .required("bind detached named stream");
    let state = fixture.state();
    assert_eq!(state["current"]["main"], "feature");
    assert_eq!(state["streams"]["feature"]["remote"], "upstream");
    assert_eq!(state["streams"]["feature"]["remoteBranch"], "topic");
    assert!(Repository::open(&fixture.path)
        .required("open detached binding repository")
        .find_reference("refs/sd/streams/feature")
        .is_ok());
}

#[test]
fn invalid_stream_input_fails_before_workspace_state_is_created() {
    let fixture = TestRepository::new("invalid");
    let error = match fixture.stream(&strings(&["bind", "origin"])) {
        Err(error) => error,
        Ok(value) => panic!("invalid bind target succeeded: {value}"),
    };
    assert!(matches!(error, StreamOpsError::Invalid(_)));
    assert!(error.to_string().contains("<remote>/<branch>"));

    let listed = fixture
        .stream(&strings(&["list"]))
        .required("valid list should succeed read-only");
    assert_eq!(listed, json!([{ "name": "default", "current": true }]));
    assert!(!fixture.path.join(".sd").join("streams.json").exists());
}

#[test]
fn active_sidequest_refuses_detached_stream_switch_before_head_mutation() {
    let fixture = TestRepository::new("sidequest");
    fixture
        .stream(&strings(&["create", "feature"]))
        .required("create sidequest stream");
    let feature_tip = fixture.head();
    let profile = fixture.set_profile_dir();
    let context = crate::workspace_init::cli_workspace(
        &fixture.path,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_millis()
            .to_string(),
    )
    .required("read initialized sidequest workspace");
    let worktree = context.worktree;
    let repository_info = context.repository.info();
    let repo_root = match repository_info.common_git_dir.parent() {
        Some(path) => path,
        None => context.repo_root.as_path(),
    }
    .to_string_lossy()
    .into_owned();
    fs::write(
        profile.join("sidequests.json"),
        serde_json::to_vec(&json!({
            "sidequests": {
                "sq-1": {
                    "wtName": worktree.clone(),
                    "repoRoot": repo_root,
                    "state": "active",
                    "stream": "feature"
                }
            }
        }))
        .required("serialize sidequest registry"),
    )
    .required("write sidequest registry");

    let error = match fixture.stream(&strings(&["switch", "default"])) {
        Err(error) => error,
        Ok(value) => panic!("attached sidequest switch succeeded: {value}"),
    };
    assert!(error.to_string().contains("active sidequest is attached"));
    let repository =
        GitRepository::discover(&fixture.path).required("discover sidequest repository");
    let repository_info = repository.info();
    let feature_tip_text = feature_tip.to_string();
    assert!(Repository::open(&fixture.path)
        .required("discover sidequest repository")
        .head_detached()
        .required("read sidequest detached HEAD"));
    assert_eq!(
        repository_info.head.as_deref(),
        Some(feature_tip_text.as_str())
    );
    assert_eq!(fixture.state()["current"][worktree.as_str()], "feature");
    let listed = fixture
        .stream(&strings(&["list"]))
        .required("list current sidequest stream");
    assert_eq!(listed[0]["name"], "feature");
    assert_eq!(listed[0]["current"], true);
}

#[test]
fn streams_state_requires_created_at_and_preserves_extra_last_pushed_tip() {
    let missing_created_at = json!({
        "schemaVersion": crate::stream::STREAMS_SCHEMA_VERSION,
        "streams": {
            "default": {
                "name": "default"
            }
        },
        "current": {}
    });
    assert!(
        serde_json::from_value::<crate::stream::StreamsState>(missing_created_at).is_err(),
        "entries without createdAt must fail deserialization"
    );

    let with_extra_tips = json!({
        "schemaVersion": crate::stream::STREAMS_SCHEMA_VERSION,
        "streams": {
            "default": {
                "name": "default",
                "createdAt": "2026-01-01T00:00:00Z",
                "lastPushedTip": null
            },
            "feature": {
                "name": "feature",
                "createdAt": "2026-01-01T00:00:00Z",
                "lastPushedTip": 42
            }
        },
        "current": {}
    });
    let parsed: crate::stream::StreamsState =
        serde_json::from_value(with_extra_tips).required("parse streams state with extra tips");
    let serialized = serde_json::to_value(&parsed).required("re-serialize streams state");
    assert_eq!(
        serialized["streams"]["default"]
            .as_object()
            .required("default entry object")
            .get("lastPushedTip"),
        Some(&Value::Null)
    );
    assert_eq!(serialized["streams"]["feature"]["lastPushedTip"], json!(42));
}

#[test]
fn current_binding_persists_normalized_missing_stream_name() {
    let fixture = TestRepository::new("stream-normalize-name");
    let context =
        crate::workspace_init::cli_workspace(&fixture.path, "2026-01-01T00:00:00Z".to_owned())
            .required("load workspace context");
    let _ = crate::stream::current_binding(&context, "2026-01-01T00:00:00Z")
        .required("initialize streams.json");
    let state_path = fixture.path.join(".sd").join("streams.json");
    let mut state: Value =
        serde_json::from_slice(&fs::read(&state_path).required("read streams.json"))
            .required("parse streams.json");
    state["streams"]["default"]
        .as_object_mut()
        .required("default stream object")
        .remove("name");
    fs::write(
        &state_path,
        serde_json::to_vec_pretty(&state).required("serialize streams.json"),
    )
    .required("write streams.json without name");

    let _ = crate::stream::current_binding(&context, "2026-01-01T00:00:00Z")
        .required("current_binding should normalize and persist missing name");
    let reloaded: Value =
        serde_json::from_slice(&fs::read(&state_path).required("re-read streams.json"))
            .required("re-parse streams.json");
    assert_eq!(reloaded["streams"]["default"]["name"], "default");
}
