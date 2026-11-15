#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlRuntime, DisposableFixture,
    OriginSnapshot, VerifiedOracle,
};
use git2::{Oid, Repository};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

const STREAM: &str = "metadata-local";
const BRANCH: &str = "review/published";
const SOURCE: &str = "refs/heads/review/published";
const TARGET: &str = "refs/heads/integration";
const OLD_UPDATE: &str = "2001-02-03T04:05:06.007Z";

fn public(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    args: &[&str],
) -> CommandRecord {
    let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    let result =
        fixture.run_public_at(runtime, "publication-metadata", &args, &fixture.cwd, oracle);
    println!("PUBLICATION_COMMAND={}", json!(result));
    result
}

fn success(record: CommandRecord) -> Value {
    assert!(record.success, "PUBLICATION_SETUP: {record:?}");
    let envelope: Value = serde_json::from_str(&record.stdout).expect("public JSON");
    assert_eq!(envelope["ok"], true);
    envelope["data"].clone()
}

fn state(fixture: &DisposableFixture) -> Value {
    serde_json::from_slice(
        &fs::read(fixture.cwd.join(".sd").join("streams.json")).expect("durable stream bytes"),
    )
    .expect("durable stream JSON")
}

fn edit_state(fixture: &DisposableFixture, edit: impl FnOnce(&mut Value)) {
    let mut value = state(fixture);
    edit(&mut value);
    fs::write(
        fixture.cwd.join(".sd").join("streams.json"),
        serde_json::to_vec_pretty(&value).expect("fixture JSON"),
    )
    .expect("explicit legacy/extension fixture input");
}

fn tip(root: &Path, reference: &str) -> Oid {
    Repository::open(root)
        .expect("fixture repository")
        .refname_to_id(reference)
        .expect("real reference OID")
}

fn iso(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    text.len() == 24
        && text.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            10 => byte == b'T',
            13 | 16 => byte == b':',
            19 => byte == b'.',
            23 => byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
        && text > OLD_UPDATE
}

