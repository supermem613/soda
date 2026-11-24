use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use soda_rs::{sidequest_fold, sidequest_lifecycle, sidequest_start};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const DISABLED_ERROR: &str = "soda: sidequests are disabled in this repo.";
const DISABLED_HINT: &str = "Run 'sd config set sidequest.enabled true' to enable them.";

struct Fixture {
    root: PathBuf,
    repo: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> TestResult<Self> {
        let root =
            std::env::temp_dir().join(format!("soda-sq-disabled-{label}-{}", Uuid::new_v4()));
        let origin_remote = root.join("origin.git");
        let repo = root.join("repo");
        let home = root.join("home");
        fs::create_dir_all(&home)?;
        fs::write(
            home.join("gitconfig"),
            b"[core]\n\tautocrlf = false\n[user]\n\tname = Soda Test\n\temail = soda-test@example.invalid\n",
        )?;

        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let remote_repo = Repository::init_opts(&origin_remote, &options)?;
        {
            let mut config = remote_repo.config()?;
            config.set_bool("core.autocrlf", false)?;
            config.set_str("user.name", "Soda Test")?;
            config.set_str("user.email", "soda-test@example.invalid")?;
        }
        fs::write(origin_remote.join("README.md"), b"baseline\n")?;
        {
            let mut index = remote_repo.index()?;
            index.add_all(["*"], IndexAddOption::DEFAULT, None)?;
            index.write()?;
            let tree_id = index.write_tree()?;
            let tree = remote_repo.find_tree(tree_id)?;
            let sig = Signature::now("Soda Test", "soda-test@example.invalid")?;
            remote_repo.commit(Some("HEAD"), &sig, &sig, "baseline", &tree, &[])?;
        }

        let fixture = Self {
            root: root.clone(),
            repo: repo.clone(),
            home,
        };
        fixture.cli(
            &root,
            &[
                "clone",
                origin_remote.to_str().ok_or("non-utf8 remote path")?,
                repo.to_str().ok_or("non-utf8 repo path")?,
            ],
        )?;
        Ok(fixture)
    }

