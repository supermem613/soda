use crate::disposable_fixture::{CommandRecord, DisposableFixture, OriginSnapshot};
use git2::{Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::dpk::read_archive;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

fn public(fixture: &DisposableFixture, label: &'static str, args: &[&str]) -> CommandRecord {
    let owned = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    fixture.run_native_at(label, &owned, &fixture.cwd)
}

fn cli_data(record: &CommandRecord) -> Value {
    assert!(record.success, "SETUP: command {record:?}");
    let value: Value = serde_json::from_str(&record.stdout).expect("public JSON output");
    value["data"].clone()
}

fn snapshot_json(snapshot: &OriginSnapshot, path: &str) -> Value {
    serde_json::from_slice(
        snapshot
            .worktree
            .get(path)
            .and_then(|file| file.bytes())
            .expect("owned sidecar bytes"),
    )
    .expect("owned sidecar JSON")
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::new();
    for group in bytes.chunks(3) {
        let word = (u32::from(group[0]) << 16)
            | (u32::from(*group.get(1).unwrap_or(&0)) << 8)
            | u32::from(*group.get(2).unwrap_or(&0));
        result.push(char::from(ALPHABET[((word >> 18) & 63) as usize]));
        result.push(char::from(ALPHABET[((word >> 12) & 63) as usize]));
        result.push(if group.len() > 1 {
            char::from(ALPHABET[((word >> 6) & 63) as usize])
        } else {
            '='
        });
        result.push(if group.len() > 2 {
            char::from(ALPHABET[(word & 63) as usize])
        } else {
            '='
        });
    }
    result
}

fn protected(before: &OriginSnapshot, after: &OriginSnapshot) -> bool {
    let mut expected = before.clone();
    let mut actual = after.clone();
    for path in [".sd/journal/0000000001.ndjson", ".sd/meta.json"] {
        expected.worktree.remove(path);
        actual.worktree.remove(path);
    }
    expected == actual
}

fn artifact_inventory(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(root)
        .expect("enumerate owned external artifacts")
        .map(|entry| entry.expect("owned artifact directory entry"))
        .filter(|entry| entry.file_type().expect("artifact entry type").is_file())
        .map(|entry| {
            (
                entry
                    .file_name()
                    .to_str()
                    .expect("UTF-8 artifact name")
                    .to_owned(),
                fs::read(entry.path()).expect("read owned artifact"),
            )
        })
        .collect()
}

fn exact_archive(path: &Path, file: &str, original: Option<&[u8]>, changed: &[u8]) -> bool {
    let archive = read_archive(path).expect("read actual emitted DPK");
    let records = archive.manifest.records;
    records.len() == 1
        && records[0].mapped_path.ends_with(file)
        && records[0].orig.as_deref() == original
        && records[0].changed.as_deref() == Some(changed)
}

fn run_carried_conflict_pack_case(resolved: bool) {
    let mut fixture = DisposableFixture::new(true);
    let root = fixture
        .home
        .parent()
        .expect("owned fixture root")
        .to_path_buf();
    let bare = root.join("remote.git");
    let safe_output = root.join("safe.dpk");
    let target_output = root.join("target.dpk");
    let remote = git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.cwd.to_str().expect("owned seed path"), &bare)
        .expect("clone owned local remote");
    {
        let repository = Repository::open(&fixture.cwd).expect("owned seed repository");
        repository
            .remote("origin", bare.to_str().expect("UTF-8 owned bare path"))
            .expect("origin configured before public init");
    }
    cli_data(&public(&fixture, "init", &["init"]));
    cli_data(&public(
        &fixture,
        "stream create",
        &["stream", "create", "pending-control"],
    ));
    fs::write(fixture.cwd.join("tracked.txt"), b"ours\n").expect("owned dirty edit");
    fs::write(fixture.cwd.join("safe.txt"), b"safe\n").expect("owned safe CL file");
    cli_data(&public(
        &fixture,
        "assign",
        &["assign", "-c", "default", "tracked.txt"],
    ));
    cli_data(&public(
        &fixture,
        "assign",
        &["assign", "-c", "safe", "safe.txt"],
    ));
    let remote_tip = {
        let parent = remote
            .head()
            .expect("remote HEAD")
            .peel_to_commit()
            .expect("remote commit");
        let mut builder = remote
            .treebuilder(Some(&parent.tree().expect("base tree")))
            .expect("owned remote tree builder");
        builder
            .insert(
                "tracked.txt",
                remote.blob(b"theirs\n").expect("owned incoming blob"),
                0o100644,
            )
            .expect("incoming tracked edit");
        let tree = remote
            .find_tree(builder.write().expect("incoming tree"))
            .expect("tree");
        let author = Signature::new(
            "Marcus Markiewicz",
            "audit@example.invalid",
            &Time::new(parent.time().seconds() + 1, 0),
        )
        .expect("fixture author");
        remote
            .commit(
                Some("refs/heads/main"),
                &author,
                &author,
                "incoming edit",
                &tree,
                &[&parent],
            )
            .expect("actual incoming commit")
    };
    drop(remote);

    let pending_before_pull = snapshot_json(
        &fixture.snapshot_origin(),
        ".sd/worktrees/main/pending.json",
    );
    cli_data(&public(&fixture, "pull", &["pull"]));
    let carried = fixture.snapshot_origin();
    let store = snapshot_json(&carried, ".sd/worktrees/main/conflicts.json");
    let pending = snapshot_json(&carried, ".sd/worktrees/main/pending.json");
    for (name, before) in pending_before_pull["changelists"].as_object().unwrap() {
        let after = &pending["changelists"][name];
        assert_eq!(after["createdAt"], before["createdAt"]);
        assert_eq!(after["updatedAt"], before["updatedAt"]);
        for (file, previous) in after["files"]
            .as_array()
            .unwrap()
            .iter()
            .zip(before["files"].as_array().unwrap())
        {
            assert_eq!(file["depotPath"], previous["depotPath"]);
            assert_eq!(file["haveRev"], previous["haveRev"]);
            assert_eq!(file["openedAt"], previous["openedAt"]);
        }
    }
    assert_eq!(store["version"], 3, "structured carried store");
    let conflicts = store["conflicts"].as_array().expect("carried rows");
    assert_eq!(conflicts.len(), 1, "one carried edit/edit conflict");
    let conflict = &conflicts[0];
    assert_eq!(conflict["path"], "tracked.txt");
    assert_eq!(conflict["cls"], json!(["default"]));
    assert_eq!(conflict["base"], "c2Vjb25kCg==");
    assert_eq!(conflict["ours"], "b3Vycwo=");
    assert_eq!(conflict["theirs"], "dGhlaXJzCg==");
    assert_eq!(
        conflict["materialized"],
        base64(
            carried.worktree["tracked.txt"]
                .bytes()
                .expect("carried marker bytes")
        ),
        "actual worktree is the authoritative carried view",
    );
    assert_eq!(
        pending["changelists"]["default"]["files"][0]["workspacePath"],
        "tracked.txt"
    );
    assert_eq!(
        pending["changelists"]["default"]["files"]
            .as_array()
            .expect("default CL")
            .iter()
            .map(|file| file["depotPath"].clone())
            .collect::<Vec<_>>(),
        vec![json!("//depot/tracked.txt")],
    );
    assert_eq!(
        pending["changelists"]["safe"]["files"]
            .as_array()
            .expect("safe CL")
            .iter()
            .map(|file| file["depotPath"].clone())
            .collect::<Vec<_>>(),
        vec![json!("//depot/safe.txt")],
    );
    {
        let repository = Repository::open(&fixture.cwd).expect("carried repository");
        assert_eq!(
            repository.head().expect("advanced HEAD").target(),
            Some(remote_tip)
        );
        let index_stages = repository
            .index()
            .expect("carried index")
            .iter()
            .map(|entry| (entry.flags >> 12) & 3)
            .collect::<Vec<_>>();
        assert_eq!(index_stages, vec![0]);
    }
    for args in [&["status"][..], &["opened"][..]] {
        let result = public(&fixture, "carried conflict view", args);
        assert_eq!(
            cli_data(&result)["conflicts"],
            json!([{"path": "tracked.txt", "cls": ["default"]}])
        );
    }

    if resolved {
        fs::write(fixture.cwd.join("tracked.txt"), b"resolved\n").expect("resolved bytes");
        cli_data(&public(&fixture, "resolve", &["resolve", "tracked.txt"]));
    } else {
        cli_data(&public(
            &fixture,
            "pack-safe",
            &["pack", "safe", "-o", safe_output.to_str().unwrap()],
        ));
        assert!(exact_archive(&safe_output, "safe.txt", None, b"safe\n"));
    }

    let before = fixture.snapshot_origin();
    let artifacts_before = artifact_inventory(&root);
    let result = public(
        &fixture,
        "pack-default",
        &["pack", "default", "-o", target_output.to_str().unwrap()],
    );
    let after = fixture.snapshot_origin();
    let artifacts_after = artifact_inventory(&root);
    assert!(protected(&before, &after));
    if resolved {
        assert!(result.success, "resolved CL pack must succeed: {result:?}");
        assert!(exact_archive(
            &target_output,
            "tracked.txt",
            Some(b"theirs\n"),
            b"resolved\n",
        ));
    } else {
        assert!(
            !result.success,
            "unresolved conflicted CL pack must fail: {result:?}"
        );
        assert_eq!(
            artifacts_before, artifacts_after,
            "refused pack must not emit target.dpk"
        );
    }
    fixture.cleanup().expect("cleanup carried conflict fixture");
}

#[test]
fn native_carried_conflicts_are_visible_and_block_pack_until_resolved() {
    run_carried_conflict_pack_case(false);
    run_carried_conflict_pack_case(true);
}
