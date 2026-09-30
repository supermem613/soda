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

fn invocation(output: Output) -> Invocation {
    Invocation {
        status: output.status.code().expect("sd must exit normally"),
        stdout: String::from_utf8(output.stdout).expect("stdout must be UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("stderr must be UTF-8"),
    }
}

fn invoke_typescript(args: &[String]) -> Invocation {
    let root = repository_root();
    invocation(
        Command::new("node")
            .arg(root.join("dist").join("bundle").join("cli.js"))
            .args(args)
            .current_dir(&root)
            .output()
            .expect("run TypeScript sd"),
    )
}

fn invoke_rust(args: &[String]) -> Invocation {
    let root = repository_root();
    invocation(
        Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(args)
            .current_dir(root)
            .output()
            .expect("run Rust sd"),
    )
}

#[test]
fn every_command_help_screen_matches_typescript() {
    let catalog: Value = serde_json::from_str(include_str!("../src/schema_catalog.json"))
        .expect("parse schema catalog");
    let commands = catalog["commands"]
        .as_array()
        .expect("schema commands must be an array");

    for command in commands {
        let mut args = command["path"]
            .as_array()
            .expect("command path must be an array")
            .iter()
            .map(|part| {
                part.as_str()
                    .expect("path part must be a string")
                    .to_owned()
            })
            .collect::<Vec<_>>();
        args.push("-h".to_owned());
        let expected = invoke_typescript(&args);
        let actual = invoke_rust(&args);

        assert_eq!(actual.status, expected.status, "exit code for {args:?}");
        assert_eq!(actual.stdout, expected.stdout, "stdout for {args:?}");
        assert_eq!(actual.stderr, expected.stderr, "stderr for {args:?}");
    }
}
