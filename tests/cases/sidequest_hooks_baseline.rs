use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature};
use serde_json::Value;
use uuid::Uuid;

struct OwnedRoot {
    path: PathBuf,
}

impl OwnedRoot {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("soda-{label}-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).expect("create isolated sidequest test root");
        Self { path }
    }
}

impl Drop for OwnedRoot {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.path) {
            eprintln!(
                "fixture cleanup failed for {}: {error}",
                self.path.display()
            );
        }
    }
}

fn commit_initial(origin: &Path, files: &[(&str, &[u8])]) {
    fs::create_dir_all(origin).expect("create origin repository directory");
    let mut options = RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = Repository::init_opts(origin, &options).expect("initialize origin repository");
    {
        let mut config = repository.config().expect("open origin git config");
        config
            .set_str("user.name", "Soda Sidequest Test")
            .expect("set origin user name");
        config
            .set_str("user.email", "sidequest-test@example.invalid")
            .expect("set origin user email");
        config
            .set_bool("core.autocrlf", false)
            .expect("disable origin autocrlf");
    }

    for (relative, contents) in files {
        let path = origin.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create initial file parent");
        }
        fs::write(path, contents).expect("write initial repository file");
    }
    fs::create_dir_all(origin.join(".husky").join("_"))
        .expect("create husky managed hooks directory");

    let mut index = repository.index().expect("open origin index");
    index
        .add_all(["*"], IndexAddOption::DEFAULT, None)
        .expect("stage initial repository files");
    index.write().expect("write origin index");
    let tree = repository
        .find_tree(index.write_tree().expect("write origin tree"))
        .expect("find origin tree");
    let signature = Signature::now("Soda Sidequest Test", "sidequest-test@example.invalid")
        .expect("create origin commit signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("commit origin baseline");
}

fn isolated_environment(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let home = root.join("home");
    fs::create_dir_all(&home).expect("create isolated home");
    let empty_config = home.join("empty.gitconfig");
    fs::write(&empty_config, "").expect("create empty isolated git config");
    let sidequests_root = root.join("sidequests");
    fs::create_dir_all(&sidequests_root).expect("create isolated sidequests root");
    let sd_config_dir = home.join(".sd");
    fs::create_dir_all(&sd_config_dir).expect("create isolated .sd config directory");
    for registry_file in ["sidequests.json", "sidequests.json.lock"] {
        let path = sd_config_dir.join(registry_file);
        if path.exists() {
            fs::remove_file(&path).expect("clear isolated sidequest registry");
        }
    }
    let sd_config = serde_json::json!({
        "version": 1,
        "sidequest": {
            "root": sidequests_root.to_string_lossy()
        }
    });
    fs::write(
        sd_config_dir.join("config.json"),
        serde_json::to_vec(&sd_config).expect("serialize isolated sidequest config"),
    )
    .expect("write isolated sidequest config");
    (home, empty_config, sidequests_root)
}

