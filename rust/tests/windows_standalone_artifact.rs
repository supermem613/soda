#![cfg(windows)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;
use uuid::Uuid;

struct TestInstall {
    root: PathBuf,
}

impl TestInstall {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("soda standalone \u{00e9}-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).expect("standalone install directory should be created");
        Self { root }
    }

    fn binary(&self) -> PathBuf {
        self.root.join("sd.exe")
    }
}

impl Drop for TestInstall {
    fn drop(&mut self) {
        if self.root.exists() {
            fs::remove_dir_all(&self.root).expect("standalone install directory should be removed");
        }
    }
}

fn run(binary: &PathBuf, arguments: &[&str]) -> std::process::Output {
    Command::new(binary)
        .args(arguments)
        .output()
        .expect("standalone sd should start")
}

#[test]
fn standalone_windows_binary_installs_replaces_and_removes_cleanly() {
    let install = TestInstall::new();
    let source = PathBuf::from(env!("CARGO_BIN_EXE_sd"));
    let installed = install.binary();
    fs::copy(&source, &installed).expect("standalone sd should install by file copy");

    let version = run(&installed, &["-V"]);
    assert!(version.status.success(), "installed sd -V should succeed");
    assert_eq!(
        version.stdout,
        format!("sd v{}\n", env!("CARGO_PKG_VERSION")).as_bytes()
    );
    assert!(version.stderr.is_empty(), "installed sd -V should be quiet");

    let schema = run(&installed, &["schema"]);
    assert!(
        schema.status.success(),
        "installed sd schema should succeed"
    );
    assert!(
        schema.stderr.is_empty(),
        "installed sd schema should be quiet"
    );
    let schema_json: Value =
        serde_json::from_slice(&schema.stdout).expect("installed sd schema should emit JSON");
    assert_eq!(schema_json["schemaVersion"], 2);
    assert!(
        schema_json["commands"].as_array().is_some_and(|commands| {
            commands.iter().any(|command| {
                command["path"]
                    .as_array()
                    .is_some_and(|path| path == &[Value::String("status".to_owned())])
            })
        }),
        "installed sd schema should expose the public status command"
    );

    let replacement = install.root.join("sd.next.exe");
    let previous = install.root.join("sd.previous.exe");
    fs::copy(&source, &replacement).expect("replacement sd should be staged");
    fs::rename(&installed, &previous).expect("exited sd should release its installed file");
    fs::rename(&replacement, &installed).expect("replacement sd should become active");

    let replaced_version = run(&installed, &["-V"]);
    assert!(
        replaced_version.status.success(),
        "replaced sd -V should succeed"
    );
    assert_eq!(
        replaced_version.stdout,
        format!("sd v{}\n", env!("CARGO_PKG_VERSION")).as_bytes()
    );
    fs::remove_file(&previous).expect("previous sd should be removable after replacement");
    fs::remove_file(&installed).expect("installed sd should be removable after exit");
    assert!(
        !installed.exists(),
        "standalone uninstall should remove sd.exe"
    );
}
