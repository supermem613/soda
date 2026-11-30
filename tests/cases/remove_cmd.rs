use git2::{Repository, RepositoryInitOptions, Signature, Time};
use serde_json::Value;
use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;
type TestResult<T = ()> = Result<T, Box<dyn Error>>;

fn opened_path(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

struct RemoveFixture {
    base: PathBuf,
    root: PathBuf,
    home: PathBuf,
}

impl RemoveFixture {
    fn new() -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("soda-remove-red-{}", Uuid::new_v4()));
        let root = base.join("repo");
        let home = base.join("home");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(&home)?;

        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(&root, &options)?;
        {
            let mut config = repository.config()?;
            config.set_str("user.name", "Soda Remove Red")?;
            config.set_str("user.email", "remove-red@example.invalid")?;
            config.set_bool("core.autocrlf", false)?;
        }

        fs::write(root.join(".gitignore"), b"/Scratchpad/\n")?;
        fs::create_dir_all(root.join("Scratchpad/nested"))?;
        fs::create_dir_all(root.join("Scratchpad-old"))?;
        fs::write(root.join("Scratchpad/a.txt"), b"A baseline\n")?;
        fs::write(root.join("Scratchpad/nested/b.bin"), b"\0B\0baseline\n")?;
        fs::write(root.join("Scratchpad-old/keep.txt"), b"Sibling baseline\n")?;
        fs::write(root.join("Scratchpad/local.txt"), b"ignored baseline\n")?;

        let mut index = repository.index()?;
        for path in [
            ".gitignore",
            "Scratchpad/a.txt",
            "Scratchpad/nested/b.bin",
            "Scratchpad-old/keep.txt",
        ] {
            index.add_path(Path::new(path))?;
        }
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let signature = Signature::new(
            "Soda Remove Red",
            "remove-red@example.invalid",
            &Time::new(1_700_000_200, 0),
        )?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "remove recursive seed",
            &tree,
            &[],
        )?;
        soda_rs::lifecycle::init(&root, &[])?;
        Ok(Self { base, root, home })
    }

    fn sd_json(&self, args: &[&str]) -> TestResult<Value> {
        let (code, stdout, stderr) =
            crate::support::native_cli::run_in_process_cli(&self.root, &self.home, args);
        if code != 0 {
            return Err(format!("sd {:?} failed: stdout={stdout} stderr={stderr}", args).into());
        }
        let envelope: Value = serde_json::from_str(&stdout)
            .map_err(|error| format!("sd {:?} invalid JSON: {error}; stdout={stdout}", args))?;
        if envelope["ok"].as_bool() != Some(true) {
            return Err(format!("sd {:?} returned failure: {envelope}", args).into());
        }
        Ok(envelope["data"].clone())
    }

    fn read(&self, rel: &str) -> TestResult<Vec<u8>> {
        Ok(fs::read(self.root.join(rel))?)
    }

    fn write(&self, rel: &str, bytes: &[u8]) -> TestResult {
        fs::write(self.root.join(rel), bytes)?;
        Ok(())
    }

    fn head_id(&self) -> TestResult<String> {
        let repository = Repository::open(&self.root)?;
        let head = repository.head()?;
        let target = head.target().ok_or("HEAD has no target")?;
        Ok(target.to_string())
    }
}