fn sd(root: &Path, home: &Path, empty_config: &Path, args: &[&str]) -> Output {
    let args: Vec<String> = std::iter::once("-g".to_owned())
        .chain(std::iter::once(format!("profile.home={}", home.display())))
        .chain(args.iter().map(|arg| (*arg).to_owned()))
        .collect();
    let mut command = Command::new(env!("CARGO_BIN_EXE_sd"));
    command
        .current_dir(root)
        .args(&args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("LOCALAPPDATA", home)
        .env("GIT_CONFIG_GLOBAL", empty_config)
        .env("GIT_CONFIG_SYSTEM", empty_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH");
    command.output().expect("run isolated sd command")
}

fn response(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON output: {error}\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn successful(root: &Path, home: &Path, empty_config: &Path, args: &[&str]) -> Value {
    let output = sd(root, home, empty_config, args);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{args:?} failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let value = response(&output);
    assert_eq!(value["ok"], true, "{args:?}: {value}");
    value
}

fn hooks_path(root: &Path) -> String {
    Repository::open(root)
        .expect("open origin repository")
        .config()
        .expect("open origin config")
        .get_string("core.hooksPath")
        .expect("read shared core.hooksPath")
}

fn set_hooks_path(root: &Path, value: &str) {
    Repository::open(root)
        .expect("open origin repository")
        .config()
        .expect("open origin config")
        .set_str("core.hooksPath", value)
        .expect("set shared core.hooksPath");
}

fn sidequest_path(started: &Value) -> PathBuf {
    PathBuf::from(
        started["data"][0]["path"]
            .as_str()
            .expect("sidequest start data path"),
    )
}

fn write_fake_pnpm(root: &Path) -> PathBuf {
    let bin = root.join("fake-bin");
    fs::create_dir_all(&bin).expect("create fake pnpm directory");
    if cfg!(windows) {
        fs::write(
            bin.join("pnpm.cmd"),
            b"@echo off\r\ngit config core.hooksPath .husky/_\r\nexit /b 0\r\n",
        )
        .expect("write fake pnpm.cmd");
    } else {
        let executable = bin.join("pnpm");
        fs::write(
            &executable,
            b"#!/bin/sh\ngit config core.hooksPath .husky/_\nexit 0\n",
        )
        .expect("write fake pnpm");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
                .expect("make fake pnpm executable");
        }
    }
    bin
}

fn resolve_tool_directory(windows_name: &str, unix_name: &str) -> PathBuf {
    #[cfg(windows)]
    let output = Command::new("where.exe")
        .arg(windows_name)
        .output()
        .expect("resolve tool via where.exe");
    #[cfg(not(windows))]
    let output = Command::new("which")
        .arg(unix_name)
        .output()
        .expect("resolve tool via which");
    let _ = (windows_name, unix_name);
    assert!(
        output.status.success(),
        "required tool executable is missing from PATH"
    );
    let executable = String::from_utf8(output.stdout)
        .expect("UTF-8 tool path")
        .lines()
        .next()
        .expect("tool path line")
        .trim()
        .to_owned();
    PathBuf::from(executable)
        .parent()
        .expect("tool parent dir")
        .to_path_buf()
}

fn add_fake_pnpm_to_path(bin: &Path) -> std::ffi::OsString {
    let mut entries = vec![bin.to_path_buf(), resolve_tool_directory("git.exe", "git")];
    #[cfg(windows)]
    {
        entries.push(resolve_tool_directory("cmd.exe", "sh"));
    }
    #[cfg(not(windows))]
    {
        entries.push(PathBuf::from("/usr/bin"));
        entries.push(PathBuf::from("/bin"));
    }
    std::env::join_paths(entries).expect("join fake pnpm PATH")
}

fn sd_with_path(
    root: &Path,
    home: &Path,
    empty_config: &Path,
    path: &std::ffi::OsStr,
    args: &[&str],
) -> Output {
    let args: Vec<String> = std::iter::once("-g".to_owned())
        .chain(std::iter::once(format!("profile.home={}", home.display())))
        .chain(args.iter().map(|arg| (*arg).to_owned()))
        .collect();
    let mut command = Command::new(env!("CARGO_BIN_EXE_sd"));
    command
        .current_dir(root)
        .args(&args)
        .env("PATH", path)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("LOCALAPPDATA", home)
        .env("GIT_CONFIG_GLOBAL", empty_config)
        .env("GIT_CONFIG_SYSTEM", empty_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH");
    command.output().expect("run sd command with fake pnpm")
}

#[test]
fn sidequest_setup_preserves_managed_hooks_path() {
    let owned = OwnedRoot::new("sidequest-hooks-preserve");
    let origin = owned.path.join("origin");
    let (home, empty_config, sidequests_root) = isolated_environment(&owned.path);

    commit_initial(
        &origin,
        &[
            ("package.json", br#"{}"#),
            ("pnpm-lock.yaml", b"lockfileVersion: '9.0'\n"),
        ],
    );
    successful(&origin, &home, &empty_config, &["init"]);

    let origin_status = successful(&origin, &home, &empty_config, &["hooks", "status"]);
    assert_eq!(origin_status["data"]["healthy"], true, "{origin_status}");
    assert_eq!(origin_status["data"]["isManaged"], true, "{origin_status}");
    let managed_hooks_path = hooks_path(&origin);

    let fake_bin = write_fake_pnpm(&owned.path);
    let isolated_path = add_fake_pnpm_to_path(&fake_bin);
    let sidequests_root_arg = sidequests_root.to_string_lossy().into_owned();
    let started_output = sd_with_path(
        &origin,
        &home,
        &empty_config,
        &isolated_path,
        &[
            "sidequest",
            "start",
            "husky-setup",
            "-l",
            sidequests_root_arg.as_str(),
        ],
    );
    assert_eq!(
        started_output.status.code(),
        Some(0),
        "sidequest start failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&started_output.stdout),
        String::from_utf8_lossy(&started_output.stderr)
    );
    let started = response(&started_output);
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(
        started["data"][0]["bootstrapStatus"], "installed",
        "{started}"
    );

    assert_eq!(
        hooks_path(&origin),
        managed_hooks_path,
        "pnpm install changed the shared core.hooksPath"
    );

    let sidequest = sidequest_path(&started);
    successful(&sidequest, &home, &empty_config, &["status"]);
    let final_status = successful(&origin, &home, &empty_config, &["hooks", "status"]);
    assert_eq!(final_status["data"]["healthy"], true, "{final_status}");
    assert_eq!(final_status["data"]["protected"], true, "{final_status}");
}

#[test]
fn sibling_can_refresh_and_finish_after_batch_prunes_first_hook_owner() {
    let owned = OwnedRoot::new("sibling-hooks");
    let origin = owned.path.join("origin");
    let (home, empty_config, _) = isolated_environment(&owned.path);
    let run =
        |cwd: &Path, args: &[&str]| successful(cwd, &home, &empty_config, args)["data"].take();
    commit_initial(&origin, &[("shared.txt", b"base\n")]);
    run(&origin, &["init"]);
    let start = |name| {
        let started = run(&origin, &["sidequest", "start", name, "-s", "off"]);
        PathBuf::from(started[0]["path"].as_str().expect("child path"))
    };
    let alpha = start("alpha");
    run(
        &origin,
        &["config", "set", "sidequest.finishMode", "preserve"],
    );
    let beta = start("beta");

    // The first write in each child adopts the shared hook configuration.
    for (child, text) in [(&alpha, "alpha\n"), (&beta, "beta\n")] {
        fs::write(child.join("shared.txt"), text).expect("edit shared file");
        run(child, &["submit", "-d", text.trim()]);
    }
    let batch = run(&origin, &["sidequest", "finish", "-a"]);
    assert_eq!(batch[0]["cleanup"], "pruned", "{batch}");
    assert_eq!(batch[1]["status"], "needs-refresh", "{batch}");

    let refresh = run(&origin, &["sidequest", "refresh", "beta"]);
    assert_eq!(refresh["status"], "conflicted", "{refresh}");
    assert_eq!(run(&beta, &["hooks", "status"])["protected"], true);
    run(&beta, &["resolve", "shared.txt", "-r", "mine"]);
    let resumed = run(&beta, &["continue"]);
    let landed = run(&origin, &["sidequest", "finish", "beta"]);
    assert_eq!(landed[0]["finishMode"], "preserve");
    assert_eq!(landed[0]["commit"], resumed[0]["tip"]);
    assert_eq!(
        fs::read(origin.join("shared.txt")).expect("landed"),
        b"beta\n"
    );
    assert_eq!(run(&origin, &["hooks", "status"])["protected"], true);
}

#[test]
fn diverged_baselines_allow_hooks_status_doctor_and_finish() {
    let owned = OwnedRoot::new("sidequest-diverged-baselines");
    let origin = owned.path.join("origin");
    let (home, empty_config, sidequests_root) = isolated_environment(&owned.path);

    commit_initial(&origin, &[("README.md", b"baseline\n")]);
    successful(&origin, &home, &empty_config, &["init"]);
    let sidequests_root_arg = sidequests_root.to_string_lossy().into_owned();
    let started = successful(
        &origin,
        &home,
        &empty_config,
        &[
            "sidequest",
            "start",
            "diverged",
            "-l",
            sidequests_root_arg.as_str(),
            "-s",
            "off",
        ],
    );
    assert_eq!(started["data"][0]["bootstrapStatus"], "skipped");
    let sidequest = sidequest_path(&started);

    set_hooks_path(&origin, ".husky/_");
    let probe = successful(&sidequest, &home, &empty_config, &["change", "probe"]);
    assert_eq!(probe["ok"], true, "{probe}");

    let hooks_status_output = sd(&origin, &home, &empty_config, &["hooks", "status"]);
    assert_eq!(
        hooks_status_output.status.code(),
        Some(0),
        "hooks status failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&hooks_status_output.stdout),
        String::from_utf8_lossy(&hooks_status_output.stderr)
    );
    let hooks_status = response(&hooks_status_output);
    assert_eq!(hooks_status["ok"], true, "{hooks_status}");
    assert_eq!(hooks_status["data"]["healthy"], false, "{hooks_status}");
    assert_eq!(hooks_status["data"]["protected"], false, "{hooks_status}");
    assert_eq!(
        hooks_status["data"]["summary"], "hooks-path-contention",
        "{hooks_status}"
    );

    let doctor_output = sd(&origin, &home, &empty_config, &["doctor"]);
    assert_eq!(
        doctor_output.status.code(),
        Some(1),
        "doctor unexpectedly succeeded\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&doctor_output.stdout),
        String::from_utf8_lossy(&doctor_output.stderr)
    );
    let doctor_stdout = String::from_utf8_lossy(&doctor_output.stdout);
    assert!(
        !doctor_stdout
            .contains("shared managed hooks do not have matching authenticated fresh baselines"),
        "doctor retained the git-interlock divergence diagnostic: {doctor_stdout}"
    );

    let finish_output = sd(
        &origin,
        &home,
        &empty_config,
        &["sidequest", "finish", "diverged"],
    );
    assert_eq!(
        finish_output.status.code(),
        Some(0),
        "sidequest finish failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&finish_output.stdout),
        String::from_utf8_lossy(&finish_output.stderr)
    );
    let finished = response(&finish_output);
    assert_eq!(finished["ok"], true, "{finished}");
    assert_eq!(finished["data"][0]["status"], "finished", "{finished}");
    assert!(
        !sidequest.exists(),
        "finished sidequest directory remains: {}",
        sidequest.display()
    );

    let final_status = successful(&origin, &home, &empty_config, &["hooks", "status"]);
    assert_eq!(final_status["data"]["healthy"], true, "{final_status}");
    assert_eq!(final_status["data"]["isManaged"], true, "{final_status}");
}

fn git_hooks_entries(root: &Path) -> Vec<String> {
    let hooks = root.join(".sd").join("git-hooks");
    let mut entries = fs::read_dir(&hooks)
        .expect("read managed git hooks entries")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    entries.sort();
    entries
}

#[test]
fn journal_is_read_only_when_interlock_is_broken() {
    let owned = OwnedRoot::new("journal-read-only");
    let origin = owned.path.join("origin");
    let (home, empty_config, _sidequests_root) = isolated_environment(&owned.path);

    commit_initial(&origin, &[("README.md", b"baseline\n")]);
    successful(&origin, &home, &empty_config, &["init"]);
    successful(&origin, &home, &empty_config, &["status"]);

    let meta = origin.join(".sd").join("git-hooks-meta.json");
    fs::remove_file(&meta).expect("break git interlock provenance");
    let config_path = origin.join(".git").join("config");
    let config_before = fs::read(&config_path).expect("record shared git config bytes");
    let entries_before = git_hooks_entries(&origin);

    let journal_output = sd(&origin, &home, &empty_config, &["journal", "-m", "20"]);
    assert_eq!(
        journal_output.status.code(),
        Some(0),
        "journal failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&journal_output.stdout),
        String::from_utf8_lossy(&journal_output.stderr)
    );
    let journal = response(&journal_output);
    assert_eq!(journal["ok"], true, "{journal}");
    assert!(
        journal["data"]["count"].as_u64().unwrap_or_default() >= 1,
        "{journal}"
    );

    assert_eq!(
        fs::read(&config_path).expect("read shared git config after journal"),
        config_before,
        "journal mutated .git/config"
    );
    assert!(
        !meta.exists(),
        "journal recreated missing git-hooks-meta.json"
    );
    assert_eq!(
        git_hooks_entries(&origin),
        entries_before,
        "journal mutated .sd/git-hooks entries"
    );
}

#[test]
fn sidequest_commands_are_captured_in_journal() {
    let owned = OwnedRoot::new("sidequest-journal");
    let origin = owned.path.join("origin");
    let (home, empty_config, _sidequests_root) = isolated_environment(&owned.path);

    commit_initial(&origin, &[("README.md", b"baseline\n")]);
    successful(&origin, &home, &empty_config, &["init"]);

    successful(&origin, &home, &empty_config, &["sidequest", "list"]);
    let failed = sd(
        &origin,
        &home,
        &empty_config,
        &["sidequest", "finish", "nonexistent-sidequest"],
    );
    assert_ne!(
        failed.status.code(),
        Some(0),
        "nonexistent sidequest unexpectedly succeeded"
    );

    let journal_output = sd(
        &origin,
        &home,
        &empty_config,
        &["journal", "-v", "sidequest", "-m", "20"],
    );
    assert_eq!(
        journal_output.status.code(),
        Some(0),
        "sidequest journal failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&journal_output.stdout),
        String::from_utf8_lossy(&journal_output.stderr)
    );
    let journal = response(&journal_output);
    assert_eq!(journal["ok"], true, "{journal}");
    assert!(
        journal["data"]["count"].as_u64().unwrap_or_default() >= 2,
        "{journal}"
    );
    let operations = journal["data"]["operations"]
        .as_array()
        .expect("journal operations array");
    assert!(
        operations.iter().any(|operation| {
            operation["command"] == "sidequest" && operation["status"] == "ok"
        }),
        "missing succeeded sidequest journal operation: {journal}"
    );
    assert!(
        operations.iter().any(|operation| {
            operation["command"] == "sidequest" && operation["status"] == "error"
        }),
        "missing failed sidequest journal operation: {journal}"
    );
}
