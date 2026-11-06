#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime,
    DisposableFixture, OriginSnapshot, VerifiedOracle,
};
use git2::{IndexAddOption, Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;

fn commit(
    repo: &Repository,
    label: &str,
    names: &mut BTreeMap<String, String>,
    parents: &[Oid],
    update_head: bool,
) -> Oid {
    let mut index = repo.index().expect("fixture index");
    index
        .add_all(["*"], IndexAddOption::DEFAULT, None)
        .expect("fixture additions");
    index.update_all(["*"], None).expect("fixture deletions");
    let tree_id = index.write_tree().expect("fixture tree");
    index.write().expect("fixture index write");
    let tree = repo.find_tree(tree_id).expect("fixture tree object");
    let parents = parents
        .iter()
        .map(|oid| repo.find_commit(*oid).expect("fixture parent"))
        .collect::<Vec<_>>();
    let parent_refs = parents.iter().collect::<Vec<_>>();
    let ordinal = i64::try_from(names.len()).expect("fixture commit ordinal");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_000 + ordinal, -240),
    )
    .expect("controlled fixture author/date/offset");
    let oid = repo
        .commit(
            update_head.then_some("HEAD"),
            &signature,
            &signature,
            label,
            &tree,
            &parent_refs,
        )
        .expect("owned fixture commit");
    names.insert(oid.to_string(), label.to_owned());
    oid
}

