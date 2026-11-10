#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    json_contains_canonical_path, reported_child_path, verify_frozen_oracle, ControlCommand,
    ControlRuntime, DisposableFixture, OriginSnapshot, VerifiedOracle,
};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

#[test]
fn sidequest_sparse_cone_public_consumers_preserve_selection(
) -> Result<(), Box<dyn std::error::Error>> {
    let oracle = verify_frozen_oracle()?;
    for selected in ["src", "src/cli"] {
        let mut states = Vec::new();
        for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
            let mut fixture = DisposableFixture::new(true);
            {
                let repository = git2::Repository::open(&fixture.cwd)?;
                fs::create_dir_all(fixture.cwd.join("src"))?;
                fs::create_dir_all(fixture.cwd.join("src").join("cli"))?;
                fs::create_dir_all(fixture.cwd.join("src").join("other"))?;
                fs::create_dir_all(fixture.cwd.join("docs"))?;
                fs::write(fixture.cwd.join("src").join("selected.txt"), b"selected\n")?;
                fs::write(
                    fixture.cwd.join("src").join("cli").join("selected.txt"),
                    b"nested\n",
                )?;
                fs::write(
                    fixture.cwd.join("src").join("other").join("hidden.txt"),
                    b"hidden\n",
                )?;
                fs::write(fixture.cwd.join("docs").join("guide.txt"), b"guide\n")?;
                let mut index = repository.index()?;
                index.add_path(Path::new("src/selected.txt"))?;
                index.add_path(Path::new("src/cli/selected.txt"))?;
                index.add_path(Path::new("src/other/hidden.txt"))?;
                index.add_path(Path::new("docs/guide.txt"))?;
                index.write()?;
                let tree = repository.find_tree(index.write_tree()?)?;
                let parent = repository.head()?.peel_to_commit()?;
                let signature = parent.author();
                repository.commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "sparse fixture",
                    &tree,
                    &[&parent],
                )?;
            }
            let init = fixture.run(runtime, ControlCommand::Init, &oracle);
            assert!(init.success, "{init:?}");
            let before = fixture.snapshot_origin();
            let root = fixture.home.join("owned-sparse-root");
            let start = fixture.run_public_at(
                runtime,
                "sparse-start",
                &[
                    "sidequest".into(),
                    "start".into(),
                    "sparse".into(),
                    "-r".into(),
                    root.to_string_lossy().into_owned(),
                    "-s".into(),
                    "off".into(),
                    "-z".into(),
                    selected.into(),
                ],
                &fixture.cwd,
                &oracle,
            );
            assert!(
                start.success,
                "SPARSE_NESTED_CONE_PUBLIC_START {selected}: {start:?}"
            );
            let child = reported_child_path(&start, &fixture.cwd, &root);
            let repository = git2::Repository::open(&child)?;
            let patterns = fs::read(repository.path().join("info").join("sparse-checkout"))?;
            assert_eq!(
                patterns,
                if selected == "src" {
                    b"/*\n!/*/\n/src/\n".as_slice()
                } else {
                    b"/*\n!/*/\n/src/\n!/src/*/\n/src/cli/\n".as_slice()
                }
            );
            assert_eq!(fs::read(child.join("tracked.txt"))?, b"second\n");
            assert_eq!(
                fs::read(child.join("src").join("selected.txt"))?,
                b"selected\n"
            );
            assert_eq!(
                fs::read(child.join("src").join("cli").join("selected.txt"))?,
                b"nested\n"
            );
            let index = repository.index()?;
            let entries = [
                "tracked.txt",
                "src/selected.txt",
                "src/cli/selected.txt",
                "src/other/hidden.txt",
                "docs/guide.txt",
            ]
            .map(|path| {
                index
                    .get_path(Path::new(path), 0)
                    .expect("sparse index entry")
            });
            for (entry, expected) in
                entries
                    .iter()
                    .zip([0, 0, 0, if selected == "src" { 0 } else { 0x4000 }, 0x4000])
            {
                assert_eq!(entry.flags_extended & 0x4000, expected);
            }
            let identity: Vec<_> = entries
                .iter()
                .map(|entry| {
                    (
                        entry.path.clone(),
                        entry.id,
                        entry.mode,
                        entry.flags_extended,
                    )
                })
                .collect();
            let index_bytes = fs::read(repository.path().join("index"))?;
            drop(index);
            fs::write(
                child.join("src").join("cli").join("selected.txt"),
                b"selected local\n",
            )?;
            let printed = fixture.run_public_at(
                runtime,
                "sparse-print",
                &["print".into(), "src/cli/selected.txt".into()],
                &child,
                &oracle,
            );
            assert!(printed.success, "{printed:?}");
            let envelope: Value = serde_json::from_str(&printed.stdout)?;
            assert_eq!(
                envelope["data"],
                serde_json::json!([{"path":"src/cli/selected.txt","content":"nested\n"}])
            );
            assert_eq!(fs::read(repository.path().join("index"))?, index_bytes);
            assert_eq!(
                fs::read(child.join("src").join("cli").join("selected.txt"))?,
                b"selected local\n"
            );
            fs::remove_file(child.join("src").join("selected.txt"))?;
            {
                let opened = fixture.run_public_at(
                    runtime,
                    "sparse-opened-characterization",
                    &["opened".into()],
                    &child,
                    &oracle,
                );
                assert!(opened.success, "{opened:?}");
                let envelope: Value = serde_json::from_str(&opened.stdout)?;
                let changes = envelope["data"]["changelists"]
                    .as_array()
                    .ok_or("opened changelists")?;
                let mut files = Vec::new();
                for change in changes {
                    for file in change["files"].as_array().ok_or("opened files")? {
                        files.push((
                            file["path"].as_str().ok_or("opened path")?,
                            file["action"].as_str().ok_or("opened action")?,
                        ));
                    }
                }
                files.sort_unstable();
                let mut expected = vec![
                    ("src/cli/selected.txt", "edit"),
                    ("src/selected.txt", "delete"),
                ];
                if matches!(runtime, ControlRuntime::Oracle) {
                    // Retain the frozen writer's defect, not its false-delete policy.
                    expected.push(("docs/guide.txt", "delete"));
                    if selected == "src/cli" {
                        expected.push(("src/other/hidden.txt", "delete"));
                    }
                    expected.sort_unstable();
                }
                assert_eq!(files, expected, "sparse opened must preserve real changes");
                println!("SPARSE_OPENED_CHARACTERIZATION runtime={runtime:?} selected={selected} data={envelope}");
                assert_eq!(fs::read(repository.path().join("index"))?, index_bytes);
                if matches!(runtime, ControlRuntime::Native) {
                    let status = fixture.run_public_at(
                        runtime,
                        "sparse-status",
                        &["status".into()],
                        &child,
                        &oracle,
                    );
                    assert!(status.success, "{status:?}");
                    let envelope: Value = serde_json::from_str(&status.stdout)?;
                    let actual = envelope["data"]["files"]
                        .as_array()
                        .ok_or("status files")?
                        .iter()
                        .map(|file| {
                            Ok((
                                file["path"].as_str().ok_or("status path")?,
                                file["action"].as_str().ok_or("status action")?,
                            ))
                        })
                        .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?;
                    assert_eq!(actual, expected);
                    assert_eq!(fs::read(repository.path().join("index"))?, index_bytes);
                }
            }
            assert!(unchanged_origin(&before, &fixture.snapshot_origin()));
            assert!(json_contains_canonical_path(
                &read_registry(&fixture),
                &child
            ));
            states.push((patterns, identity));
            drop(repository);
            fixture.cleanup()?;
            println!("SPARSE_SIDEQUEST_CLEANUP=removed-owned-root");
        }
        assert_eq!(states[1], states[0]);
    }
    Ok(())
}

fn unchanged_origin(before: &OriginSnapshot, after: &OriginSnapshot) -> bool {
    let seed_worktree = |snapshot: &OriginSnapshot| {
        snapshot
            .worktree
            .iter()
            .filter(|(path, _)| !path.starts_with(".sd/"))
            .map(|(path, state)| (path.clone(), state.clone()))
            .collect::<Vec<_>>()
    };
    before.head == after.head
        && before.refs.get("refs/heads/main") == after.refs.get("refs/heads/main")
        && before.refs.contains_key("refs/heads/main")
        && before.index == after.index
        && before
            .worktree
            .get("tracked.txt")
            .and_then(|state| state.bytes())
            == Some(&b"second\n"[..])
        && seed_worktree(before) == seed_worktree(after)
}

fn read_registry(fixture: &DisposableFixture) -> Value {
    let bytes = fs::read(fixture.registry_path()).expect("read disposable sidequest registry");
    serde_json::from_slice(&bytes).expect("parse disposable sidequest registry")
}
