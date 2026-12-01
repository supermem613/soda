use std::fs;
use std::process::Command;

use serde_json::Value;
use uuid::Uuid;

use crate::support;

#[test]
fn global_help_and_usage_match_frozen_reference() {
    support::cli_contract::assert_group("global");
}

#[test]
fn binary_global_config_overrides_work_and_reject_removed_home_and_policy_locks() {
    let root = std::env::temp_dir().join(format!("soda-global-g-{}", Uuid::new_v4()));
    let home = root.join("home");
    let repo = root.join("repo");
    fs::create_dir_all(&home).expect("create isolated home");
    fs::create_dir_all(&repo).expect("create repo dir");

    let git_repo = git2::Repository::init(&repo).expect("init git repo");
    fs::write(repo.join("a.txt"), "seed\n").expect("write seed");
    let mut index = git_repo.index().expect("open index");
    index
        .add_path(std::path::Path::new("a.txt"))
        .expect("stage seed");
    let tree_id = index.write_tree().expect("write tree");
    let tree = git_repo.find_tree(tree_id).expect("find tree");
    let sig = git2::Signature::now("Soda Test", "soda-test@example.invalid").expect("sig");
    git_repo
        .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
        .expect("initial commit");
    drop(tree);
    drop(index);
    drop(git_repo);

    let bin = env!("CARGO_BIN_EXE_sd");
    let ok_out = Command::new(bin)
        .current_dir(&repo)
        .args([
            "-g",
            &format!("profile.home={}", home.display()),
            "-g",
            "user.name=Ada Lovelace",
            "config",
            "get",
            "user.name",
            "-g",
        ])
        .output()
        .expect("run sd -g config get");
    assert_eq!(
        ok_out.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&ok_out.stdout),
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let parsed: Value = serde_json::from_slice(&ok_out.stdout).expect("parse config get JSON");
    assert_eq!(parsed["data"][0]["value"], "Ada Lovelace");
    assert_eq!(parsed["data"][0]["scope"], "cli");

    let lock_out = Command::new(bin)
        .current_dir(&repo)
        .args(["-g", "push.blocked=false", "status"])
        .output()
        .expect("run sd -g push.blocked=false");
    assert_eq!(lock_out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&lock_out.stderr).contains("policy lock"));

    let home_out = Command::new(bin)
        .current_dir(&repo)
        .args(["--home", &home.to_string_lossy(), "status"])
        .output()
        .expect("run sd --home");
    assert_eq!(home_out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&home_out.stdout).contains("public flag --home is not allowed"));

    let _ = fs::remove_dir_all(&root);
}
