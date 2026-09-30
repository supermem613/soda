use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Invocation {
    status: i32,
    stdout: String,
    stderr: String,
}

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("rust crate must be inside the repository")
        .to_path_buf()
}

fn invoke_typescript(args: &[&str]) -> Invocation {
    let root = repository_root();
    let output = Command::new("node")
        .arg(root.join("dist").join("bundle").join("cli.js"))
        .args(args)
        .current_dir(&root)
        .output()
        .expect("run TypeScript sd");
    invocation(output)
}

fn invoke_rust(args: &[&str]) -> Invocation {
    let root = repository_root();
    let output = Command::new(env!("CARGO_BIN_EXE_sd"))
        .args(args)
        .current_dir(root)
        .output()
        .expect("run Rust sd");
    invocation(output)
}

fn invocation(output: Output) -> Invocation {
    Invocation {
        status: output.status.code().expect("sd must exit normally"),
        stdout: String::from_utf8(output.stdout).expect("stdout must be UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("stderr must be UTF-8"),
    }
}

fn normalized_stream(text: &str) -> Value {
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            if let Some(object) = value.as_object_mut() {
                object.remove("timingMs");
            }
            value
        }
        Err(_) => Value::String(text.to_owned()),
    }
}

fn assert_contract(args: &[&str]) {
    let expected = invoke_typescript(args);
    let actual = invoke_rust(args);

    assert_eq!(actual.status, expected.status, "exit code for {args:?}");
    assert_eq!(
        normalized_stream(&actual.stdout),
        normalized_stream(&expected.stdout),
        "stdout for {args:?}"
    );
    assert_eq!(
        normalized_stream(&actual.stderr),
        normalized_stream(&expected.stderr),
        "stderr for {args:?}"
    );
}

fn assert_supported_help(command: &str) {
    let args = [command, "-h"];
    let expected = invoke_typescript(&args);
    let actual = invoke_rust(&args);
    let usage = format!("Usage: sd {command}");

    assert_eq!(
        expected.status, 0,
        "TypeScript help exit code for {command}"
    );
    assert_eq!(
        actual.status, expected.status,
        "Rust help exit code for {command}"
    );
    assert!(
        expected.stdout.is_empty(),
        "TypeScript stdout for {command}"
    );
    assert!(actual.stdout.is_empty(), "Rust stdout for {command}");
    assert!(
        expected.stderr.contains(&usage),
        "TypeScript help for {command}"
    );
    assert!(actual.stderr.contains(&usage), "Rust help for {command}");
}

#[test]
fn public_command_inventory_matches_typescript() {
    for command in ["abort", "continue"] {
        assert_supported_help(command);
    }
    for args in [vec!["reopen"], vec!["reopen", "-h"]] {
        assert_contract(&args);
    }
}
