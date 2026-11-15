use super::super::{run_config_command, CliOutput, INVALID_INPUT_EXIT_CODE};
use super::TestRepository;
use crate::test_support::Required;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Instant;

fn run_config_error(repo_root: &Path, args: &[&str]) -> CliOutput {
    let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    run_config_command(&args, repo_root, Instant::now())
}

fn parse_config_error(output: CliOutput) -> Value {
    assert_eq!(
        output.exit_code, INVALID_INPUT_EXIT_CODE,
        "config command output: {}",
        output.stdout
    );

    let mut value: Value =
        serde_json::from_str(&output.stdout).required("config command output must be JSON");
    assert!(
        value["timingMs"].is_number(),
        "timingMs must be numeric: {value}"
    );
    value
        .as_object_mut()
        .required("config command output must be an object")
        .remove("timingMs");
    value
}

#[test]
fn config_get_usage_envelope_matches_typescript() {
    let repository = TestRepository::new();
    let repository_root = repository.path.clone();
    let output = run_config_error(repository_root.as_path(), &["get"]);
    drop(repository);
    let actual = parse_config_error(output);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "Usage: config get <key> [-p|-e] [-g]",
        }),
        "config get usage envelope must match TypeScript"
    );
}

#[test]
fn repo_defaults_profile_list_usage_envelope_matches_typescript() {
    let repository = TestRepository::new();
    let repository_root = repository.path.clone();
    let output = run_config_error(repository_root.as_path(), &["repo-defaults", "-p"]);
    drop(repository);
    let actual = parse_config_error(output);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "Usage: config repo-defaults list -p",
        }),
        "repo-defaults list usage envelope must match TypeScript"
    );
}

#[test]
fn repo_defaults_scope_envelope_matches_typescript() {
    let repository = TestRepository::new();
    let repository_root = repository.path.clone();
    let output = run_config_error(repository_root.as_path(), &["repo-defaults", "list"]);
    drop(repository);
    let actual = parse_config_error(output);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "soda: repo defaults are stored in profile config.",
            "hint": "Use -p with `sd config repo-defaults`.",
        }),
        "repo-defaults profile-scope envelope must match TypeScript"
    );
}