    fn output(&self, cwd: &Path, args: &[&str]) -> TestResult<(Option<i32>, Value)> {
        let output = Command::new(env!("CARGO_BIN_EXE_sd"))
            .current_dir(cwd)
            .arg("--home")
            .arg(&self.home)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.home)
            .env("GIT_CONFIG_GLOBAL", self.home.join("gitconfig"))
            .env("GIT_CONFIG_SYSTEM", self.home.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()?;
        let value: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
            format!(
                "invalid json for {args:?}: {error}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        })?;
        Ok((output.status.code(), value))
    }

    fn cli(&self, cwd: &Path, args: &[&str]) -> TestResult<Value> {
        let (code, value) = self.output(cwd, args)?;
        assert_eq!(code, Some(0), "expected success for {args:?}: {value}");
        assert_eq!(value["ok"], Value::Bool(true), "{args:?}: {value}");
        Ok(value)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn assert_disabled_block(code: Option<i32>, value: &Value, expected_command: &str) {
    assert_eq!(code, Some(1), "expected exit 1: {value}");
    assert_eq!(value["ok"], Value::Bool(false), "{value}");
    assert_eq!(
        value["command"],
        Value::String(expected_command.to_owned()),
        "{value}"
    );
    assert_eq!(
        value["error"],
        Value::String(DISABLED_ERROR.to_owned()),
        "{value}"
    );
    assert_eq!(
        value["hint"],
        Value::String(DISABLED_HINT.to_owned()),
        "{value}"
    );
    assert_eq!(value["detail"]["enabled"], Value::Bool(false), "{value}");
}

#[test]
fn sidequest_disabled_blocks_state_advancing_mutations() -> TestResult {
    let fixture = Fixture::new("mutations")?;

    // Disable sidequests in workspace config before any sidequest exists.
    fixture.cli(
        &fixture.repo,
        &["config", "set", "sidequest.enabled", "false"],
    )?;

    let (code, start_blocked) = fixture.output(
        &fixture.repo,
        &["sidequest", "start", "blocked-sq", "-s", "off"],
    )?;
    assert_disabled_block(code, &start_blocked, "sidequest");

    // Library-level start must also enforce sidequest.enabled = false.
    let lib_start_err = sidequest_start::run(
        &[
            "start".into(),
            "blocked-lib".into(),
            "-s".into(),
            "off".into(),
        ],
        &fixture.repo,
        &fixture.home,
    )
    .expect_err("sidequest_start::run must fail when sidequest.enabled is false");
    assert!(
        lib_start_err
            .to_string()
            .contains("sidequests are disabled"),
        "unexpected error: {lib_start_err}"
    );

    // Enable, create a sidequest, then disable again.
    fixture.cli(
        &fixture.repo,
        &["config", "set", "sidequest.enabled", "true"],
    )?;
    let started = fixture.cli(
        &fixture.repo,
        &["sidequest", "start", "existing-sq", "-s", "off"],
    )?;
    let sq_path = PathBuf::from(
        started["data"][0]["path"]
            .as_str()
            .ok_or("missing sidequest path")?,
    );
    fixture.cli(
        &fixture.repo,
        &["config", "set", "sidequest.enabled", "false"],
    )?;

    // Repository policy must resolve to false from inside the sidequest worktree too.
    let inside_cfg = fixture.cli(&sq_path, &["config", "get", "sidequest.enabled"])?;
    assert_eq!(
        inside_cfg["data"][0]["value"],
        Value::String("false".to_owned())
    );

    // Blocked mutations from main repo and from inside sidequest worktree.
    for (cwd, args) in [
        (
            fixture.repo.as_path(),
            &["sidequest", "start", "second-sq", "-s", "off"][..],
        ),
        (
            sq_path.as_path(),
            &["sidequest", "start", "nested-sq", "-s", "off"][..],
        ),
        (
            fixture.repo.as_path(),
            &["sidequest", "finish", "existing-sq"][..],
        ),
        (
            fixture.repo.as_path(),
            &["sidequest", "finish", "existing-sq", "-n"][..],
        ),
        (
            sq_path.as_path(),
            &["sidequest", "finish", "existing-sq"][..],
        ),
        (
            fixture.repo.as_path(),
            &["sidequest", "refresh", "existing-sq"][..],
        ),
        (
            sq_path.as_path(),
            &["sidequest", "refresh", "existing-sq"][..],
        ),
        (
            fixture.repo.as_path(),
            &["sidequest", "recover", "existing-sq", "-t", "HEAD"][..],
        ),
        (
            sq_path.as_path(),
            &["sidequest", "recover", "existing-sq", "-t", "HEAD"][..],
        ),
    ] {
        let (code, response) = fixture.output(cwd, args)?;
        assert_disabled_block(code, &response, "sidequest");
    }

    // Library-level fold and recover must also refuse.
    let fold_err = sidequest_fold::run(
        &["finish".into(), "existing-sq".into()],
        Some(&fixture.repo),
        &fixture.home,
    )
    .expect_err("sidequest_fold::run finish must fail when disabled");
    assert!(
        fold_err.to_string().contains("sidequests are disabled"),
        "unexpected fold error: {fold_err}"
    );
    let recover_err = sidequest_lifecycle::run(
        &[
            "recover".into(),
            "existing-sq".into(),
            "-t".into(),
            "HEAD".into(),
        ],
        Some(&fixture.repo),
        &fixture.home,
    )
    .expect_err("sidequest_lifecycle::run recover must fail when disabled");
    assert!(
        recover_err.to_string().contains("sidequests are disabled"),
        "unexpected recover error: {recover_err}"
    );

    Ok(())
}

#[test]
fn sidequest_disabled_allows_reads_and_cleanup_with_enabled_false() -> TestResult {
    let fixture = Fixture::new("reads-cleanup")?;
    fixture.cli(
        &fixture.repo,
        &["config", "set", "sidequest.enabled", "false"],
    )?;

    // Empty list includes enabled: false.
    let empty_list = fixture.cli(&fixture.repo, &["sidequest", "list"])?;
    assert_eq!(
        empty_list["data"][0]["enabled"],
        Value::Bool(false),
        "{empty_list}"
    );

    // Read error preserves error envelope and adds detail.enabled = false.
    let (code, missing_path) =
        fixture.output(&fixture.repo, &["sidequest", "path", "missing-sq"])?;
    assert_eq!(code, Some(1), "{missing_path}");
    assert_eq!(missing_path["ok"], Value::Bool(false), "{missing_path}");
    assert_eq!(
        missing_path["detail"]["enabled"],
        Value::Bool(false),
        "{missing_path}"
    );

    // Enable, start one sidequest, then disable again.
    fixture.cli(
        &fixture.repo,
        &["config", "set", "sidequest.enabled", "true"],
    )?;
    fixture.cli(
        &fixture.repo,
        &["sidequest", "start", "cleanup-sq", "-s", "off"],
    )?;
    fixture.cli(
        &fixture.repo,
        &["config", "set", "sidequest.enabled", "false"],
    )?;

    let list = fixture.cli(&fixture.repo, &["sidequest", "list"])?;
    assert_eq!(
        list["data"][0]["name"],
        Value::String("cleanup-sq".to_owned()),
        "{list}"
    );
    assert_eq!(list["data"][0]["enabled"], Value::Bool(false), "{list}");

    let path = fixture.cli(&fixture.repo, &["sidequest", "path", "cleanup-sq"])?;
    assert_eq!(path["data"]["enabled"], Value::Bool(false), "{path}");

    let status = fixture.cli(&fixture.repo, &["sidequest", "status", "cleanup-sq"])?;
    assert_eq!(status["data"][0]["enabled"], Value::Bool(false), "{status}");

    let diagnose = fixture.cli(&fixture.repo, &["sidequest", "diagnose", "cleanup-sq"])?;
    assert_eq!(
        diagnose["data"][0]["enabled"],
        Value::Bool(false),
        "{diagnose}"
    );

    let metadata = fixture.cli(
        &fixture.repo,
        &["sidequest", "metadata", "cleanup-sq", "-p", "owner=test"],
    )?;
    assert_eq!(
        metadata["data"]["enabled"],
        Value::Bool(false),
        "{metadata}"
    );

    let history = fixture.cli(&fixture.repo, &["sidequest", "history"])?;
    assert_eq!(
        history["data"][0]["enabled"],
        Value::Bool(false),
        "{history}"
    );

    let closed = fixture.cli(&fixture.repo, &["sidequest", "close", "cleanup-sq"])?;
    assert_eq!(closed["data"]["enabled"], Value::Bool(false), "{closed}");

    let abandoned = fixture.cli(&fixture.repo, &["sidequest", "abandon", "cleanup-sq"])?;
    assert_eq!(
        abandoned["data"]["enabled"],
        Value::Bool(false),
        "{abandoned}"
    );

    let reclaimed = fixture.cli(&fixture.repo, &["sidequest", "reclaim"])?;
    assert_eq!(
        reclaimed["data"][0]["enabled"],
        Value::Bool(false),
        "{reclaimed}"
    );

    // Re-enabling allows starting a new sidequest.
    fixture.cli(
        &fixture.repo,
        &["config", "set", "sidequest.enabled", "true"],
    )?;
    let started = fixture.cli(
        &fixture.repo,
        &["sidequest", "start", "reenabled-sq", "-s", "off"],
    )?;
    assert_eq!(
        started["data"][0]["name"],
        Value::String("reenabled-sq".to_owned()),
        "{started}"
    );
    assert!(
        started["data"][0].get("enabled").is_none(),
        "enabled sidequest response must not include disabled marker: {started}"
    );

    Ok(())
}

#[test]
fn sidequest_disabled_blocks_sync_inside_sidequest_but_allows_main_repo_sync() -> TestResult {
    let fixture = Fixture::new("sync")?;
    let started = fixture.cli(
        &fixture.repo,
        &["sidequest", "start", "sync-sq", "-s", "off"],
    )?;
    let sq_path = PathBuf::from(
        started["data"][0]["path"]
            .as_str()
            .ok_or("missing sidequest path")?,
    );

    fixture.cli(
        &fixture.repo,
        &["config", "set", "sidequest.enabled", "false"],
    )?;

    let (code, sq_sync) = fixture.output(&sq_path, &["sync"])?;
    assert_disabled_block(code, &sq_sync, "sync");

    // Ordinary sd sync in the main repo still succeeds when sidequests are disabled.
    let main_sync = fixture.cli(&fixture.repo, &["sync"])?;
    assert_eq!(
        main_sync["command"],
        Value::String("sync".to_owned()),
        "{main_sync}"
    );

    Ok(())
}

#[test]
fn sidequest_disabled_in_profile_config_respects_workspace_override() -> TestResult {
    let fixture = Fixture::new("profile")?;
    fixture.cli(
        &fixture.repo,
        &["config", "set", "-p", "sidequest.enabled", "false"],
    )?;

    let (code, blocked) = fixture.output(
        &fixture.repo,
        &["sidequest", "start", "profile-blocked", "-s", "off"],
    )?;
    assert_disabled_block(code, &blocked, "sidequest");

    fixture.cli(
        &fixture.repo,
        &["config", "set", "-e", "sidequest.enabled", "true"],
    )?;
    let allowed = fixture.cli(
        &fixture.repo,
        &["sidequest", "start", "profile-override", "-s", "off"],
    )?;
    assert_eq!(
        allowed["data"][0]["name"],
        Value::String("profile-override".to_owned()),
        "{allowed}"
    );

    Ok(())
}
