#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime,
    DisposableFixture, OriginSnapshot, VerifiedOracle,
};
use git2::{ErrorCode, IndexAddOption, Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;

fn commit(repo: &Repository, label: &str, names: &mut BTreeMap<String, String>) -> Oid {
    let ordinal = i64::try_from(names.len()).expect("fixture ordinal");
    fs::write(
        repo.workdir()
            .expect("fixture worktree")
            .join("tracked.txt"),
        format!("{label}\n"),
    )
    .expect("fixture content");
    let mut index = repo.index().expect("fixture index");
    index
        .add_all(["tracked.txt"], IndexAddOption::DEFAULT, None)
        .expect("fixture addition");
    let tree = repo
        .find_tree(index.write_tree().expect("fixture tree"))
        .expect("fixture tree object");
    index.write().expect("fixture index write");
    let parent = repo
        .head()
        .expect("fixture HEAD")
        .peel_to_commit()
        .expect("parent");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_000 + ordinal, -240),
    )
    .expect("fixture author/date");
    let oid = repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            label,
            &tree,
            &[&parent],
        )
        .expect("fixture commit");
    names.insert(oid.to_string(), label.to_owned());
    oid
}

fn setup(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    args: &[&str],
) {
    let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    let result = fixture.run_public_at(runtime, "history-setup", &args, &fixture.cwd, oracle);
    assert!(result.success, "G_SETUP: {result:?}");
    println!("HISTORY_STACK_SETUP={}", json!({"result": result}));
}

fn edit_stream(fixture: &DisposableFixture, name: &str, edit: impl FnOnce(&mut Value)) {
    let path = fixture.cwd.join(".sd").join("streams.json");
    let mut state: Value =
        serde_json::from_slice(&fs::read(&path).expect("fixture streams")).expect("fixture state");
    edit(&mut state["streams"][name]);
    fs::write(
        &path,
        serde_json::to_vec(&state).expect("fixture state JSON"),
    )
    .expect("declared fixture metadata input");
}

fn normalize(value: &mut Value, names: &BTreeMap<String, String>) {
    match value {
        Value::String(text) => {
            if let Some(label) = names.get(text) {
                *text = label.clone();
            }
        }
        Value::Array(values) => values.iter_mut().for_each(|value| normalize(value, names)),
        Value::Object(values) => values
            .values_mut()
            .for_each(|value| normalize(value, names)),
        _ => {}
    }
}

fn protected(
    before: &OriginSnapshot,
    after: &OriginSnapshot,
    result: &CommandRecord,
) -> (bool, bool, Vec<Value>) {
    let journal_path = ".sd/journal/0000000001.ndjson";
    let old = before.worktree[journal_path]
        .bytes()
        .expect("initial journal");
    let new = after.worktree[journal_path]
        .bytes()
        .expect("terminal journal");
    assert!(new.starts_with(old), "G_DIAGNOSTIC: journal prefix");
    let rows = new[old.len()..]
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice::<Value>(line).expect("journal record"))
        .collect::<Vec<_>>();
    let argv = if result.runtime == "oracle" {
        &result.args[1..]
    } else {
        &result.args[..]
    };
    let journal_ok = rows.len() == 2
        && rows[0]["v"] == 1
        && rows[1]["v"] == 1
        && rows[0]["type"] == "begin"
        && rows[1]["type"] == "end"
        && rows[0]["command"] == "history"
        && rows[0]["argv"] == json!(argv)
        && rows[0]["cwd"] == result.cwd
        && rows[0]["eventId"]
            .as_str()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        && rows[1]["eventId"] == rows[0]["eventId"]
        && rows[1]["status"] == if result.success { "ok" } else { "error" }
        && rows[1]["exitCode"] == json!(result.exit_code);
    let mut old_meta: Value =
        serde_json::from_slice(before.worktree[".sd/meta.json"].bytes().expect("meta"))
            .expect("meta JSON");
    let mut new_meta: Value =
        serde_json::from_slice(after.worktree[".sd/meta.json"].bytes().expect("meta"))
            .expect("meta JSON");
    let meta_ok = if old_meta == new_meta {
        true
    } else {
        let timestamps = old_meta["lastUsed"]
            .as_str()
            .is_some_and(|value| value.parse::<u64>().is_ok())
            && new_meta["lastUsed"]
                .as_str()
                .is_some_and(|value| value.parse::<u64>().is_ok());
        old_meta.as_object_mut().expect("meta").remove("lastUsed");
        new_meta.as_object_mut().expect("meta").remove("lastUsed");
        result.runtime == "native" && timestamps && old_meta == new_meta
    };
    let mut expected = before.clone();
    let mut actual = after.clone();
    for path in [journal_path, ".sd/meta.json"] {
        expected.worktree.remove(path);
        actual.worktree.remove(path);
    }
    (journal_ok && meta_ok, expected == actual, rows)
}

