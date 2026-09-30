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

fn normalized_schema(text: &str) -> Value {
    let mut value = serde_json::from_str::<Value>(text).expect("schema output must be JSON");
    let object = value
        .as_object_mut()
        .expect("schema output must be an object");
    object.remove("cliVersion");
    object.remove("timingMs");
    value
}

#[test]
fn schema_catalog_matches_typescript() {
    for args in [
        vec!["schema"],
        vec!["schema", "-s"],
        vec!["schema", "status"],
        vec!["schema", "shelf", "restore"],
    ] {
        let expected = invoke_typescript(&args);
        let actual = invoke_rust(&args);

        assert_eq!(actual.status, expected.status, "exit code for {args:?}");
        assert_eq!(
            normalized_schema(&actual.stdout),
            normalized_schema(&expected.stdout),
            "schema stdout for {args:?}"
        );
        assert_eq!(actual.stderr, expected.stderr, "stderr for {args:?}");
    }
}