impl Drop for RemoveFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
#[test]
fn remove_keep_preview_and_opens_deletes() -> TestResult {
    let fixture = RemoveFixture::new()?;
    fixture.write("Scratchpad/a.txt", b"A modified retained\n")?;
    fixture.write("Scratchpad/nested/b.bin", b"\0\xffB edited binary\n")?;
    fixture.write("Scratchpad-old/keep.txt", b"Sibling pending edit\n")?;

    let head_before = fixture.head_id()?;
    let index_before = fs::read(fixture.root.join(".git/index"))?;
    let gitignore_before = fixture.read(".gitignore")?;
    let a_before = fixture.read("Scratchpad/a.txt")?;
    let nested_before = fixture.read("Scratchpad/nested/b.bin")?;
    let sibling_before = fixture.read("Scratchpad-old/keep.txt")?;
    let local_before = fixture.read("Scratchpad/local.txt")?;
    let opened_before = fixture.sd_json(&["opened"])?;

    assert_ne!(nested_before, sibling_before);
    let preview = fixture.sd_json(&["remove", "-k", "-n", "-c", "scratch", "Scratchpad/..."])?;
    assert_eq!(
        preview["files"],
        serde_json::json!(["Scratchpad/a.txt", "Scratchpad/nested/b.bin"])
    );
    assert_eq!(preview["changelist"], "scratch");
    assert_eq!(preview["keepLocal"], true);
    assert_eq!(preview["dryRun"], true);
    assert_eq!(fixture.sd_json(&["opened"])?, opened_before);

    let executed = fixture.sd_json(&["remove", "-k", "-c", "scratch", "Scratchpad/..."])?;
    assert_eq!(
        executed["files"],
        serde_json::json!(["Scratchpad/a.txt", "Scratchpad/nested/b.bin"])
    );
    assert_eq!(executed["changelist"], "scratch");
    assert_eq!(executed["keepLocal"], true);
    assert_eq!(executed["dryRun"], false);

    let opened = fixture.sd_json(&["opened"])?;
    let scratch = opened["changelists"]
        .as_array()
        .ok_or("opened.changelists array")?
        .iter()
        .find(|changelist| changelist["cl"] == "scratch")
        .ok_or("missing scratch changelist")?;
    let new_files = scratch["files"].as_array().ok_or("scratch.files array")?;
    assert_eq!(new_files.len(), 2);
    let mut paths = BTreeSet::new();
    for file in new_files {
        assert_eq!(file["action"], "delete");
        assert_eq!(file["keepLocal"], true);
        paths.insert(opened_path(
            file["path"].as_str().ok_or("scratch delete path")?,
        ));
    }
    assert_eq!(
        paths,
        BTreeSet::from([
            opened_path("Scratchpad/a.txt"),
            opened_path("Scratchpad/nested/b.bin"),
        ])
    );

    assert_eq!(fixture.head_id()?, head_before);
    assert_eq!(fs::read(fixture.root.join(".git/index"))?, index_before);
    assert_eq!(fixture.read(".gitignore")?, gitignore_before);
    assert_eq!(fixture.read("Scratchpad/a.txt")?, a_before);
    assert_eq!(fixture.read("Scratchpad/nested/b.bin")?, nested_before);
    assert_eq!(fixture.read("Scratchpad-old/keep.txt")?, sibling_before);
    assert_eq!(fixture.read("Scratchpad/local.txt")?, local_before);
    Ok(())
}

impl RemoveFixture {
    fn sd_raw(&self, args: &[&str]) -> (i32, String, String) {
        crate::support::native_cli::run_in_process_cli(&self.root, &self.home, args)
    }

    fn sd_fail(&self, args: &[&str]) -> TestResult<(i32, String)> {
        let (code, stdout, stderr) = self.sd_raw(args);
        if code == 0 {
            return Err(format!("expected sd {:?} to fail, got stdout={stdout}", args).into());
        }
        Ok((code, format!("{stdout}\n{stderr}")))
    }

    fn snapshot_sd_tree(&self) -> TestResult<std::collections::BTreeMap<String, Vec<u8>>> {
        fn walk(
            base: &Path,
            current: &Path,
            out: &mut std::collections::BTreeMap<String, Vec<u8>>,
        ) -> TestResult {
            if !current.exists() {
                return Ok(());
            }
            for entry in fs::read_dir(current)? {
                let entry = entry?;
                let path = entry.path();
                if path.is_dir() {
                    walk(base, &path, out)?;
                } else if path.is_file() {
                    let rel = path
                        .strip_prefix(base)?
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.insert(rel, fs::read(&path)?);
                }
            }
            Ok(())
        }
        let mut out = std::collections::BTreeMap::new();
        let sd_dir = self.root.join(".sd");
        walk(&sd_dir, &sd_dir, &mut out)?;
        Ok(out)
    }
    fn latest_undo_event_id(&self) -> TestResult<String> {
        let journal = self.sd_json(&["journal"])?;
        let operations = journal["operations"]
            .as_array()
            .ok_or_else(|| format!("journal operations array missing: {journal}"))?;
        let latest = operations
            .first()
            .ok_or_else(|| format!("journal has no operations: {journal}"))?;
        let id = latest["eventId"]
            .as_str()
            .ok_or_else(|| format!("missing eventId in journal item: {latest}"))?;
        Ok(id.to_owned())
    }
}