fn query(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    names: &BTreeMap<String, String>,
    scenario: &str,
    arguments: &[&str],
) -> Value {
    let repo = Repository::open(&fixture.cwd).expect("fixture repository");
    let mut walk = repo.revwalk().expect("fixture history");
    walk.push_head().expect("fixture HEAD walk");
    let measured = walk
        .inspect(|oid| {
            oid.as_ref().expect("fixture reachable object");
        })
        .count();
    assert_eq!(
        measured,
        names.len(),
        "G_SETUP: complete reachable label map"
    );
    let mut args = vec!["history".to_owned()];
    args.extend(arguments.iter().map(|arg| (*arg).to_owned()));
    let before = fixture.snapshot_origin();
    let result = fixture.run_public_at(runtime, "history", &args, &fixture.cwd, oracle);
    let after = fixture.snapshot_origin();
    let (diagnostics, preserved, journal) = protected(&before, &after, &result);
    let output: Value = serde_json::from_str(&result.stdout).expect("history terminal JSON");
    assert_eq!(output["command"], "history", "G_SETUP: command identity");
    assert_eq!(output["schemaVersion"], 2, "G_SETUP: schema");
    let mut payload = if result.success {
        output["data"].clone()
    } else {
        output["error"].clone()
    };
    normalize(&mut payload, names);
    let evidence = json!({
        "runtime": format!("{runtime:?}"), "scenario": scenario,
        "result": result, "payload": payload, "before": before, "after": after,
        "journal": journal, "diagnostics": diagnostics, "preserved": preserved,
        "commits": names, "measuredCommits": measured,
    });
    println!("HISTORY_STACK_EVIDENCE={evidence}");
    evidence
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle) -> Vec<Value> {
    let mut fixture = DisposableFixture::new(true);
    let repo = Repository::open(&fixture.cwd).expect("fixture repository");
    let seed = repo
        .head()
        .expect("seed HEAD")
        .peel_to_commit()
        .expect("seed");
    let mut names = BTreeMap::from([
        (seed.id().to_string(), "seed-second".to_owned()),
        (
            seed.parent_id(0).expect("seed root").to_string(),
            "seed-root".to_owned(),
        ),
    ]);
    for ordinal in 0..24 {
        commit(&repo, &format!("tail-{ordinal:02}"), &mut names);
    }
    let remote_base = repo
        .head()
        .expect("remote base")
        .target()
        .expect("base OID");
    repo.reference(
        "refs/remotes/origin/main",
        remote_base,
        false,
        "fixture cached base",
    )
    .expect("owned tracking ref");
    assert!(
        fixture.run(runtime, ControlCommand::Init, oracle).success,
        "G_SETUP: init"
    );
    setup(
        &fixture,
        runtime,
        oracle,
        &["reword", "-c", "default", "-d", "History controls"],
    );
    let mut records = Vec::new();
    for (scenario, args) in [
        ("unbound-default-tail", vec![]),
        ("explicit-three", vec!["-m", "3"]),
        ("explicit-zero", vec!["-m", "0"]),
        ("explicit-all", vec!["-m", "50"]),
        ("decimal-prefix", vec!["-m", "2suffix"]),
        ("empty-default", vec!["-m", ""]),
        ("positive-prefix", vec!["-m", "+2suffix"]),
        ("whitespace-prefix", vec!["-m", "\u{feff} 2suffix"]),
    ] {
        records.push(query(&fixture, runtime, oracle, &names, scenario, &args));
    }
    setup(
        &fixture,
        runtime,
        oracle,
        &["stream", "bind", "origin/main"],
    );
    commit(&repo, "default-local-one", &mut names);
    commit(&repo, "default-local-two", &mut names);
    let upstream = repo
        .find_branch("main", git2::BranchType::Local)
        .expect("main branch")
        .upstream()
        .err()
        .expect("fixture has only Soda binding");
    assert_eq!(
        upstream.code(),
        ErrorCode::NotFound,
        "G_SETUP: no Git upstream"
    );
    records.push(query(
        &fixture,
        runtime,
        oracle,
        &names,
        "bound-default",
        &[],
    ));
    setup(&fixture, runtime, oracle, &["stream", "create", "topic"]);
    setup(&fixture, runtime, oracle, &["stream", "switch", "topic"]);
    let topic_base = repo.head().expect("topic base").target().expect("base OID");
    let topic_first = commit(&repo, "topic-one", &mut names);
    let topic_tip = commit(&repo, "topic-two", &mut names);
    repo.reference(
        "refs/sd/streams/topic",
        topic_tip,
        true,
        "fixture named tip",
    )
    .expect("coherent stream ref");
    edit_stream(&fixture, "topic", |stream| {
        stream["tip"] = json!(topic_tip.to_string())
    });
    records.push(query(
        &fixture,
        runtime,
        oracle,
        &names,
        "named-current",
        &[],
    ));
    setup(
        &fixture,
        runtime,
        oracle,
        &["stream", "bind", "origin/topic"],
    );
    repo.reference(
        "refs/remotes/origin/topic",
        topic_first,
        false,
        "fixture tracking",
    )
    .expect("topic cached base");
    edit_stream(&fixture, "topic", |stream| {
        stream["pr"] = json!({
            "sourceRef": "refs/heads/topic", "targetRef": "refs/heads/main",
            "lastSeenRemoteTip": topic_first.to_string(),
        });
    });
    records.push(query(
        &fixture,
        runtime,
        oracle,
        &names,
        "named-bound-pr",
        &[],
    ));
    edit_stream(&fixture, "topic", |stream| {
        stream["baseSha"] = json!(topic_base.to_string())
    });
    records.push(query(
        &fixture,
        runtime,
        oracle,
        &names,
        "explicit-base-priority",
        &[],
    ));
    edit_stream(&fixture, "topic", |stream| {
        stream.as_object_mut().expect("stream").remove("baseSha");
        stream["lastPushedTip"] = json!(topic_first.to_string());
    });
    repo.find_reference("refs/remotes/origin/topic")
        .expect("cached ref")
        .delete()
        .expect("fixture removal");
    records.push(query(
        &fixture,
        runtime,
        oracle,
        &names,
        "named-last-pushed",
        &[],
    ));
    edit_stream(&fixture, "default", |stream| {
        stream["pr"] = json!({"lastSeenRemoteTip": remote_base.to_string()});
    });
    repo.find_reference("refs/remotes/origin/main")
        .expect("cached default")
        .delete()
        .expect("fixture removal");
    records.push(query(
        &fixture,
        runtime,
        oracle,
        &names,
        "default-pr-fallback",
        &[],
    ));
    repo.find_reference("refs/sd/streams/topic")
        .expect("named ref")
        .delete()
        .expect("fixture removal");
    records.push(query(
        &fixture,
        runtime,
        oracle,
        &names,
        "missing-named-ref",
        &[],
    ));
    drop(seed);
    drop(repo);
    let cleanup = fixture.cleanup();
    println!(
        "HISTORY_STACK_CLEANUP={}",
        json!({"runtime": format!("{runtime:?}"), "cleanup": cleanup})
    );
    assert_eq!(cleanup, Ok(()), "G_SETUP: explicit fixture cleanup");
    records
}

