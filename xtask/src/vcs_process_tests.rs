use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn stable_sd(destination: &Path) -> PathBuf {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace");
    let target = destination.join(if cfg!(windows) { "sd.exe" } else { "sd" });
    let copied = ["release", "debug"]
        .into_iter()
        .map(|profile| {
            workspace
                .join("target")
                .join(profile)
                .join(if cfg!(windows) { "sd.exe" } else { "sd" })
        })
        .any(|source| {
            std::fs::hard_link(&source, &target)
                .or_else(|_| std::fs::copy(source, &target).map(|_| ()))
                .is_ok()
        });
    assert!(
        copied,
        "copy a built native sd binary into the owned fixture"
    );
    target
}

fn sd() -> PathBuf {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace");
    ["debug", "release"]
        .into_iter()
        .map(|profile| {
            workspace
                .join("target")
                .join(profile)
                .join(if cfg!(windows) { "sd.exe" } else { "sd" })
        })
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            workspace
                .join("target")
                .join("debug")
                .join(if cfg!(windows) { "sd.exe" } else { "sd" })
        })
}

fn invoke(program: &Path, args: &[&str], cwd: &Path, home: &Path) -> Output {
    Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CONFIG_HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("run native fixture command")
}

fn resolve(cwd: &Path, native: &Path) -> (Value, u8) {
    super::run(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace"),
        &[
            "--sd".to_owned(),
            native.to_str().expect("native path").to_owned(),
            "--cwd".to_owned(),
            cwd.to_str().expect("fixture path").to_owned(),
        ],
    )
    .unwrap_or_else(|error| {
        panic!(
            "native resolver failed: {error}; executable={} exists={}; cwd={} exists={}",
            native.display(),
            native.is_file(),
            cwd.display(),
            cwd.is_dir()
        )
    })
}

#[test]
fn resolver_tests_prefer_the_current_debug_sd_binary() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace");
    let debug = workspace
        .join("target")
        .join("debug")
        .join(if cfg!(windows) { "sd.exe" } else { "sd" });

    assert!(debug.is_file(), "workspace cargo test must build debug sd");
    assert_eq!(
        sd(),
        debug,
        "resolver tests must exercise the current cargo-built binary"
    );
}

#[test]
fn resolves_plain_git_then_native_soda_with_the_same_operation_keys() {
    let fixture = tempfile::tempdir().expect("fixture");
    let native = stable_sd(fixture.path());
    let repo = fixture.path().join("repo");
    let home = fixture.path().join("home");
    std::fs::create_dir(&repo).expect("repo");
    std::fs::create_dir(&home).expect("home");
    let initialized = invoke(Path::new("git"), &["init"], &repo, &home);
    assert!(initialized.status.success());
    let (plain_payload, plain) = resolve(&repo, &native);
    assert_eq!(plain, 0, "{plain_payload}");
    assert_eq!(plain_payload["mode"], "git");
    assert_eq!(
        plain_payload["commands"]["commit"],
        "git commit -F <message-file>"
    );
    let adopted = invoke(&native, &["init"], &repo, &home);
    assert!(
        adopted.status.success(),
        "{}",
        String::from_utf8_lossy(&adopted.stdout)
    );
    let (native_payload, native) = resolve(&repo, &native);
    assert_eq!(native, 0, "{native_payload}");
    assert_eq!(native_payload["mode"], "soda");
    assert_eq!(
        native_payload["commands"]["commit"],
        "sd submit -d \"<description>\""
    );
    assert_eq!(
        native_payload["commands"]
            .as_object()
            .expect("native operations")
            .keys()
            .collect::<Vec<_>>(),
        plain_payload["commands"]
            .as_object()
            .expect("plain operations")
            .keys()
            .collect::<Vec<_>>()
    );
    assert!(native_payload["repoRoot"]
        .as_str()
        .expect("repository root")
        .ends_with("repo"));
    fixture.close().expect("cleanup fixture");
}

#[test]
fn reports_repository_probe_and_usage_errors_with_distinct_codes() {
    let fixture = tempfile::tempdir().expect("fixture");
    let native = stable_sd(fixture.path());
    let (payload, outside) = resolve(fixture.path(), &native);
    assert_eq!(outside, 1);
    assert_eq!(payload["ok"], false);
    assert!(payload["hint"]
        .as_str()
        .expect("probe hint")
        .contains("sd status"));
    let (usage_payload, usage) =
        super::run(fixture.path(), &["--cwd".to_owned()]).expect("usage error");
    assert_eq!(usage, 2);
    assert_eq!(usage_payload["error"], "--cwd requires a value");
    fixture.close().expect("cleanup fixture");
}