fn seed(fixture: &DisposableFixture) -> (BTreeMap<String, String>, usize) {
    let repo = Repository::open(&fixture.cwd).expect("owned repository");
    let second = repo
        .head()
        .expect("seed HEAD")
        .peel_to_commit()
        .expect("seed second");
    let mut names = BTreeMap::from([
        (second.id().to_string(), "seed-second".to_owned()),
        (
            second.parent_id(0).expect("seed root").to_string(),
            "seed-root".to_owned(),
        ),
    ]);
    for (path, bytes) in [
        ("merge-same.txt", "base\nkeep\n"),
        ("merge-resolved.txt", "base\nkeep\n"),
        ("eof.txt", "first\nold"),
        ("eol.txt", "first\nold\n"),
        ("boundary.txt", "left\nold\nright\n"),
        ("caf\u{e9}.txt", "base\nkeep\n"),
    ] {
        fs::write(fixture.cwd.join(path), bytes).expect("introduced file");
    }
    let introduced = commit(&repo, "introduce", &mut names, &[second.id()], true);
    fs::write(fixture.cwd.join("merge-same.txt"), b"side\nkeep\n").expect("side bytes");
    fs::write(fixture.cwd.join("merge-resolved.txt"), b"side\nkeep\n").expect("side bytes");
    let side = commit(&repo, "side", &mut names, &[introduced], false);
    fs::write(fixture.cwd.join("merge-same.txt"), b"main\nkeep\n").expect("main bytes");
    fs::write(fixture.cwd.join("merge-resolved.txt"), b"main\nkeep\n").expect("main bytes");
    let main = commit(&repo, "main", &mut names, &[introduced], true);
    fs::write(fixture.cwd.join("merge-resolved.txt"), b"resolved\nkeep\n")
        .expect("merge resolution");
    let merged = commit(&repo, "merge", &mut names, &[main, side], true);
    fs::write(fixture.cwd.join("eof.txt"), b"first\nnew").expect("EOF edit");
    fs::write(fixture.cwd.join("eol.txt"), b"first\nnew\n").expect("EOL edit");
    fs::write(fixture.cwd.join("boundary.txt"), b"left\nselected\nright\n")
        .expect("selected line edit");
    fs::write(fixture.cwd.join("caf\u{e9}.txt"), b"changed\nkeep\n").expect("Unicode-path edit");
    let edited = commit(&repo, "edits", &mut names, &[merged], true);
    fs::write(fixture.cwd.join("boundary.txt"), b"selected\nright\n")
        .expect("deletion at selected-range boundary");
    let deleted = commit(&repo, "delete-prefix", &mut names, &[edited], true);
    fs::rename(
        fixture.cwd.join("caf\u{e9}.txt"),
        fixture.cwd.join("renamed caf\u{e9}.txt"),
    )
    .expect("owned exact Unicode-path rename");
    let renamed = commit(&repo, "rename", &mut names, &[deleted], true);
    assert_eq!(repo.head().expect("HEAD").target(), Some(renamed));
    let mut walk = repo.revwalk().expect("fixture history measurement");
    walk.push_head().expect("fixture history tip");
    let measured = walk
        .inspect(|oid| {
            oid.as_ref().expect("fixture history object");
        })
        .count();
    assert_eq!(measured, names.len(), "G_SETUP: complete commit label map");
    (names, measured)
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
        && rows[0]["command"] == "filelog"
        && rows[0]["argv"] == json!(argv)
        && rows[0]["cwd"] == result.cwd
        && rows[0]["eventId"]
            .as_str()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        && rows[1]["eventId"] == rows[0]["eventId"]
        && rows[1]["status"] == if result.success { "ok" } else { "error" }
        && rows[1]["exitCode"] == json!(result.exit_code);
    let mut old_meta: Value = serde_json::from_slice(
        before.worktree[".sd/meta.json"]
            .bytes()
            .expect("meta bytes"),
    )
    .expect("meta JSON");
    let mut new_meta: Value =
        serde_json::from_slice(after.worktree[".sd/meta.json"].bytes().expect("meta bytes"))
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

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle) -> Vec<Value> {
    let mut fixture = DisposableFixture::new(true);
    let (names, measured) = seed(&fixture);
    assert!(
        fixture.run(runtime, ControlCommand::Init, oracle).success,
        "G_SETUP: init"
    );
    let prime = fixture.run_public_at(
        runtime,
        "reword",
        &[
            "reword".to_owned(),
            "-c".to_owned(),
            "default".to_owned(),
            "-d".to_owned(),
            "File history graph controls".to_owned(),
        ],
        &fixture.cwd,
        oracle,
    );
    assert!(prime.success, "G_SETUP: journal prefix: {prime:?}");
    let cases = [
        ("merge-same", vec!["-l", "1,1", "merge-same.txt"]),
        ("merge-resolved", vec!["-l", "1,1", "merge-resolved.txt"]),
        ("eof", vec!["-l", "2,2", "eof.txt"]),
        ("eof-context", vec!["-l", "1,2", "eof.txt"]),
        ("eol", vec!["-l", "2,2", "eol.txt"]),
        ("delete-boundary", vec!["-l", "1,1", "boundary.txt"]),
        ("delete-full", vec!["-l", "1,2", "boundary.txt"]),
        ("unicode-rename", vec!["-l", "1,1", "renamed caf\u{e9}.txt"]),
        ("unicode-ordinary", vec!["renamed caf\u{e9}.txt"]),
        ("merge-ordinary", vec!["merge-resolved.txt"]),
        ("ordinary-prefix-limit", vec!["-m", "1suffix", "eol.txt"]),
        ("ordinary-zero-limit", vec!["-m", "0", "eol.txt"]),
    ];
    let mut records = Vec::new();
    for (label, arguments) in cases {
        let mut args = vec!["filelog".to_owned()];
        args.extend(arguments.into_iter().map(str::to_owned));
        let before = fixture.snapshot_origin();
        let result = fixture.run_public_at(runtime, "filelog", &args, &fixture.cwd, oracle);
        let after = fixture.snapshot_origin();
        let (diagnostics, preserved, journal) = protected(&before, &after, &result);
        let output: Value = serde_json::from_str(&result.stdout).expect("filelog terminal JSON");
        assert_eq!(output["command"], "filelog", "G_SETUP: command identity");
        assert_eq!(output["schemaVersion"], 2, "G_SETUP: schema");
        let mut payload = if result.success {
            output["data"].clone()
        } else {
            output["error"].clone()
        };
        normalize(&mut payload, &names);
        let evidence = json!({
            "runtime": format!("{runtime:?}"), "scenario": label,
            "result": result, "payload": payload, "before": before, "after": after,
            "journal": journal, "diagnostics": diagnostics, "preserved": preserved,
            "commits": names, "measuredCommits": measured,
        });
        println!("FILE_HISTORY_GRAPH_EVIDENCE={evidence}");
        records.push(evidence);
    }
    let cleanup = fixture.cleanup();
    println!(
        "FILE_HISTORY_GRAPH_CLEANUP={}",
        json!({"runtime": format!("{runtime:?}"), "cleanup": cleanup})
    );
    assert_eq!(cleanup, Ok(()), "G_SETUP: explicit fixture cleanup");
    records
}

#[test]
#[ignore = "paired immutable-reference/native EOF, quoting and graph filelog controls"]
fn file_history_graph_matches_public_queries() {
    let oracle = verify_frozen_oracle().expect("immutable reference");
    println!(
        "FILE_HISTORY_GRAPH_ORACLE={}",
        pinned_oracle_evidence(&oracle)
    );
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
                "scenario": expected["scenario"],
                "expected": expected["payload"], "actual": actual["payload"],
            }));
        }
    }
    assert!(
        failures.is_empty(),
        "G_FILE_HISTORY_GRAPH: {}",
        serde_json::to_string_pretty(&failures).expect("failures")
    );
}