#[test]
#[ignore = "paired frozen/native history tail, stream identity and binding controls"]
fn history_stack_matches_public_queries() {
    let oracle = verify_frozen_oracle().expect("immutable reference");
    println!("HISTORY_STACK_ORACLE={}", pinned_oracle_evidence(&oracle));
    let reference = measure(ControlRuntime::Oracle, &oracle);
    let native = measure(ControlRuntime::Native, &oracle);
    assert_eq!(reference.len(), native.len(), "G_SETUP: paired queries");
    let mut failures = Vec::new();
    for (expected, actual) in reference.iter().zip(&native) {
        assert_eq!(
            expected["scenario"], actual["scenario"],
            "G_SETUP: scenario"
        );
        assert_eq!(expected["result"]["success"], true, "G_SETUP: {expected}");
        for row in [expected, actual] {
            assert_eq!(row["diagnostics"], true, "G_DIAGNOSTIC: {row}");
            assert_eq!(row["preserved"], true, "G_PRESERVATION: {row}");
        }
        if actual["result"]["success"] != expected["result"]["success"]
            || actual["payload"] != expected["payload"]
        {
            failures.push(json!({
                "scenario": expected["scenario"], "expected": expected["payload"],
                "actual": actual["payload"],
            }));
        }
    }
    assert!(
        failures.is_empty(),
        "G_HISTORY_STACK: {}",
        serde_json::to_string_pretty(&failures).expect("failures")
    );
}