#[test]
fn remove_plain_deletes_clean_file_and_roundtrips_revert_undo_redo() -> TestResult {
    let fixture = RemoveFixture::new()?;
    let baseline = fixture.read("Scratchpad-old/keep.txt")?;

    let preview = fixture.sd_json(&["remove", "-n", "-c", "cleanup", "Scratchpad-old/keep.txt"])?;
    assert_eq!(preview["dryRun"], true);
    assert_eq!(preview["keepLocal"], false);
    assert_eq!(preview["changelist"], "cleanup");
    assert_eq!(
        preview["files"],
        serde_json::json!(["Scratchpad-old/keep.txt"])
    );
    assert!(preview.get("eventId").is_none());
    assert!(fixture.root.join("Scratchpad-old/keep.txt").exists());

    let removed = fixture.sd_json(&["remove", "-c", "cleanup", "Scratchpad-old/keep.txt"])?;
    assert_eq!(removed["dryRun"], false);
    assert_eq!(removed["keepLocal"], false);
    let remove_event = removed["eventId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("missing remove eventId")?
        .to_owned();
    assert!(!fixture.root.join("Scratchpad-old/keep.txt").exists());

    let reverted = fixture.sd_json(&["revert", "-c", "cleanup", "-a"])?;
    assert_eq!(reverted[0]["was"], "delete");
    assert!(reverted[0].get("keepLocal").is_none());
    assert_eq!(fixture.read("Scratchpad-old/keep.txt")?, baseline);
    let revert_event = fixture.latest_undo_event_id()?;

    fixture.sd_json(&["undo", &revert_event])?;
    assert!(!fixture.root.join("Scratchpad-old/keep.txt").exists());

    fixture.sd_json(&["undo", &remove_event])?;
    assert_eq!(fixture.read("Scratchpad-old/keep.txt")?, baseline);

    fixture.sd_json(&["redo", &remove_event])?;
    assert!(!fixture.root.join("Scratchpad-old/keep.txt").exists());
    fixture.sd_json(&["undo", &remove_event])?;

    fixture.write("Scratchpad-old/keep.txt", b"dirty edit\n")?;
    let (code, err) = fixture.sd_fail(&["remove", "Scratchpad-old/keep.txt"])?;
    assert_eq!(code, i32::from(soda_rs::INVALID_INPUT_EXIT_CODE));
    assert!(err.contains("worktree changes"), "unexpected error: {err}");
    assert_eq!(fixture.read("Scratchpad-old/keep.txt")?, b"dirty edit\n");

    let repo = Repository::open(&fixture.root)?;
    let mut index = repo.index()?;
    index.add_path(Path::new("Scratchpad-old/keep.txt"))?;
    index.write()?;
    let (code, err) = fixture.sd_fail(&["remove", "Scratchpad-old/keep.txt"])?;
    assert_eq!(code, i32::from(soda_rs::INVALID_INPUT_EXIT_CODE));
    assert!(err.contains("staged"), "unexpected error: {err}");
    Ok(())
}

#[test]
fn remove_selector_guards_and_zero_write_preview() -> TestResult {
    let fixture = RemoveFixture::new()?;
    for bad in [
        "/",
        "///",
        "/...",
        "//depot/Scratchpad/a.txt",
        ".git/HEAD",
        ".sd/repo-id",
    ] {
        let (code, err) = fixture.sd_fail(&["remove", "-k", "-n", bad])?;
        assert_eq!(
            code,
            i32::from(soda_rs::INVALID_INPUT_EXIT_CODE),
            "expected invalid exit for {bad}, got {err}"
        );
    }

    let (code, err) = fixture.sd_fail(&["remove", "-k", "-n", "Scratchpad-old/keep.txt"])?;
    assert_eq!(code, i32::from(soda_rs::INVALID_INPUT_EXIT_CODE));
    assert!(err.contains("not ignored"), "unexpected error: {err}");

    let sd_before = fixture.snapshot_sd_tree()?;
    let _ = fixture.sd_json(&["remove", "-k", "-n", "Scratchpad/..."])?;
    let _ = fixture.sd_json(&["remove", "-n", "Scratchpad-old/keep.txt"])?;
    let sd_after = fixture.snapshot_sd_tree()?;
    assert_eq!(
        sd_before, sd_after,
        "dry-run preview must not write to .sd/"
    );
    Ok(())
}

#[test]
fn remove_keep_local_submit_untracks_and_preserves_local_bytes() -> TestResult {
    let fixture = RemoveFixture::new()?;
    let retained_a = b"A local modified note\n";
    let retained_b = b"\0\xffB local binary\n";
    fixture.write("Scratchpad/a.txt", retained_a)?;
    fixture.write("Scratchpad/nested/b.bin", retained_b)?;
    fixture.write("Scratchpad-old/keep.txt", b"unrelated edit\n")?;
    fixture.sd_json(&["change", "other"])?;
    fixture.sd_json(&["assign", "-c", "other", "Scratchpad-old/keep.txt"])?;

    fixture.sd_json(&["remove", "-k", "-c", "scratch", "Scratchpad/..."])?;

    // Unignoring a pending keep-local path before submit must fail closed.
    fixture.write(".gitignore", b"")?;
    let (_, err) = fixture.sd_fail(&["submit", "-c", "scratch", "-d", "Should fail unignored"])?;
    assert!(
        err.contains("not ignored"),
        "unexpected submit error: {err}"
    );
    assert_eq!(fixture.read("Scratchpad/a.txt")?, retained_a);

    // Restore ignore rule and submit keep-local changelist.
    fixture.write(".gitignore", b"/Scratchpad/\n")?;
    let submitted = fixture.sd_json(&["submit", "-c", "scratch", "-d", "Untrack scratchpad"])?;
    assert!(submitted[0]["commit"].as_str().is_some());

    let repo = Repository::open(&fixture.root)?;
    let tree = repo.head()?.peel_to_tree()?;
    assert!(tree.get_path(Path::new("Scratchpad/a.txt")).is_err());
    assert!(tree.get_path(Path::new("Scratchpad/nested/b.bin")).is_err());
    assert!(tree.get_path(Path::new("Scratchpad-old/keep.txt")).is_ok());

    let index = repo.index()?;
    assert!(index.get_path(Path::new("Scratchpad/a.txt"), 0).is_none());
    assert!(index
        .get_path(Path::new("Scratchpad/nested/b.bin"), 0)
        .is_none());

    assert_eq!(fixture.read("Scratchpad/a.txt")?, retained_a);
    assert_eq!(fixture.read("Scratchpad/nested/b.bin")?, retained_b);

    let status = fixture.sd_json(&["status"])?;
    let files = status["files"].as_array().ok_or("status.files")?;
    assert!(
        files
            .iter()
            .all(|f| !opened_path(f["path"].as_str().unwrap_or("")).starts_with("scratchpad/")),
        "untracked ignored files should not appear in status: {files:?}"
    );
    assert!(
        files.iter().any(|f| f["cl"] == "other"),
        "unrelated changelist should remain intact: {files:?}"
    );
    Ok(())
}

#[test]
fn remove_keep_local_revert_undo_redo_preserves_later_local_edits() -> TestResult {
    let fixture = RemoveFixture::new()?;
    fixture.write("Scratchpad/a.txt", b"initial local\n")?;
    let removed = fixture.sd_json(&["remove", "-k", "-c", "scratch", "Scratchpad/a.txt"])?;
    let remove_event = removed["eventId"]
        .as_str()
        .ok_or("missing remove eventId")?
        .to_owned();

    fixture.write("Scratchpad/a.txt", b"post-remove local edit\n")?;
    let reverted = fixture.sd_json(&["revert", "-c", "scratch", "-a"])?;
    assert_eq!(reverted[0]["was"], "delete");
    assert_eq!(reverted[0]["keepLocal"], true);
    assert_eq!(
        fixture.read("Scratchpad/a.txt")?,
        b"post-remove local edit\n"
    );
    let revert_event = fixture.latest_undo_event_id()?;

    fixture.write("Scratchpad/a.txt", b"post-revert local edit\n")?;
    fixture.sd_json(&["undo", &revert_event])?;
    assert_eq!(
        fixture.read("Scratchpad/a.txt")?,
        b"post-revert local edit\n"
    );
    let opened = fixture.sd_json(&["opened", "-c", "scratch"])?;
    assert_eq!(opened["changelists"][0]["files"][0]["keepLocal"], true);

    fixture.sd_json(&["undo", &remove_event])?;
    assert_eq!(
        fixture.read("Scratchpad/a.txt")?,
        b"post-revert local edit\n"
    );

    fixture.sd_json(&["redo", &remove_event])?;
    assert_eq!(
        fixture.read("Scratchpad/a.txt")?,
        b"post-revert local edit\n"
    );

    // Submit keep-local, edit disk afterwards, then undo submit: local bytes must survive!
    let head_before = fixture.head_id()?;
    fixture.sd_json(&["submit", "-c", "scratch", "-d", "Untrack a"])?;
    let submit_event = fixture.latest_undo_event_id()?;
    fixture.write("Scratchpad/a.txt", b"post-submit local edit\n")?;
    fixture.sd_json(&["undo", &submit_event])?;
    assert_eq!(fixture.head_id()?, head_before);
    assert_eq!(
        fixture.read("Scratchpad/a.txt")?,
        b"post-submit local edit\n"
    );
    Ok(())
}

#[test]
fn remove_keep_local_refuses_pack_shelf_and_overlapping_apply_or_restore() -> TestResult {
    let fixture = RemoveFixture::new()?;
    let dpk_path = fixture.base.join("overlap.dpk");
    let dpk_str = dpk_path.to_string_lossy().to_string();

    // Seed a valid DPK and shelf targeting Scratchpad/a.txt before opening keep-local.
    fixture.write("Scratchpad/a.txt", b"archived edit\n")?;
    fixture.sd_json(&["change", "seed"])?;
    fixture.sd_json(&["assign", "-c", "seed", "Scratchpad/a.txt"])?;
    fixture.sd_json(&["pack", "seed", "-o", &dpk_str])?;
    let shelved = fixture.sd_json(&["shelf", "save", "seed"])?;
    let shelf_id = shelved[0]["id"].as_str().ok_or("shelf id")?.to_owned();

    let local_bytes = b"precious local notes\n";
    fixture.write("Scratchpad/a.txt", local_bytes)?;
    fixture.sd_json(&["remove", "-k", "-c", "scratch", "Scratchpad/a.txt"])?;

    let bad_dpk = fixture.base.join("should-not-exist.dpk");
    let bad_dpk_str = bad_dpk.to_string_lossy().to_string();
    let (_, err) = fixture.sd_fail(&["pack", "scratch", "-o", &bad_dpk_str])?;
    assert!(
        err.to_lowercase().contains("untrack") || err.to_lowercase().contains("keep-local"),
        "{err}"
    );
    assert!(!bad_dpk.exists());

    let (_, err) = fixture.sd_fail(&["shelf", "save", "scratch"])?;
    assert!(
        err.to_lowercase().contains("untrack") || err.to_lowercase().contains("keep-local"),
        "{err}"
    );

    for apply_args in [
        vec!["apply", &dpk_str],
        vec!["apply", "-f", &dpk_str],
        vec!["shelf", "restore", &shelf_id],
        vec!["shelf", "restore", "-f", &shelf_id],
    ] {
        let (_, err) = fixture.sd_fail(&apply_args)?;
        assert!(
            err.to_lowercase().contains("untrack") || err.to_lowercase().contains("keep-local"),
            "args={apply_args:?} err={err}"
        );
        assert_eq!(fixture.read("Scratchpad/a.txt")?, local_bytes);
    }
    Ok(())
}
