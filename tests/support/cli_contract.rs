use crate::support::native_cli;
use git2::{Repository, RepositoryInitOptions, Signature, Time};
use serde::Deserialize;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Deserialize)]
struct Reference {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    group: String,
    args: Vec<String>,
    #[serde(rename = "exitCode")]
    exit_code: i32,
    stdout: String,
    stderr: String,
}

#[derive(Deserialize)]
struct ReferencePaths {
    cwd: String,
    home: String,
}

struct Fixture(PathBuf);

impl Fixture {
    fn new(requires_repo: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().join(format!(
            "soda-cli-contract-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&base).expect("create isolated CLI fixture");
        fs::create_dir(base.join("home")).expect("create isolated CLI home");
        fs::create_dir(base.join("repo")).expect("create isolated CLI cwd");
        fs::write(base.join("home").join("empty.gitconfig"), "")
            .expect("write isolated Git config");
        if requires_repo {
            let repository = Repository::init_opts(
                base.join("repo"),
                RepositoryInitOptions::new().initial_head("main"),
            )
            .expect("initialize CLI fixture repository");
            let mut config = repository.config().expect("open CLI fixture configuration");
            config
                .set_str("user.name", "Soda Contract")
                .expect("set fixture name");
            config
                .set_str("user.email", "soda-contract@example.invalid")
                .expect("set fixture email");
            config
                .set_str("core.autocrlf", "false")
                .expect("set fixture checkout form");
            let tree_id = repository
                .index()
                .expect("open fixture index")
                .write_tree()
                .expect("write fixture tree");
            let tree = repository.find_tree(tree_id).expect("open fixture tree");
            let signature = Signature::new(
                "Soda Contract",
                "soda-contract@example.invalid",
                &Time::new(1_700_000_000, 0),
            )
            .expect("create fixture signature");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "CLI contract base",
                    &tree,
                    &[],
                )
                .expect("commit fixture base");
        }
        Self(base)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove isolated CLI fixture");
    }
}

fn normalize_paths(value: &mut Value, paths: &ReferencePaths) {
    match value {
        Value::String(text) => {
            for (path, replacement) in [
                (&paths.cwd, "<fixture-repo>"),
                (&paths.home, "<fixture-home>"),
            ] {
                *text = text
                    .replace(path, replacement)
                    .replace(&path.replace('\\', "/"), replacement);
            }
        }
        Value::Array(values) => {
            for value in values {
                normalize_paths(value, paths);
            }
        }
        Value::Object(object) => {
            for value in object.values_mut() {
                normalize_paths(value, paths);
            }
        }
        _ => {}
    }
}

fn normalized_stream(text: &str, schema: bool, paths: Option<&ReferencePaths>) -> Value {
    let normalized = native_cli::normalize_version_banners(text);
    match serde_json::from_str::<Value>(&normalized) {
        Ok(mut value) => {
            if let Some(object) = value.as_object_mut() {
                object.remove("timingMs");
                if schema {
                    object.remove("cliVersion");
                }
            }
            if let Some(paths) = paths {
                normalize_paths(&mut value, paths);
            }
            value
        }
        Err(_) => {
            let mut value = Value::String(normalized);
            if let Some(paths) = paths {
                normalize_paths(&mut value, paths);
            }
            value
        }
    }
}

pub fn assert_group(group: &str) {
    let reference: Reference = serde_json::from_str(include_str!("../fixtures/cli-reference.json"))
        .expect("parse frozen CLI reference");
    let cases = reference
        .cases
        .iter()
        .filter(|case| case.group == group)
        .collect::<Vec<_>>();
    assert!(
        !cases.is_empty(),
        "reference must execute the {group} corpus"
    );
    let requires_repo = group != "help";
    for case in cases {
        let fixture = Fixture::new(requires_repo);
        let home = fixture.0.join("home");
        let config = home.join("empty.gitconfig");
        let make_command = || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_sd"));
            command
                .current_dir(fixture.0.join("repo"))
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .env("LOCALAPPDATA", &home)
                .env("GIT_CONFIG_GLOBAL", &config)
                .env("GIT_CONFIG_SYSTEM", &config)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0");
            command
        };
        if requires_repo {
            soda_rs::lifecycle::init(&fixture.0.join("repo"), &[])
                .expect("initialize Rust CLI fixture");
        }
        let actual = make_command()
            .args(&case.args)
            .output()
            .expect("invoke Rust CLI contract");
        let actual_paths = ReferencePaths {
            cwd: fixture.0.join("repo").to_string_lossy().into_owned(),
            home: home.to_string_lossy().into_owned(),
        };
        assert_eq!(
            actual.status.code(),
            Some(case.exit_code),
            "exit code for {:?}",
            case.args
        );
        let stdout = String::from_utf8(actual.stdout).expect("CLI stdout must be UTF-8");
        let stderr = String::from_utf8(actual.stderr).expect("CLI stderr must be UTF-8");
        let expected_stdout = native_cli::expected(&case.stdout);
        let expected_stderr = native_cli::expected(&case.stderr);
        if group == "help" {
            let stdout = native_cli::normalize_version_banners(&stdout);
            let stderr = native_cli::normalize_version_banners(&stderr);
            let expected_stdout = native_cli::normalize_version_banners(&expected_stdout);
            let expected_stderr = native_cli::normalize_version_banners(&expected_stderr);
            assert_eq!(stdout, expected_stdout, "stdout for {:?}", case.args);
            assert_eq!(stderr, expected_stderr, "stderr for {:?}", case.args);
        } else {
            assert_eq!(
                normalized_stream(&stdout, group == "schema", Some(&actual_paths)),
                normalized_stream(&expected_stdout, group == "schema", None),
                "stdout for {:?}",
                case.args
            );
            assert_eq!(
                normalized_stream(&stderr, false, Some(&actual_paths)),
                normalized_stream(&expected_stderr, false, None),
                "stderr for {:?}",
                case.args
            );
        }
    }
}
