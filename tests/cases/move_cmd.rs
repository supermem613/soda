use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature, Time};
use serde_json::Value;
use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct MoveFixture {
    base: PathBuf,
    root: PathBuf,
}

impl MoveFixture {
    fn new(initial_files: &[(&str, &str)]) -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("soda-move-test-{}", Uuid::new_v4()));
        let root = base.join("repo");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(base.join("home"))?;
        fs::write(base.join("home").join("empty.gitconfig"), "")?;

        let repository =
            Repository::init_opts(&root, RepositoryInitOptions::new().initial_head("main"))?;
        let mut config = repository.config()?;
        config.set_str("user.name", "Marcus Markiewicz")?;
        config.set_str("user.email", "supermem613@example.invalid")?;
        config.set_str("core.autocrlf", "false")?;

        for (rel, content) in initial_files {
            let full = root.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&full, content)?;
        }

        let mut index = repository.index()?;
        index.add_all(["*"], IndexAddOption::DEFAULT, None)?;
        index.write()?;
        let tree_id = index.write_tree()?;
        let tree = repository.find_tree(tree_id)?;
        let signature = Signature::new(
            "Marcus Markiewicz",
            "supermem613@example.invalid",
            &Time::new(1_700_000_000, 0),
        )?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Initial commit",
            &tree,
            &[],
        )?;

        soda_rs::lifecycle::init(&root, &[])?;
        Ok(Self { base, root })
    }

    fn sd_raw(&self, args: &[&str]) -> TestResult<(bool, String, String)> {
        let home = self.base.join("home");
        let gitconfig = home.join("empty.gitconfig");
        let output = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(args)
            .current_dir(&self.root)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("LOCALAPPDATA", &home)
            .env("GIT_CONFIG_GLOBAL", &gitconfig)
            .env("GIT_CONFIG_SYSTEM", &gitconfig)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()?;
        Ok((
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    }

    fn sd_json(&self, args: &[&str]) -> TestResult<Value> {
        let (ok, stdout, stderr) = self.sd_raw(args)?;
        if !ok {
            return Err(
                format!("sd {:?} failed:\nstdout: {stdout}\nstderr: {stderr}", args).into(),
            );
        }
        let parsed: Value = serde_json::from_str(&stdout)
            .map_err(|err| format!("sd {:?} invalid json: {err}\nstdout: {stdout}", args))?;
        if parsed["ok"].as_bool() != Some(true) {
            return Err(format!("sd {:?} returned ok!=true: {parsed}", args).into());
        }
        Ok(parsed["data"].clone())
    }

    fn git_porcelain(&self) -> TestResult<String> {
        let home = self.base.join("home");
        let gitconfig = home.join("empty.gitconfig");
        let output = Command::new("git")
            .args(["status", "--porcelain"])
            .current_dir(&self.root)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("GIT_CONFIG_GLOBAL", &gitconfig)
            .env("GIT_CONFIG_SYSTEM", &gitconfig)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()?;
        if !output.status.success() {
            return Err(format!(
                "git status failed: {}",
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    fn head_tree_paths(&self) -> TestResult<BTreeSet<String>> {
        let repo = Repository::open(&self.root)?;
        let tree = repo.head()?.peel_to_tree()?;
        let mut paths = BTreeSet::new();
        tree.walk(git2::TreeWalkMode::PreOrder, |dir, entry| {
            if entry.kind() == Some(git2::ObjectType::Blob) {
                if let Ok(name) = entry.name() {
                    paths.insert(format!("{dir}{name}"));
                }
            }
            git2::TreeWalkResult::Ok
        })?;
        Ok(paths)
    }

    fn exact_disk_rel_path(&self, rel: &str) -> TestResult<Option<String>> {
        let full = self.root.join(rel);
        if !full.exists() {
            return Ok(None);
        }
        let canonical_root = fs::canonicalize(&self.root)?;
        let canonical_file = fs::canonicalize(&full)?;
        let stripped = canonical_file.strip_prefix(&canonical_root)?;
        Ok(Some(stripped.to_string_lossy().replace('\\', "/")))
    }

    fn write(&self, rel: &str, content: &str) -> TestResult {
        let full = self.root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&full, content)?;
        Ok(())
    }

    fn read(&self, rel: &str) -> TestResult<String> {
        Ok(fs::read_to_string(self.root.join(rel))?)
    }
}

impl Drop for MoveFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn move_clean_tracked_file_status_diff_opened_and_submit() -> TestResult {
    let fixture = MoveFixture::new(&[("a.txt", "hello world\n"), ("keep.txt", "stay\n")])?;

    let moved = fixture.sd_json(&["move", "a.txt", "b.txt"])?;
    assert_eq!(moved["dryRun"], false);
    assert_eq!(moved["moves"][0]["from"], "a.txt");
    assert_eq!(moved["moves"][0]["to"], "b.txt");
    assert_eq!(moved["moves"][0]["action"], "move");
    assert!(!fixture.root.join("a.txt").exists());
    assert_eq!(fixture.read("b.txt")?, "hello world\n");

    let status = fixture.sd_json(&["status"])?;
    assert_eq!(status["caseCollisions"], serde_json::json!([]));
    let files = status["files"].as_array().ok_or("status.files array")?;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["action"], "move");
    assert_eq!(files[0]["path"], "b.txt");
    assert_eq!(files[0]["oldPath"], "a.txt");

    let opened = fixture.sd_json(&["opened"])?;
    let default_files = opened["changelists"][0]["files"]
        .as_array()
        .ok_or("opened files")?;
    assert_eq!(default_files.len(), 1);
    assert_eq!(default_files[0]["action"], "move");
    assert_eq!(default_files[0]["path"], "b.txt");
    assert_eq!(default_files[0]["oldPath"], "a.txt");

    let diff = fixture.sd_json(&["diff"])?;
    let diff_files: Vec<&Value> = diff
        .as_array()
        .ok_or("diff array")?
        .iter()
        .filter(|r| r["kind"] == "file")
        .collect();
    assert_eq!(diff_files.len(), 1);
    assert_eq!(diff_files[0]["action"], "move");
    assert_eq!(diff_files[0]["oldPath"], "a.txt");
    assert_eq!(diff_files[0]["newPath"], "b.txt");

    fixture.sd_json(&["submit", "-d", "Rename a.txt to b.txt"])?;
    let head_paths = fixture.head_tree_paths()?;
    assert!(head_paths.contains("b.txt"));
    assert!(head_paths.contains("keep.txt"));
    assert!(!head_paths.contains("a.txt"));

    let status_after = fixture.sd_json(&["status"])?;
    assert_eq!(status_after["summary"]["clean"], true);
    assert_eq!(status_after["caseCollisions"], serde_json::json!([]));
    assert_eq!(fixture.git_porcelain()?, "");
    Ok(())
}

#[test]
fn move_edited_file_preserves_changelist_and_chunk_ownership() -> TestResult {
    let original = (1..=20).map(|i| format!("line {i}\n")).collect::<String>();
    let fixture = MoveFixture::new(&[("src/app.txt", &original)])?;

    let mut lines: Vec<String> = (1..=20).map(|i| format!("line {i}")).collect();
    lines[1] = "line 2 feat-a".to_owned();
    lines[17] = "line 18 default".to_owned();
    let edited = format!("{}\n", lines.join("\n"));
    fixture.write("src/app.txt", &edited)?;

    fixture.sd_json(&["chunk", "-c", "feat-a", "src/app.txt:2-2"])?;
    let moved = fixture.sd_json(&["move", "src/app.txt", "src/core.txt"])?;
    assert_eq!(moved["moves"][0]["from"], "src/app.txt");
    assert_eq!(moved["moves"][0]["to"], "src/core.txt");

    let chunks = fixture.sd_json(&["chunks", "src/core.txt"])?;
    let chunk_list = chunks.as_array().ok_or("chunks array")?;
    assert_eq!(chunk_list.len(), 2);
    assert_eq!(chunk_list[0]["cl"], "feat-a");
    assert_eq!(chunk_list[1]["cl"], "default");

    let diff_feat = fixture.sd_json(&["diff", "-c", "feat-a"])?;
    let feat_files: Vec<&Value> = diff_feat
        .as_array()
        .ok_or("diff array")?
        .iter()
        .filter(|r| r["kind"] == "file")
        .collect();
    assert_eq!(feat_files.len(), 1);
    assert_eq!(feat_files[0]["action"], "move");
    assert_eq!(feat_files[0]["oldPath"], "src/app.txt");
    assert_eq!(feat_files[0]["newPath"], "src/core.txt");
    let patch = feat_files[0]["diff"].as_str().unwrap_or_default();
    assert!(patch.contains("line 2 feat-a"), "patch: {patch}");
    assert!(!patch.contains("line 18 default"), "patch: {patch}");

    fixture.sd_json(&[
        "submit",
        "-c",
        "feat-a",
        "-d",
        "Move src/app.txt with chunk 1",
    ])?;
    let head_paths = fixture.head_tree_paths()?;
    assert!(head_paths.contains("src/core.txt"));
    assert!(!head_paths.contains("src/app.txt"));

    // Remaining chunk in `default` now transitions from "move" to "edit" on src/core.txt.
    let status_after = fixture.sd_json(&["status"])?;
    let files = status_after["files"].as_array().ok_or("files")?;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "src/core.txt");
    assert_eq!(files[0]["action"], "edit");
    assert_eq!(files[0]["cl"], "default");

    fixture.sd_json(&["submit", "-d", "Land chunk 2 on src/core.txt"])?;
    assert_eq!(fixture.sd_json(&["status"])?["summary"]["clean"], true);
    assert_eq!(fixture.git_porcelain()?, "");
    Ok(())
}

#[test]
fn move_case_only_file_live_and_already_renamed_on_disk() -> TestResult {
    let fixture = MoveFixture::new(&[
        ("docs/performance.md", "# Performance\n"),
        ("docs/guide.md", "# Guide\n"),
    ])?;

    // Part A: live case-only rename through sd move.
    let moved = fixture.sd_json(&["move", "docs/performance.md", "docs/PERFORMANCE.md"])?;
    assert_eq!(moved["moves"][0]["caseOnly"], true);
    assert_eq!(moved["moves"][0]["action"], "move");
    assert_eq!(
        fixture
            .exact_disk_rel_path("docs/PERFORMANCE.md")?
            .as_deref(),
        Some("docs/PERFORMANCE.md")
    );

    let status = fixture.sd_json(&["status"])?;
    assert_eq!(status["caseCollisions"], serde_json::json!([]));
    let files = status["files"].as_array().ok_or("status files")?;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["action"], "move");
    assert_eq!(files[0]["path"], "docs/PERFORMANCE.md");
    assert_eq!(files[0]["oldPath"], "docs/performance.md");

    let diff = fixture.sd_json(&["diff"])?;
    let diff_files: Vec<&Value> = diff
        .as_array()
        .ok_or("diff array")?
        .iter()
        .filter(|r| r["kind"] == "file")
        .collect();
    assert_eq!(diff_files.len(), 1);
    assert_eq!(diff_files[0]["action"], "move");
    assert_eq!(diff_files[0]["oldPath"], "docs/performance.md");
    assert_eq!(diff_files[0]["newPath"], "docs/PERFORMANCE.md");

    fixture.sd_json(&["submit", "-d", "Uppercase docs/PERFORMANCE.md"])?;
    let head_paths = fixture.head_tree_paths()?;
    assert!(head_paths.contains("docs/PERFORMANCE.md"));
    assert!(!head_paths.contains("docs/performance.md"));
    assert_eq!(
        fixture
            .exact_disk_rel_path("docs/PERFORMANCE.md")?
            .as_deref(),
        Some("docs/PERFORMANCE.md")
    );
    assert_eq!(fixture.read("docs/PERFORMANCE.md")?, "# Performance\n");
    let status_clean = fixture.sd_json(&["status"])?;
    assert_eq!(status_clean["summary"]["clean"], true);
    assert_eq!(status_clean["caseCollisions"], serde_json::json!([]));
    assert_eq!(fixture.git_porcelain()?, "");

    // Part B: file was already case-renamed on disk outside sd; sd move repairs pending state.
    let tmp = fixture.root.join("docs/guide.md.tmp");
    fs::rename(fixture.root.join("docs/guide.md"), &tmp)?;
    fs::rename(&tmp, fixture.root.join("docs/GUIDE.md"))?;

    let repaired = fixture.sd_json(&["move", "docs/guide.md", "docs/GUIDE.md"])?;
    assert_eq!(repaired["moves"][0]["caseOnly"], true);
    assert_eq!(repaired["moves"][0]["from"], "docs/guide.md");
    assert_eq!(repaired["moves"][0]["to"], "docs/GUIDE.md");
    let status_b = fixture.sd_json(&["status"])?;
    assert_eq!(status_b["caseCollisions"], serde_json::json!([]));
    assert_eq!(status_b["files"][0]["action"], "move");
    assert_eq!(status_b["files"][0]["path"], "docs/GUIDE.md");

    fixture.sd_json(&["submit", "-d", "Uppercase docs/GUIDE.md"])?;
    let head_paths_b = fixture.head_tree_paths()?;
    assert!(head_paths_b.contains("docs/GUIDE.md"));
    assert!(!head_paths_b.contains("docs/guide.md"));
    assert_eq!(fixture.sd_json(&["status"])?["summary"]["clean"], true);
    assert_eq!(fixture.git_porcelain()?, "");
    Ok(())
}

#[test]
fn move_multi_file_directory_and_case_only_directory() -> TestResult {
    let fixture = MoveFixture::new(&[
        ("a.txt", "alpha\n"),
        ("b.txt", "beta\n"),
        ("pkg/seed.txt", "seed\n"),
    ])?;

    // Multi-file move into existing directory with target CL.
    let moved = fixture.sd_json(&["move", "-c", "reorg", "a.txt", "b.txt", "pkg"])?;
    assert_eq!(moved["moves"].as_array().map(Vec::len), Some(2));
    assert_eq!(moved["moves"][0]["cl"], "reorg");
    assert_eq!(moved["moves"][1]["cl"], "reorg");
    assert!(fixture.root.join("pkg/a.txt").exists());
    assert!(fixture.root.join("pkg/b.txt").exists());
    fixture.sd_json(&["submit", "-c", "reorg", "-d", "Move files into pkg"])?;
    assert_eq!(fixture.git_porcelain()?, "");

    // Whole directory move.
    let dir_moved = fixture.sd_json(&["move", "pkg", "lib"])?;
    assert_eq!(dir_moved["moves"].as_array().map(Vec::len), Some(3));
    assert!(!fixture.root.join("pkg").exists());
    assert!(fixture.root.join("lib/a.txt").exists());
    assert!(fixture.root.join("lib/b.txt").exists());
    assert!(fixture.root.join("lib/seed.txt").exists());
    fixture.sd_json(&["submit", "-d", "Rename pkg to lib"])?;
    let head_paths = fixture.head_tree_paths()?;
    assert!(head_paths.contains("lib/a.txt"));
    assert!(!head_paths.contains("pkg/a.txt"));
    assert_eq!(fixture.git_porcelain()?, "");

    // Case-only directory rename.
    let case_dir = fixture.sd_json(&["move", "lib", "Lib"])?;
    assert_eq!(case_dir["moves"].as_array().map(Vec::len), Some(3));
    assert_eq!(
        fixture.exact_disk_rel_path("Lib/a.txt")?.as_deref(),
        Some("Lib/a.txt")
    );
    let status = fixture.sd_json(&["status"])?;
    assert_eq!(status["caseCollisions"], serde_json::json!([]));
    fixture.sd_json(&["submit", "-d", "Case rename lib to Lib"])?;
    let head_after = fixture.head_tree_paths()?;
    assert!(head_after.contains("Lib/a.txt"));
    assert!(head_after.contains("Lib/b.txt"));
    assert!(head_after.contains("Lib/seed.txt"));
    assert!(!head_after.contains("lib/a.txt"));
    assert_eq!(fixture.sd_json(&["status"])?["summary"]["clean"], true);
    assert_eq!(fixture.git_porcelain()?, "");
    Ok(())
}

#[test]
fn move_safety_flags_untracked_chained_roundtrip_and_no_mv_alias() -> TestResult {
    let fixture = MoveFixture::new(&[("a.txt", "alpha\n"), ("b.txt", "beta\n")])?;

    // No `mv` alias: must fail as unknown command.
    let (mv_ok, mv_stdout, _) = fixture.sd_raw(&["mv", "a.txt", "c.txt"])?;
    assert!(!mv_ok, "sd mv must not be an alias");
    assert!(mv_stdout.contains("unknown command"), "stdout: {mv_stdout}");

    // Dry-run does not modify disk or pending state.
    let dry = fixture.sd_json(&["move", "-n", "a.txt", "c.txt"])?;
    assert_eq!(dry["dryRun"], true);
    assert_eq!(dry["moves"][0]["from"], "a.txt");
    assert_eq!(dry["moves"][0]["to"], "c.txt");
    assert!(fixture.root.join("a.txt").exists());
    assert!(!fixture.root.join("c.txt").exists());
    assert_eq!(fixture.sd_json(&["status"])?["summary"]["clean"], true);

    // Refuses overwrite without -f.
    let (overwrite_ok, _, _) = fixture.sd_raw(&["move", "a.txt", "b.txt"])?;
    assert!(!overwrite_ok, "overwrite without -f must fail");
    assert_eq!(fixture.read("a.txt")?, "alpha\n");
    assert_eq!(fixture.read("b.txt")?, "beta\n");

    // Overwrite succeeds with -f, and revert restores BOTH source and overwritten tracked file.
    let forced = fixture.sd_json(&["move", "-f", "a.txt", "b.txt"])?;
    assert_eq!(forced["moves"][0]["overwrote"], true);
    assert!(!fixture.root.join("a.txt").exists());
    assert_eq!(fixture.read("b.txt")?, "alpha\n");

    fixture.sd_json(&["revert", "b.txt"])?;
    assert_eq!(fixture.read("a.txt")?, "alpha\n");
    assert_eq!(fixture.read("b.txt")?, "beta\n");
    assert_eq!(fixture.sd_json(&["status"])?["summary"]["clean"], true);

    // Chained move preserves original HEAD path, and moving back to HEAD collapses to clean.
    fixture.sd_json(&["move", "a.txt", "mid.txt"])?;
    let chained = fixture.sd_json(&["move", "mid.txt", "final.txt"])?;
    assert_eq!(chained["moves"][0]["from"], "mid.txt");
    assert_eq!(chained["moves"][0]["to"], "final.txt");
    let status = fixture.sd_json(&["status"])?;
    assert_eq!(status["files"][0]["path"], "final.txt");
    assert_eq!(status["files"][0]["oldPath"], "a.txt");

    let collapsed = fixture.sd_json(&["move", "final.txt", "a.txt"])?;
    assert_eq!(collapsed["moves"][0]["action"], "clean");
    assert_eq!(fixture.sd_json(&["status"])?["summary"]["clean"], true);

    // Untracked file move stays action: "add" with no oldPath.
    fixture.write("draft.txt", "wip\n")?;
    let untracked = fixture.sd_json(&["move", "draft.txt", "notes.txt"])?;
    assert_eq!(untracked["moves"][0]["action"], "add");
    assert!(!fixture.root.join("draft.txt").exists());
    assert_eq!(fixture.read("notes.txt")?, "wip\n");
    let status_u = fixture.sd_json(&["status"])?;
    assert_eq!(status_u["files"][0]["action"], "add");
    assert!(status_u["files"][0].get("oldPath").is_none());
    Ok(())
}

#[test]
fn move_undo_redo_and_revert_including_case_only() -> TestResult {
    let fixture = MoveFixture::new(&[
        ("docs/foo.md", "foo content\n"),
        ("unrelated.txt", "before\n"),
    ])?;

    // Make an unrelated dirty edit to ensure undo/redo of move preserves it.
    fixture.write("unrelated.txt", "after\n")?;

    // Case-only rename + undo + redo.
    let moved = fixture.sd_json(&["move", "docs/foo.md", "docs/FOO.md"])?;
    let event_id = moved["eventId"]
        .as_str()
        .ok_or("move output missing eventId")?
        .to_owned();
    assert_eq!(
        fixture.exact_disk_rel_path("docs/FOO.md")?.as_deref(),
        Some("docs/FOO.md")
    );

    fixture.sd_json(&["undo", &event_id])?;
    assert_eq!(
        fixture.exact_disk_rel_path("docs/foo.md")?.as_deref(),
        Some("docs/foo.md")
    );
    assert_eq!(fixture.read("unrelated.txt")?, "after\n");
    let status_after_undo = fixture.sd_json(&["status"])?;
    let undo_files = status_after_undo["files"].as_array().ok_or("files")?;
    assert_eq!(undo_files.len(), 1);
    assert_eq!(undo_files[0]["path"], "unrelated.txt");

    fixture.sd_json(&["redo", &event_id])?;
    assert_eq!(
        fixture.exact_disk_rel_path("docs/FOO.md")?.as_deref(),
        Some("docs/FOO.md")
    );
    assert_eq!(fixture.read("unrelated.txt")?, "after\n");
    let status_after_redo = fixture.sd_json(&["status"])?;
    assert!(
        status_after_redo["files"]
            .as_array()
            .ok_or("files")?
            .iter()
            .any(|f| f["path"] == "docs/FOO.md" && f["action"] == "move"),
        "unexpected status_after_redo: {status_after_redo}"
    );

    // Revert by oldPath selector restores exact original casing.
    fixture.sd_json(&["revert", "docs/foo.md"])?;
    assert_eq!(
        fixture.exact_disk_rel_path("docs/foo.md")?.as_deref(),
        Some("docs/foo.md")
    );
    assert_eq!(fixture.read("docs/foo.md")?, "foo content\n");
    assert_eq!(fixture.read("unrelated.txt")?, "after\n");
    Ok(())
}

#[test]
fn move_pack_emits_delete_and_add_records() -> TestResult {
    let fixture = MoveFixture::new(&[("orig.txt", "packed content\n")])?;
    fixture.sd_json(&["move", "-c", "pack-cl", "orig.txt", "renamed.txt"])?;
    let out_dpk = fixture.base.join("move.dpk");
    let out_dpk_str = out_dpk.to_string_lossy().into_owned();
    let packed = fixture.sd_json(&["pack", "pack-cl", "-o", &out_dpk_str])?;
    assert_eq!(packed[0]["fileCount"], 2);
    assert_eq!(
        packed[0]["paths"],
        serde_json::json!(["orig.txt", "renamed.txt"])
    );
    assert!(Path::new(&out_dpk).exists());
    Ok(())
}
