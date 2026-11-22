use git2::{Repository, Signature};
use soda_rs::hook_protocol::{run_guard_hook_result, run_lifecycle_hook, HookOutcome};
use soda_rs::interlock::install_git_interlock;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

struct Fixture {
    root: PathBuf,
    main: PathBuf,
    linked: PathBuf,
}

impl Fixture {
    fn new(body: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-inherited-hooks-{unique}"));
        let main = root.join("main");
        let linked = root.join("linked");
        let repository = Repository::init(&main).expect("initialize main repository");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").expect("create signature");
        let tree_id = repository
            .treebuilder(None)
            .expect("tree builder")
            .write()
            .expect("write tree");
        let tree = repository.find_tree(tree_id).expect("find tree");
        repository
            .commit(Some("HEAD"), &signature, &signature, "base", &tree, &[])
            .expect("commit base");
        for name in [
            "pre-commit",
            "reference-transaction",
            "pre-push",
            "post-commit",
        ] {
            write_hook(&main.join(".git").join("hooks").join(name), body);
        }
        install_git_interlock(&main).expect("install main interlock");
        repository
            .worktree("linked", &linked, None)
            .expect("create linked worktree");
        install_git_interlock(&linked).expect("install linked interlock");
        Self { root, main, linked }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).expect("remove inherited hook fixture");
    }
}

fn write_hook(path: &Path, body: &str) {
    fs::write(path, body).expect("write original hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .expect("make original hook executable");
    }
}

#[test]
fn linked_worktree_runs_inherited_original_guards_and_lifecycle_hooks() {
    let fixture = Fixture::new("#!/bin/sh\nprintf 'original:%s\\n' \"$1\"\n");
    for name in ["pre-commit", "reference-transaction", "pre-push"] {
        let result = run_guard_hook_result(&fixture.linked, name, ["prepared"], Vec::new())
            .expect("original guard result");
        assert_eq!(result.outcome, HookOutcome::Success, "{result:?}");
        assert_eq!(result.exit_code, 0);
        assert_eq!(result.output_preview.trim(), "original:prepared");
    }
    let result = run_lifecycle_hook(&fixture.linked, "post-commit", ["committed"], false, false)
        .expect("original lifecycle result");
    assert_eq!(result.outcome, HookOutcome::Success, "{result:?}");
    assert_eq!(result.output_preview.trim(), "original:committed");
}

#[test]
fn linked_worktree_preserves_original_guard_rejection() {
    let fixture = Fixture::new("#!/bin/sh\nprintf 'original rejection\\n' >&2\nexit 9\n");
    let result = run_guard_hook_result(&fixture.linked, "pre-commit", ["prepared"], Vec::new())
        .expect("original rejecting guard result");
    assert_eq!(result.outcome, HookOutcome::Failed);
    assert_eq!(result.exit_code, 9, "{result:?}");
    assert_eq!(result.output_preview.trim(), "original rejection");
}

#[test]
fn linked_worktree_reports_invalid_origin_provenance() {
    let fixture = Fixture::new("#!/bin/sh\nprintf 'original\\n'\n");
    fs::write(
        fixture.main.join(".sd").join("git-hooks-meta.json"),
        "{invalid",
    )
    .expect("corrupt origin provenance");
    let result = run_guard_hook_result(&fixture.linked, "pre-commit", ["prepared"], Vec::new())
        .expect("provenance error result");
    assert_eq!(result.outcome, HookOutcome::SpawnError, "{result:?}");
    assert!(result
        .error
        .as_deref()
        .is_some_and(|error| error.contains("git-hooks-meta.json")));
}
