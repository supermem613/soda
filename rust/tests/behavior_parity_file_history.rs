#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime,
    DisposableFixture, OriginSnapshot, VerifiedOracle,
};
use git2::{IndexAddOption, Repository, Signature, Time};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;

fn commit(repo: &Repository, label: &str, names: &mut BTreeMap<String, String>) {
    let mut index = repo.index().expect("fixture index");
    index
        .add_all(["*"], IndexAddOption::DEFAULT, None)
        .expect("fixture additions");
    index.update_all(["*"], None).expect("fixture deletions");
    let tree_id = index.write_tree().expect("fixture tree");
    index.write().expect("fixture index write");
    let tree = repo.find_tree(tree_id).expect("fixture tree object");
    let parent = repo
        .head()
        .expect("fixture HEAD")
        .peel_to_commit()
        .expect("fixture parent");
    let ordinal = i64::try_from(names.len()).expect("fixture commit ordinal");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_000 + ordinal, 330),
    )
    .expect("controlled fixture author/date/offset");
    let oid = repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            label,
            &tree,
            &[&parent],
        )
        .expect("owned fixture commit");
    names.insert(oid.to_string(), label.to_owned());
}

fn seed(fixture: &DisposableFixture) -> (BTreeMap<String, String>, usize) {
    let repo = Repository::open(&fixture.cwd).expect("owned repository");
    let mut names = BTreeMap::new();
    let second = repo
        .head()
        .expect("seed HEAD")
        .peel_to_commit()
        .expect("seed second");
    names.insert(second.id().to_string(), "seed-second".to_owned());
    names.insert(
        second.parent_id(0).expect("seed root").to_string(),
        "seed-root".to_owned(),
    );
    let old = fixture.cwd.join("a-old.txt");
    let current = fixture.cwd.join("a.txt");
    let other = fixture.cwd.join("b.txt");
    fs::write(&old, b"alpha\nneedle\nomega\n").expect("introduced file");
    fs::write(&other, b"base-b\n").expect("second file");
    commit(&repo, "introduce", &mut names);
    fs::write(&old, b"beta\nneedle\nomega\n").expect("selected-line edit");
    commit(&repo, "replace-alpha", &mut names);
    fs::write(&other, b"other-b\n").expect("unrelated edit");
    commit(&repo, "other-edit", &mut names);
    fs::write(&old, b"prefix\nbeta\nneedle\nomega\n").expect("line insertion");
    commit(&repo, "insert-prefix", &mut names);
    fs::write(&old, b"prefix\nbeta\nneedle moved\nomega\n").expect("same-count search edit");
    commit(&repo, "same-needle-count", &mut names);
    fs::write(&old, b"prefix\nbeta\nneedle moved\nneedle\nomega\n").expect("search addition");
    commit(&repo, "add-needle", &mut names);
    fs::write(&old, b"prefix\nbeta\nomega\n").expect("search removal");
    commit(&repo, "remove-needle", &mut names);
    fs::rename(&old, &current).expect("owned exact rename");
    commit(&repo, "rename-a", &mut names);
    fs::write(&current, b"prefix\nlatest\nomega\n").expect("renamed selected-line edit");
    commit(&repo, "replace-beta", &mut names);
    fs::write(&other, b"late-b\n").expect("unrelated tip");
    commit(&repo, "other-tip", &mut names);
    // The frozen default is 25. One more matching revision proves truncation.
    for ordinal in 0..26 {
        fs::write(&current, format!("prefix\nlatest\ntail {ordinal}\n")).expect("tail bytes");
        commit(&repo, &format!("tail-{ordinal}"), &mut names);
    }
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

fn sidecar(snapshot: &OriginSnapshot, path: &str) -> Value {
    serde_json::from_slice(snapshot.worktree[path].bytes().expect("sidecar bytes"))
        .expect("sidecar JSON")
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
    let mut old_meta = sidecar(before, ".sd/meta.json");
    let mut new_meta = sidecar(after, ".sd/meta.json");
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

fn queries(measured: usize) -> Vec<(&'static str, bool, Vec<String>)> {
    let mut cases = vec![
        ("default", true, vec!["a.txt"]),
        ("limit-one", true, vec!["-m", "1", "a.txt"]),
        ("multiple", true, vec!["a.txt", "b.txt"]),
        ("glob", true, vec!["?.txt"]),
        ("depot", true, vec!["//depot/a.txt"]),
        ("pickaxe", true, vec!["-s", "needle", "a.txt"]),
        (
            "pickaxe-empty-result",
            true,
            vec!["-s", "absent-search-text", "a.txt"],
        ),
        ("missing-ordinary", true, vec!["missing.txt"]),
        ("line", true, vec!["-l", "2,2", "a.txt"]),
        ("line-limit", true, vec!["-m", "1", "-l", "2,2", "a.txt"]),
        ("line-full-range", true, vec!["-l", "1,3", "a.txt"]),
        ("line-out-of-range", false, vec!["-l", "4,4", "a.txt"]),
        ("line-wildcard", false, vec!["-l", "1,1", "*.txt"]),
        ("line-missing", false, vec!["-l", "1,1", "missing.txt"]),
        ("bad-range", false, vec!["-l", "x,1", "a.txt"]),
        ("reversed-range", false, vec!["-l", "2,1", "a.txt"]),
        ("zero-range", false, vec!["-l", "0,1", "a.txt"]),
        (
            "unsafe-range",
            false,
            vec!["-l", "9007199254740992,9007199254740992", "a.txt"],
        ),
        (
            "conflicting",
            false,
            vec!["-s", "needle", "-l", "1,1", "a.txt"],
        ),
        ("empty-search", false, vec!["-s", "", "a.txt"]),
        ("line-multiple", false, vec!["-l", "1,1", "a.txt", "b.txt"]),
        (
            "line-zero-limit",
            false,
            vec!["-m", "0", "-l", "1,1", "a.txt"],
        ),
        (
            "line-malformed-limit",
            false,
            vec!["-m", "1suffix", "-l", "1,1", "a.txt"],
        ),
    ]
    .into_iter()
    .map(|(label, success, args)| {
        let mut command = vec!["filelog".to_owned()];
        command.extend(args.into_iter().map(str::to_owned));
        (label, success, command)
    })
    .collect::<Vec<_>>();
    cases.push((
        "all",
        true,
        vec![
            "filelog".to_owned(),
            "-m".to_owned(),
            measured.to_string(),
            "a.txt".to_owned(),
        ],
    ));
    cases.push((
        "line-full-all",
        true,
        vec![
            "filelog".to_owned(),
            "-m".to_owned(),
            measured.to_string(),
            "-l".to_owned(),
            "1,3".to_owned(),
            "a.txt".to_owned(),
        ],
    ));
    cases
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle) -> Vec<Value> {
    let mut fixture = DisposableFixture::new(true);
    let (names, measured) = seed(&fixture);
    let init = fixture.run(runtime, ControlCommand::Init, oracle);
    assert!(init.success, "G_SETUP: {init:?}");
    let prime = fixture.run_public_at(
        runtime,
        "reword",
        &[
            "reword".to_owned(),
            "-c".to_owned(),
            "default".to_owned(),
            "-d".to_owned(),
            "File history controls".to_owned(),
        ],
        &fixture.cwd,
        oracle,
    );
    assert!(prime.success, "G_SETUP: {prime:?}");
    let mut records = Vec::new();
    for (label, success, args) in queries(measured) {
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
            "runtime": format!("{runtime:?}"), "scenario": label, "expectedSuccess": success,
            "result": result, "payload": payload, "before": before, "after": after,
            "journal": journal, "diagnostics": diagnostics, "preserved": preserved,
            "commits": names, "measuredCommits": measured,
        });
        println!("FILE_HISTORY_EVIDENCE={evidence}");
        records.push(evidence);
    }
    let cleanup = fixture.cleanup();
    println!(
        "FILE_HISTORY_CLEANUP={}",
        json!({"runtime": format!("{runtime:?}"), "cleanup": cleanup})
    );
    assert_eq!(cleanup, Ok(()), "G_SETUP: explicit fixture cleanup");
    records
}