fn protected(before: &OriginSnapshot, after: &OriginSnapshot) {
    assert_eq!(before.head, after.head, "protected HEAD");
    assert_eq!(before.index, after.index, "protected index bytes");
    assert_eq!(before.profile, after.profile, "protected profile");
    assert_eq!(before.registry, after.registry, "protected registry");
    let mut old = before.worktree.clone();
    let mut new = after.worktree.clone();
    for path in [
        ".sd/streams.json",
        ".sd/meta.json",
        ".sd/worktrees/main/state.json",
        ".sd/journal/0000000001.ndjson",
    ] {
        old.remove(path);
        new.remove(path);
    }
    // Frozen push captures undo receipts, including the before/after stream store.
    old.retain(|path, _| !path.starts_with(".sd/journal/undo/"));
    new.retain(|path, _| !path.starts_with(".sd/journal/undo/"));
    let changed = old
        .keys()
        .chain(new.keys())
        .filter(|path| old.get(*path) != new.get(*path))
        .collect::<std::collections::BTreeSet<_>>();
    assert!(changed.is_empty(), "protected paths changed: {changed:?}");
    let local_refs = |snapshot: &OriginSnapshot| {
        snapshot
            .refs
            .iter()
            .filter(|(name, _)| !name.starts_with("refs/remotes/"))
            .map(|(name, oid)| (name.clone(), oid.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!(
        local_refs(before),
        local_refs(after),
        "protected local refs"
    );
}

fn history(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    source: &str,
    oid: Oid,
) {
    let before = fixture.snapshot_origin();
    let data = success(public(fixture, runtime, oracle, &["history"]));
    let after = fixture.snapshot_origin();
    protected(&before, &after);
    assert_eq!(before.refs, after.refs, "history preserves every ref");
    assert_eq!(
        before.worktree[".sd/streams.json"], after.worktree[".sd/streams.json"],
        "history reads durable bindings without repair"
    );
    let rows = data["streams"].as_array().expect("history stack array");
    let row = rows
        .iter()
        .find(|row| row["name"] == STREAM)
        .expect("named public history row");
    assert_eq!(row["remote"], "origin");
    assert_eq!(row["remoteBranch"], BRANCH);
    assert_eq!(row["pr"]["sourceRef"], source);
    assert_eq!(row["pr"]["targetRef"], TARGET);
    assert_eq!(row["pr"]["lastSeenRemoteTip"], oid.to_string());
}

fn measure(writer: ControlRuntime, reader: ControlRuntime, oracle: &VerifiedOracle) -> Vec<Value> {
    let mut fixture = DisposableFixture::new(true);
    let bare = fixture.home.join("remote.git");
    git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.cwd.to_str().expect("fixture path"), &bare)
        .expect("owned bare remote");
    Repository::open(&fixture.cwd)
        .expect("local repository")
        .remote("origin", bare.to_str().expect("remote path"))
        .expect("owned origin");
    success(public(&fixture, writer, oracle, &["init"]));
    success(public(
        &fixture,
        writer,
        oracle,
        &["stream", "create", STREAM],
    ));
    fs::write(fixture.cwd.join("tracked.txt"), b"publication metadata\n").expect("fixture edit");
    success(public(
        &fixture,
        writer,
        oracle,
        &["submit", "-d", "publication metadata"],
    ));
    let published = tip(&fixture.cwd, "refs/sd/streams/metadata-local");
    let before = fixture.snapshot_origin();
    success(public(
        &fixture,
        writer,
        oracle,
        &["push", BRANCH, "-t", "integration"],
    ));
    let after = fixture.snapshot_origin();
    protected(&before, &after);
    assert_eq!(
        tip(&bare, SOURCE),
        published,
        "actual published destination"
    );
    let first = state(&fixture);
    println!(
        "PUBLICATION_STATE={}",
        json!({"writer": format!("{writer:?}"), "reader": format!("{reader:?}"),
            "before": before, "after": after, "state": first})
    );
    let mut failures = Vec::new();
    let binding = &first["streams"][STREAM];
    if binding["pr"]["sourceRef"] != SOURCE
        || !iso(&binding["pr"]["boundAt"])
        || !iso(&binding["pr"]["updatedAt"])
    {
        failures.push(json!({"stage": "first", "binding": binding}));
    }
    assert_eq!(binding["lastPushedTip"], published.to_string());
    assert_eq!(binding["pr"]["lastSeenRemoteTip"], published.to_string());
    assert_eq!(binding["pr"]["targetRef"], TARGET);
    assert_eq!(binding["pr"]["targetSource"], "explicit");
    // Continue all controls even when the producer has the reproduced metadata gap.
    let stored_source = binding["pr"]["sourceRef"].as_str().expect("stored ref");
    history(&fixture, reader, oracle, stored_source, published);
    edit_state(&fixture, |value| {
        value["publicationExtension"] = json!({"keep": true});
        value["streams"][STREAM]["publicationExtension"] = json!([1, 2]);
        value["streams"][STREAM]["pr"]["publicationExtension"] = json!({"keep": 3});
        value["streams"][STREAM]["pr"]["provider"] = json!("github");
        value["streams"][STREAM]["pr"]["id"] = json!("42");
        value["streams"][STREAM]["pr"]["url"] = json!("https://example.invalid/review/42");
        value["streams"][STREAM]["pr"]["baseTip"] = json!(published.to_string());
        value["streams"][STREAM]["pr"]["updatedAt"] = json!(OLD_UPDATE);
    });
    let bound_at = state(&fixture)["streams"][STREAM]["pr"]["boundAt"].clone();
    fs::write(
        fixture.cwd.join("tracked.txt"),
        b"cross-written continuation\n",
    )
    .expect("continuation edit");
    success(public(
        &fixture,
        reader,
        oracle,
        &["submit", "-d", "cross-written continuation"],
    ));
    let continued = tip(&fixture.cwd, "refs/sd/streams/metadata-local");
    let before = fixture.snapshot_origin();
    success(public(&fixture, reader, oracle, &["push"]));
    protected(&before, &fixture.snapshot_origin());
    assert_eq!(tip(&bare, SOURCE), continued);
    let second = state(&fixture);
    let binding = &second["streams"][STREAM];
    assert_eq!(second["publicationExtension"], json!({"keep": true}));
    assert_eq!(binding["publicationExtension"], json!([1, 2]));
    if matches!(reader, ControlRuntime::Native) {
        assert_eq!(binding["pr"]["publicationExtension"], json!({"keep": 3}));
    }
    assert_eq!(binding["pr"]["provider"], "github");
    assert_eq!(binding["pr"]["id"], "42");
    assert_eq!(binding["pr"]["url"], "https://example.invalid/review/42");
    assert_eq!(binding["pr"]["baseTip"], published.to_string());
    assert_eq!(binding["lastPushedTip"], continued.to_string());
    assert_eq!(binding["pr"]["lastSeenRemoteTip"], continued.to_string());
    if binding["pr"]["sourceRef"] != SOURCE
        || binding["pr"]["targetSource"] != "explicit"
        || binding["pr"]["boundAt"] != bound_at
        || !iso(&binding["pr"]["updatedAt"])
    {
        failures.push(json!({"stage": "cross-written", "binding": binding, "boundAt": bound_at}));
    }
    history(
        &fixture,
        writer,
        oracle,
        binding["pr"]["sourceRef"]
            .as_str()
            .expect("continued source"),
        continued,
    );
    // A valid old native record has no original binding time to recover.
    edit_state(&fixture, |value| {
        let pr = value["streams"][STREAM]["pr"].as_object_mut().expect("PR");
        pr.remove("boundAt");
        pr.remove("updatedAt");
        pr.insert(
            "sourceRef".to_owned(),
            json!("refs/sd/streams/metadata-local"),
        );
    });
    for runtime in [writer, reader] {
        history(
            &fixture,
            runtime,
            oracle,
            "refs/sd/streams/metadata-local",
            continued,
        );
    }
    success(public(&fixture, reader, oracle, &["push"]));
    let old_updated = state(&fixture);
    let binding = &old_updated["streams"][STREAM];
    if binding["pr"]["sourceRef"] != SOURCE
        || !iso(&binding["pr"]["boundAt"])
        || !iso(&binding["pr"]["updatedAt"])
    {
        failures.push(json!({"stage": "old-state-update", "binding": binding}));
    }
    // A remote-only advance is a real refusal, not a simulated metadata failure.
    let advanced = {
        let remote = Repository::open_bare(&bare).expect("remote repository");
        let parent = remote.find_commit(continued).expect("published parent");
        let tree = parent.tree().expect("published tree");
        let signature = parent.author();
        remote
            .commit(
                Some(SOURCE),
                &signature,
                &signature,
                "remote advance",
                &tree,
                &[&parent],
            )
            .expect("advance actual remote")
    };
    let before = fixture.snapshot_origin();
    let failed = public(&fixture, reader, oracle, &["push"]);
    let after = fixture.snapshot_origin();
    assert_eq!(failed.exit_code, Some(1), "real publication refusal");
    let envelope: Value = serde_json::from_str(&failed.stdout).expect("refusal JSON");
    assert_eq!(envelope["ok"], false);
    assert_eq!(
        envelope["error"],
        match reader {
            ControlRuntime::Native =>
                "soda: origin/review/published has work the current stream does not have; run sd pull or sd sync first",
            ControlRuntime::Oracle =>
                "soda: origin/review/published has work your stream does not have.",
        }
    );
    assert_eq!(tip(&bare, SOURCE), advanced, "refused remote tip preserved");
    assert_eq!(
        after.refs["refs/remotes/origin/review/published"],
        Some(advanced.to_string()),
        "refusal retains the actual fetched tip"
    );
    protected(&before, &after);
    assert_eq!(
        before.worktree[".sd/streams.json"], after.worktree[".sd/streams.json"],
        "failed publication preserves complete binding bytes"
    );
    println!(
        "PUBLICATION_REFUSAL={}",
        json!({"before": before, "after": after, "remoteTip": advanced.to_string()})
    );
    println!(
        "PUBLICATION_TERMINAL={}",
        json!({"state": state(&fixture), "failures": failures})
    );
    fixture.cleanup().expect("explicit fixture cleanup");
    failures
}

#[test]
fn publication_metadata_matches_frozen_and_cross_written_history() {
    let oracle = verify_frozen_oracle().expect("immutable frozen oracle");
    println!("PUBLICATION_ORACLE={}", pinned_oracle_evidence(&oracle));
    assert_eq!(
        measure(ControlRuntime::Oracle, ControlRuntime::Oracle, &oracle),
        Vec::<Value>::new(),
        "frozen qualification"
    );
    let mut failures = Vec::new();
    for (writer, reader) in [
        (ControlRuntime::Native, ControlRuntime::Native),
        (ControlRuntime::Native, ControlRuntime::Oracle),
        (ControlRuntime::Oracle, ControlRuntime::Native),
    ] {
        failures.extend(measure(writer, reader, &oracle));
    }
    assert!(failures.is_empty(), "PUBLICATION_METADATA: {failures:#?}");
}

#[test]
fn publication_metadata_uses_default_binding_and_preserves_retargeted_pr() {
    let oracle = verify_frozen_oracle().expect("immutable frozen oracle");
    for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
        let mut fixture = DisposableFixture::new(true);
        let bare = fixture.home.join("remote.git");
        git2::build::RepoBuilder::new()
            .bare(true)
            .clone(fixture.cwd.to_str().expect("fixture path"), &bare)
            .expect("owned bare remote");
        let remote = Repository::open(&bare).expect("fixture remote");
        let initial = remote
            .head()
            .expect("remote HEAD")
            .peel_to_commit()
            .expect("remote commit");
        remote
            .branch("review/default", &initial, false)
            .expect("existing branch for bind");
        Repository::open(&fixture.cwd)
            .expect("local repository")
            .remote("origin", bare.to_str().expect("remote path"))
            .expect("owned origin");
        success(public(&fixture, runtime, &oracle, &["init"]));
        success(public(
            &fixture,
            runtime,
            &oracle,
            &["stream", "bind", "origin/review/default"],
        ));
        let before = fixture.snapshot_origin();
        success(public(&fixture, runtime, &oracle, &["push"]));
        let after = fixture.snapshot_origin();
        protected(&before, &after);
        let published = tip(&fixture.cwd, "refs/heads/main");
        assert_eq!(tip(&bare, "refs/heads/review/default"), published);
        let first = state(&fixture);
        let binding = &first["streams"]["default"];
        assert_eq!(binding["pr"]["sourceRef"], "refs/heads/review/default");
        assert_eq!(binding["pr"]["targetRef"], "refs/heads/main");
        assert_eq!(binding["pr"]["targetSource"], "repo-default");
        assert_eq!(binding["lastPushedTip"], published.to_string());
        assert_eq!(binding["pr"]["lastSeenRemoteTip"], published.to_string());
        assert!(iso(&binding["pr"]["boundAt"]));
        assert!(iso(&binding["pr"]["updatedAt"]));
        assert_eq!(
            after.head.symbolic_target.as_deref(),
            Some("refs/heads/main")
        );

        success(public(
            &fixture,
            runtime,
            &oracle,
            &["stream", "create", STREAM],
        ));
        success(public(&fixture, runtime, &oracle, &["push", BRANCH]));
        let bound_at = state(&fixture)["streams"][STREAM]["pr"]["boundAt"].clone();
        assert_eq!(
            state(&fixture)["streams"][STREAM]["pr"]["targetSource"],
            "repo-default"
        );
        edit_state(&fixture, |value| {
            value["streams"][STREAM]["pr"]["updatedAt"] = json!(OLD_UPDATE);
        });
        let before = fixture.snapshot_origin();
        success(public(
            &fixture,
            runtime,
            &oracle,
            &["push", "review/retargeted", "-t", "refs/heads/integration"],
        ));
        protected(&before, &fixture.snapshot_origin());
        assert_eq!(tip(&bare, "refs/heads/review/retargeted"), published);
        let retargeted = state(&fixture);
        let pr = &retargeted["streams"][STREAM]["pr"];
        assert_eq!(pr["sourceRef"], "refs/heads/review/retargeted");
        assert_eq!(pr["targetRef"], TARGET);
        assert_eq!(pr["targetSource"], "explicit");
        assert_eq!(pr["lastSeenRemoteTip"], published.to_string());
        assert_eq!(pr["boundAt"], bound_at);
        assert!(iso(&pr["updatedAt"]));
        success(public(&fixture, runtime, &oracle, &["sync"]));
        assert_eq!(
            state(&fixture)["streams"][STREAM]["pr"]["targetSource"],
            "explicit"
        );
        assert_eq!(
            state(&fixture)["streams"][STREAM]["pr"]["boundAt"],
            bound_at
        );
        fixture.cleanup().expect("explicit default fixture cleanup");
    }
}
