use crate::disposable_fixture::{CommandRecord, DisposableFixture, OriginSnapshot};
use git2::{Oid, Repository};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

const STREAM: &str = "metadata-local";
const BRANCH: &str = "review/published";
const SOURCE: &str = "refs/heads/review/published";
const TARGET: &str = "refs/heads/integration";
const OLD_UPDATE: &str = "2001-02-03T04:05:06.007Z";

fn public(fixture: &DisposableFixture, args: &[&str]) -> CommandRecord {
    let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    fixture.run_native_at("publication-metadata", &args, &fixture.cwd)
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

fn history(fixture: &DisposableFixture, source: &str, oid: Oid) {
    let before = fixture.snapshot_origin();
    let data = success(public(fixture, &["history"]));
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

#[test]
fn publication_metadata_persists_extensions_updates_and_refuses_remote_drift() {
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
    success(public(&fixture, &["init"]));
    success(public(&fixture, &["stream", "create", STREAM]));
    fs::write(fixture.cwd.join("tracked.txt"), b"publication metadata\n").expect("fixture edit");
    success(public(&fixture, &["submit", "-d", "publication metadata"]));
    let published = tip(&fixture.cwd, "refs/sd/streams/metadata-local");
    let before = fixture.snapshot_origin();
    success(public(&fixture, &["push", BRANCH, "-t", "integration"]));
    let after = fixture.snapshot_origin();
    protected(&before, &after);
    assert_eq!(
        tip(&bare, SOURCE),
        published,
        "actual published destination"
    );
    let first = state(&fixture);
    let binding = &first["streams"][STREAM];
    assert_eq!(binding["pr"]["sourceRef"], SOURCE);
    assert!(iso(&binding["pr"]["boundAt"]));
    assert!(iso(&binding["pr"]["updatedAt"]));
    assert_eq!(binding["lastPushedTip"], published.to_string());
    assert_eq!(binding["pr"]["lastSeenRemoteTip"], published.to_string());
    assert_eq!(binding["pr"]["targetRef"], TARGET);
    assert_eq!(binding["pr"]["targetSource"], "explicit");
    history(&fixture, SOURCE, published);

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
    fs::write(fixture.cwd.join("tracked.txt"), b"native continuation\n")
        .expect("continuation edit");
    success(public(&fixture, &["submit", "-d", "native continuation"]));
    let continued = tip(&fixture.cwd, "refs/sd/streams/metadata-local");
    let before = fixture.snapshot_origin();
    success(public(&fixture, &["push"]));
    protected(&before, &fixture.snapshot_origin());
    assert_eq!(tip(&bare, SOURCE), continued);
    let second = state(&fixture);
    let binding = &second["streams"][STREAM];
    assert_eq!(second["publicationExtension"], json!({"keep": true}));
    assert_eq!(binding["publicationExtension"], json!([1, 2]));
    assert_eq!(binding["pr"]["publicationExtension"], json!({"keep": 3}));
    assert_eq!(binding["pr"]["provider"], "github");
    assert_eq!(binding["pr"]["id"], "42");
    assert_eq!(binding["pr"]["url"], "https://example.invalid/review/42");
    assert_eq!(binding["pr"]["baseTip"], published.to_string());
    assert_eq!(binding["lastPushedTip"], continued.to_string());
    assert_eq!(binding["pr"]["lastSeenRemoteTip"], continued.to_string());
    assert_eq!(binding["pr"]["sourceRef"], SOURCE);
    assert_eq!(binding["pr"]["targetSource"], "explicit");
    assert_eq!(binding["pr"]["boundAt"], bound_at);
    assert!(iso(&binding["pr"]["updatedAt"]));
    history(&fixture, SOURCE, continued);

    // Backfill legacy records missing timestamps and remote ref normalization.
    edit_state(&fixture, |value| {
        let pr = value["streams"][STREAM]["pr"].as_object_mut().expect("PR");
        pr.remove("boundAt");
        pr.remove("updatedAt");
        pr.insert(
            "sourceRef".to_owned(),
            json!("refs/sd/streams/metadata-local"),
        );
    });
    history(&fixture, "refs/sd/streams/metadata-local", continued);
    success(public(&fixture, &["push"]));
    let old_updated = state(&fixture);
    let binding = &old_updated["streams"][STREAM];
    assert_eq!(binding["pr"]["sourceRef"], SOURCE);
    assert!(iso(&binding["pr"]["boundAt"]));
    assert!(iso(&binding["pr"]["updatedAt"]));

    // Remote-only advance must refuse push without mutating streams.json.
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
    let failed = public(&fixture, &["push"]);
    let after = fixture.snapshot_origin();
    assert_eq!(failed.exit_code, Some(1), "real publication refusal");
    let envelope: Value = serde_json::from_str(&failed.stdout).expect("refusal JSON");
    assert_eq!(envelope["ok"], false);
    assert_eq!(
        envelope["error"],
        "soda: origin/review/published has work the current stream does not have; run sd pull or sd sync first"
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
    fixture.cleanup().expect("explicit fixture cleanup");
}

#[test]
fn publication_metadata_uses_default_binding_and_preserves_retargeted_pr() {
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
    success(public(&fixture, &["init"]));
    success(public(
        &fixture,
        &["stream", "bind", "origin/review/default"],
    ));
    let before = fixture.snapshot_origin();
    success(public(&fixture, &["push"]));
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

    success(public(&fixture, &["stream", "create", STREAM]));
    success(public(&fixture, &["push", BRANCH]));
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
    success(public(&fixture, &["sync"]));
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