#[test]
#[ignore = "paired immutable-reference/native filelog query and line-history campaign"]
fn file_history_matches_public_queries_and_rejections() {
    let oracle = verify_frozen_oracle().expect("immutable reference");
    println!("FILE_HISTORY_ORACLE={}", pinned_oracle_evidence(&oracle));
    let reference = measure(ControlRuntime::Oracle, &oracle);
    let native = measure(ControlRuntime::Native, &oracle);
    assert_eq!(reference.len(), native.len(), "G_SETUP: paired queries");
    let mut failures = Vec::new();
    for (expected, actual) in reference.iter().zip(&native) {
        assert_eq!(
            expected["scenario"], actual["scenario"],
            "G_SETUP: scenario"
        );
        assert_eq!(
            expected["result"]["success"], expected["expectedSuccess"],
            "G_SETUP: reference contract: {expected}"
        );
        for row in [expected, actual] {
            assert_eq!(row["diagnostics"], true, "G_DIAGNOSTIC: {row}");
            assert_eq!(row["preserved"], true, "G_PRESERVATION: {row}");
        }
        if actual["result"]["success"] != expected["result"]["success"]
            || actual["payload"] != expected["payload"]
        {
            failures.push(json!({"scenario": expected["scenario"], "reference": expected["payload"], "native": actual["payload"]}));
        }
    }
    let default = reference
        .iter()
        .find(|row| row["scenario"] == "default")
        .expect("default control");
    assert_eq!(
        default["payload"]["files"][0]["revisions"]
            .as_array()
            .expect("revisions")
            .len(),
        25
    );
    let one = reference
        .iter()
        .find(|row| row["scenario"] == "limit-one")
        .expect("one control");
    assert_eq!(
        one["payload"]["files"][0]["revisions"]
            .as_array()
            .expect("revisions")
            .len(),
        1
    );
    let search = reference
        .iter()
        .find(|row| row["scenario"] == "pickaxe")
        .expect("pickaxe control");
    let changes = search["payload"]["files"][0]["revisions"]
        .as_array()
        .expect("pickaxe revisions")
        .iter()
        .map(|row| row["cl"].as_str().expect("commit label"))
        .collect::<Vec<_>>();
    assert_eq!(
        changes,
        ["remove-needle", "add-needle", "introduce"],
        "G_SETUP: pickaxe counts and rename following"
    );
    assert!(failures.is_empty(), "G12_FILE_HISTORY: {}", json!(failures));
}
