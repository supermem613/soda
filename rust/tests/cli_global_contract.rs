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

fn normalize_text(text: &str) -> String {
    text.replace("sd v0.50.4", "sd v<version>")
        .replace("sd v0.1.0", "sd v<version>")
}

fn normalized_stream(text: &str) -> Value {
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            if let Some(object) = value.as_object_mut() {
                object.remove("timingMs");
            }
            value
        }
        Err(_) => Value::String(normalize_text(text)),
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

#[test]
fn global_help_and_usage_match_typescript() {
    for args in [
        Vec::<&str>::new(),
        vec!["-h"],
        vec!["--help"],
        vec!["help"],
        vec!["help", "status"],
        vec!["help", "not-a-command"],
        vec!["status", "-h"],
        vec!["status", "--help"],
        vec!["schema", "--nope"],
        vec!["-ztag", "status"],
        vec!["-z", "-V"],
        vec!["-Z", "-V"],
        vec!["not-a-command"],
    ] {
        assert_contract(&args);
    }
}
