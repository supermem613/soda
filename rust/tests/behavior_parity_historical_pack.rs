#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime,
    DisposableFixture, OriginSnapshot, VerifiedOracle,
};
use git2::{Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::dpk::{read_archive, DpkAction, DpkFileType, DpkRecord};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug)]
enum Scenario {
    Head,
    Full,
    Abbreviated,
    Older,
    PendingHead,
    DefaultFirst,
    SoleNamed,
    Ambiguous,
    Unknown,
    Initial,
    Merge,
    Empty,
    Blob,
}

fn public(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    label: &'static str,
    args: Vec<String>,
) -> CommandRecord {
    fixture.run_public_at(runtime, label, &args, &fixture.cwd, oracle)
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn require(record: CommandRecord) -> CommandRecord {
    assert!(record.success, "G_SETUP: {record:?}");
    record
}

fn sidecar(snapshot: &OriginSnapshot, path: &str) -> Value {
    serde_json::from_slice(snapshot.worktree[path].bytes().expect("sidecar bytes"))
        .expect("sidecar JSON")
}

fn inventory(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(root)
        .expect("owned artifact inventory")
        .map(|entry| entry.expect("artifact entry"))
        .filter(|entry| entry.file_type().expect("artifact entry type").is_file())
        .map(|entry| {
            (
                entry
                    .file_name()
                    .to_str()
                    .expect("UTF-8 artifact name")
                    .to_owned(),
                fs::read(entry.path()).expect("artifact bytes"),
            )
        })
        .collect()
}

fn diagnostic_rows(before: &OriginSnapshot, after: &OriginSnapshot) -> Vec<Value> {
    let path = ".sd/journal/0000000001.ndjson";
    let old = before.worktree[path]
        .bytes()
        .expect("initial command journal");
    let new = after.worktree[path]
        .bytes()
        .expect("terminal command journal");
    assert!(new.starts_with(old), "G_DIAGNOSTIC: journal prefix");
    new[old.len()..]
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).expect("journal record"))
        .collect()
}

fn protected(
    before: &OriginSnapshot,
    after: &OriginSnapshot,
    result: &CommandRecord,
) -> (bool, bool, Vec<Value>) {
    let rows = diagnostic_rows(before, after);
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
        && rows[0]["command"] == "pack"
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
            .is_some_and(|s| s.parse::<u64>().is_ok())
            && new_meta["lastUsed"]
                .as_str()
                .is_some_and(|s| s.parse::<u64>().is_ok());
        old_meta.as_object_mut().expect("meta").remove("lastUsed");
        new_meta.as_object_mut().expect("meta").remove("lastUsed");
        result.runtime == "native" && timestamps && old_meta == new_meta
    };
    let mut expected = before.clone();
    let mut actual = after.clone();
    for path in [".sd/journal/0000000001.ndjson", ".sd/meta.json"] {
        expected.worktree.remove(path);
        actual.worktree.remove(path);
    }
    (journal_ok && meta_ok, expected == actual, rows)
}

fn record(
    path: &str,
    action: DpkAction,
    file_type: DpkFileType,
    orig: Option<&[u8]>,
    changed: Option<&[u8]>,
) -> DpkRecord {
    DpkRecord::new(
        0,
        action.clone(),
        file_type,
        format!("//depot/{path}"),
        if action == DpkAction::Add { 0 } else { 1 },
        format!("//depot/{path}"),
        orig.map(<[u8]>::to_vec),
        changed.map(<[u8]>::to_vec),
        None,
    )
}

fn order(mut records: Vec<DpkRecord>) -> Vec<DpkRecord> {
    records.sort_by(|a, b| a.depot_path.cmp(&b.depot_path));
    for (index, record) in records.iter_mut().enumerate() {
        record.seqno = u32::try_from(index).expect("fixture record sequence");
    }
    records
}

fn expected_history() -> Vec<DpkRecord> {
    let mut boundary_binary = vec![b'a'; 8192];
    *boundary_binary.last_mut().expect("binary boundary") = 0;
    let mut boundary_text = vec![b'a'; 8192];
    boundary_text.push(0);
    order(vec![
        record(
            "add.bin",
            DpkAction::Add,
            DpkFileType::Binary,
            None,
            Some(&[0, 255]),
        ),
        record(
            "add.txt",
            DpkAction::Add,
            DpkFileType::Text,
            None,
            Some(b"added\n"),
        ),
        record(
            "boundary-bin.dat",
            DpkAction::Add,
            DpkFileType::Binary,
            None,
            Some(&boundary_binary),
        ),
        record(
            "boundary-text.dat",
            DpkAction::Add,
            DpkFileType::Text,
            None,
            Some(&boundary_text),
        ),
        record(
            "delete.bin",
            DpkAction::Delete,
            DpkFileType::Binary,
            None,
            None,
        ),
        record(
            "delete.txt",
            DpkAction::Delete,
            DpkFileType::Text,
            Some(b"delete baseline\n"),
            None,
        ),
        record(
            "nonutf.dat",
            DpkAction::Add,
            DpkFileType::Text,
            None,
            Some(&[255, 254]),
        ),
        record(
            "tracked.txt",
            DpkAction::Edit,
            DpkFileType::Text,
            Some(b"second\n"),
            Some(b"submitted\n"),
        ),
    ])
}

fn baseline(fixture: &DisposableFixture) -> Oid {
    let repo = Repository::open(&fixture.cwd).expect("seed repository");
    fs::write(fixture.cwd.join("delete.txt"), b"delete baseline\n")
        .expect("deletion text baseline");
    fs::write(fixture.cwd.join("delete.bin"), [0, 42]).expect("deletion binary baseline");
    let mut index = repo.index().expect("baseline index");
    index
        .add_path(Path::new("delete.txt"))
        .expect("baseline text index");
    index
        .add_path(Path::new("delete.bin"))
        .expect("baseline binary index");
    index.write().expect("write baseline index");
    let tree = repo
        .find_tree(index.write_tree().expect("baseline tree"))
        .expect("tree");
    let parent = repo
        .head()
        .expect("baseline HEAD")
        .peel_to_commit()
        .expect("commit");
    let author = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(parent.time().seconds() + 1, 0),
    )
    .expect("fixture identity");
    repo.commit(
        Some("HEAD"),
        &author,
        &author,
        "historical export baseline",
        &tree,
        &[&parent],
    )
    .expect("actual baseline commit")
}

fn commit_tag(repo: &Repository, target: Oid, name: &str, merge: bool) {
    let parent = repo.find_commit(target).expect("tag parent");
    let second = parent.parent(0).expect("second merge parent");
    let tree = parent.tree().expect("tag tree");
    let author = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(parent.time().seconds() + 1, 0),
    )
    .expect("tag identity");
    let parents = if merge {
        vec![&parent, &second]
    } else {
        vec![&parent]
    };
    let oid = repo
        .commit(None, &author, &author, name, &tree, &parents)
        .expect("real tag commit");
    repo.reference(
        &format!("refs/tags/{name}"),
        oid,
        false,
        "owned fixture tag",
    )
    .expect("tag ref");
}

fn replay(
    source: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    archive: &Path,
    parent: Oid,
    expected: &[DpkRecord],
) -> Value {
    let mut recipient = DisposableFixture::new(false);
    {
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.disable_filters(true);
        let repo = git2::build::RepoBuilder::new()
            .with_checkout(checkout)
            .clone(
                source.cwd.to_str().expect("source fixture path"),
                &recipient.cwd,
            )
            .expect("owned independent recipient clone");
        repo.config()
            .expect("recipient config")
            .set_bool("core.autocrlf", false)
            .expect("recipient EOL");
        repo.reference("refs/heads/main", parent, true, "owned recipient parent")
            .expect("recipient parent ref");
        repo.set_head("refs/heads/main")
            .expect("recipient attached HEAD");
        repo.checkout_head(Some(
            git2::build::CheckoutBuilder::new()
                .force()
                .disable_filters(true),
        ))
        .expect("recipient parent checkout");
        let tree = repo
            .head()
            .expect("recipient HEAD")
            .peel_to_tree()
            .expect("recipient parent tree");
        for entry in repo.index().expect("recipient index").iter() {
            let path = std::str::from_utf8(&entry.path).expect("fixture index path");
            assert_eq!(
                tree.get_path(Path::new(path))
                    .expect("recipient parent entry")
                    .id(),
                entry.id,
                "G_SETUP: recipient index matches parent tree"
            );
            assert_eq!(
                fs::read(recipient.cwd.join(path)).expect("recipient parent file"),
                repo.find_blob(entry.id)
                    .expect("recipient parent blob")
                    .content(),
                "G_SETUP: recipient has exact raw parent bytes at {path}"
            );
        }
    }
    let init = require(recipient.run(runtime, ControlCommand::Init, oracle));
    let before = recipient.snapshot_origin();
    let apply = public(
        &recipient,
        runtime,
        oracle,
        "apply",
        vec![
            "apply".to_owned(),
            archive.to_str().expect("archive path").to_owned(),
            "-c".to_owned(),
            "imported".to_owned(),
        ],
    );
    let after = recipient.snapshot_origin();
    if !apply.success {
        let cleanup = recipient.cleanup();
        return json!({
            "init": init, "apply": apply, "before": before, "after": after,
            "rowsExact": false, "bytesExact": false,
            "headEqual": before.head == after.head, "refsEqual": before.refs == after.refs,
            "indexEqual": before.index == after.index, "cleanup": cleanup,
        });
    }
    let reopened = sidecar(&after, ".sd/worktrees/main/pending.json");
    let mut actual_rows = reopened["changelists"]["imported"]["files"]
        .as_array()
        .expect("durable imported files")
        .iter()
        .map(|row| {
            json!({
                "path": row["depotPath"], "action": row["action"], "type": row["type"],
            })
        })
        .collect::<Vec<_>>();
    actual_rows.sort_by_key(|row| row["path"].as_str().expect("depot path").to_owned());
    let expected_rows = expected.iter().map(|record| json!({
        "path": record.depot_path,
        "action": match record.action { DpkAction::Add => "add", DpkAction::Edit => "edit", DpkAction::Delete => "delete", _ => panic!("fixture action") },
        "type": if record.file_type == DpkFileType::Text { "text" } else { "binary" },
    })).collect::<Vec<_>>();
    let mut expected_files = before
        .worktree
        .iter()
        .filter(|(path, _)| !path.starts_with(".sd/"))
        .map(|(path, state)| {
            (
                path.clone(),
                state.bytes().expect("parent worktree bytes").to_vec(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    for record in expected {
        let path = record
            .depot_path
            .strip_prefix("//depot/")
            .expect("fixture depot");
        match &record.changed {
            Some(bytes) => {
                expected_files.insert(path.to_owned(), bytes.clone());
            }
            None => {
                expected_files.remove(path);
            }
        }
    }
    let actual_files = after
        .worktree
        .iter()
        .filter(|(path, _)| !path.starts_with(".sd/"))
        .map(|(path, state)| {
            (
                path.clone(),
                state.bytes().expect("recipient bytes").to_vec(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let cleanup = recipient.cleanup();
    json!({
        "init": init, "apply": apply, "before": before, "after": after, "pending": reopened,
        "rowsExact": actual_rows == expected_rows, "bytesExact": actual_files == expected_files,
        "headEqual": before.head == after.head, "refsEqual": before.refs == after.refs,
        "indexEqual": before.index == after.index, "cleanup": cleanup,
    })
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle, scenario: Scenario) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let initial = {
        let repo = Repository::open(&fixture.cwd).expect("fixture seed");
        let oid = repo
            .head()
            .expect("seed HEAD")
            .peel_to_commit()
            .expect("seed commit")
            .parent_id(0)
            .expect("root");
        oid
    };
    let older = Repository::open(&fixture.cwd)
        .expect("seed")
        .head()
        .expect("HEAD")
        .target()
        .expect("OID");
    let submitted_parent = baseline(&fixture);
    let init = require(fixture.run(runtime, ControlCommand::Init, oracle));
    let expected_submitted = expected_history();
    for record in &expected_submitted {
        let path = fixture
            .cwd
            .join(record.depot_path.strip_prefix("//depot/").expect("depot"));
        match &record.changed {
            Some(bytes) => fs::write(path, bytes).expect("owned submitted bytes"),
            None => fs::remove_file(path).expect("owned submitted deletion"),
        }
    }
    let submit = require(public(
        &fixture,
        runtime,
        oracle,
        "submit",
        strings(&["submit", "-d", "Historical export"]),
    ));
    let submitted = Repository::open(&fixture.cwd)
        .expect("submitted repository")
        .head()
        .expect("HEAD")
        .target()
        .expect("submitted OID");
    fs::write(fixture.cwd.join("tracked.txt"), b"WIP\n").expect("unrelated tracked WIP");
    fs::write(fixture.cwd.join("wip.txt"), b"named WIP\n").expect("unrelated named WIP");
    let tracked_cl = match scenario {
        Scenario::PendingHead => "HEAD",
        Scenario::DefaultFirst => "default",
        _ => "wip",
    };
    let tracked = require(public(
        &fixture,
        runtime,
        oracle,
        "assign",
        strings(&["assign", "-c", tracked_cl, "tracked.txt"]),
    ));
    let named_cl = if matches!(scenario, Scenario::Ambiguous) {
        "other"
    } else {
        "wip"
    };
    let named = require(public(
        &fixture,
        runtime,
        oracle,
        "assign",
        strings(&["assign", "-c", named_cl, "wip.txt"]),
    ));
    let description = require(public(
        &fixture,
        runtime,
        oracle,
        "reword",
        strings(&["reword", "-c", tracked_cl, "-d", "Pending export"]),
    ));
    let sha = submitted.to_string();
    let operand = match scenario {
        Scenario::Head | Scenario::PendingHead => Some("HEAD".to_owned()),
        Scenario::Full => Some(sha.clone()),
        Scenario::Abbreviated => {
            let repo = Repository::open(&fixture.cwd).expect("abbreviation repository");
            Some(
                (1..=sha.len())
                    .map(|length| &sha[..length])
                    .find(|candidate| {
                        repo.revparse_single(candidate)
                            .is_ok_and(|object| object.id() == submitted)
                    })
                    .expect("measured unique resolvable abbreviation")
                    .to_owned(),
            )
        }
        Scenario::Older => Some(older.to_string()),
        Scenario::Unknown => Some("missing-history-revision".to_owned()),
        Scenario::Initial => Some(initial.to_string()),
        Scenario::Merge | Scenario::Empty => {
            let repo = Repository::open(&fixture.cwd).expect("commit tag repository");
            let name = if matches!(scenario, Scenario::Merge) {
                "owned-merge"
            } else {
                "owned-empty"
            };
            commit_tag(&repo, submitted, name, matches!(scenario, Scenario::Merge));
            Some(name.to_owned())
        }
        Scenario::Blob => {
            let repo = Repository::open(&fixture.cwd).expect("blob tag repository");
            let oid = repo.blob(b"not a commit\n").expect("actual blob");
            repo.reference("refs/tags/owned-blob", oid, false, "owned blob tag")
                .expect("blob tag");
            Some("owned-blob".to_owned())
        }
        Scenario::DefaultFirst | Scenario::SoleNamed | Scenario::Ambiguous => None,
    };
    let historical = matches!(
        scenario,
        Scenario::Head | Scenario::Full | Scenario::Abbreviated | Scenario::Older
    );
    let expected_records = match scenario {
        Scenario::Head | Scenario::Full | Scenario::Abbreviated => expected_submitted,
        Scenario::Older => order(vec![record(
            "tracked.txt",
            DpkAction::Edit,
            DpkFileType::Text,
            Some(b"base\n"),
            Some(b"second\n"),
        )]),
        Scenario::PendingHead | Scenario::DefaultFirst => order(vec![record(
            "tracked.txt",
            DpkAction::Edit,
            DpkFileType::Text,
            Some(b"submitted\n"),
            Some(b"WIP\n"),
        )]),
        Scenario::SoleNamed => order(vec![
            record(
                "tracked.txt",
                DpkAction::Edit,
                DpkFileType::Text,
                Some(b"submitted\n"),
                Some(b"WIP\n"),
            ),
            record(
                "wip.txt",
                DpkAction::Add,
                DpkFileType::Text,
                None,
                Some(b"named WIP\n"),
            ),
        ]),
        _ => Vec::new(),
    };
    let expected_cl = match scenario {
        Scenario::Older => older.to_string(),
        Scenario::PendingHead => "HEAD".to_owned(),
        Scenario::DefaultFirst => "default".to_owned(),
        Scenario::SoleNamed => "wip".to_owned(),
        _ => submitted.to_string(),
    };
    let before = fixture.snapshot_origin();
    let pending = sidecar(&before, ".sd/worktrees/main/pending.json");
    let root = fixture.home.parent().expect("owned root");
    let output = root.join("historical.dpk");
    let artifacts_before = inventory(root);
    let mut args = vec!["pack".to_owned()];
    if let Some(operand) = &operand {
        args.push(operand.clone());
    }
    args.extend([
        "-o".to_owned(),
        output.to_str().expect("owned output path").to_owned(),
    ]);
    let result = public(&fixture, runtime, oracle, "pack", args);
    let after = fixture.snapshot_origin();
    let artifacts_after = inventory(root);
    let (diagnostics, preserved, journal) = protected(&before, &after, &result);
    let mut archive_evidence = Value::Null;
    let mut facets_exact = false;
    let mut metadata_exact = false;
    let mut roundtrip = Value::Null;
    let mut cross_written = Value::Null;
    let mut readers = Vec::new();
    if result.success {
        let archive = read_archive(&output).expect("decode actual public package");
        facets_exact = archive.manifest.records == expected_records;
        let description = if historical {
            Repository::open(&fixture.cwd)
                .expect("source description")
                .find_commit(if matches!(scenario, Scenario::Older) {
                    older
                } else {
                    submitted
                })
                .expect("actual submitted commit")
                .message()
                .expect("commit description")
                .trim_end_matches('\n')
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        } else {
            pending["changelists"][&expected_cl]["description"]
                .as_str()
                .expect("pending description")
                .lines()
                .map(str::to_owned)
                .collect()
        };
        let provenance = &archive.manifest.provenance;
        let data: Value = serde_json::from_str(&result.stdout).expect("public pack JSON");
        metadata_exact = archive.manifest.descriptions == description
            && data["data"][0]["cl"] == expected_cl
            && data["data"][0]["inferred"] == operand.is_none()
            && provenance.get("sourceRepoRoot") == fixture.cwd.to_str().map(str::to_owned).as_ref()
            && provenance.get("sourceWorktree").map(String::as_str) == Some("main")
            && provenance.get("sourceStream").map(String::as_str) == Some("default")
            && provenance.get("sourceSidequest").map(String::as_str) == Some("")
            && provenance.get("sourceHead") == Some(&submitted.to_string())
            && provenance.get("sourceRef").map(String::as_str) == Some("refs/heads/main")
            && provenance.get("journalEventId")
                == journal[0]["eventId"].as_str().map(str::to_owned).as_ref();
        archive_evidence = json!({
            "version": archive.manifest.version, "port": archive.manifest.port,
            "user": archive.manifest.user, "client": archive.manifest.client,
            "datime": archive.manifest.datime, "description": archive.manifest.descriptions,
            "provenance": archive.manifest.provenance,
            "records": archive.manifest.records.iter().map(|record| json!({
                "sequence": record.seqno, "action": format!("{:?}", record.action),
                "type": format!("{:?}", record.file_type), "ocd": record.ocd,
                "depot": record.depot_path, "mapped": record.mapped_path, "baseRev": record.base_rev,
                "orig": record.orig, "changed": record.changed, "diff": record.diff,
            })).collect::<Vec<_>>(),
        });
        for flag in ["-i", "-v"] {
            readers.push(require(public(
                &fixture,
                runtime,
                oracle,
                "pack read",
                vec![
                    "pack".to_owned(),
                    flag.to_owned(),
                    output.to_str().expect("artifact path").to_owned(),
                ],
            )));
        }
        let parent = if matches!(scenario, Scenario::Older) {
            initial
        } else if historical {
            submitted_parent
        } else {
            submitted
        };
        roundtrip = replay(
            &fixture,
            runtime,
            oracle,
            &output,
            parent,
            &expected_records,
        );
        if historical {
            let reader = match runtime {
                ControlRuntime::Oracle => ControlRuntime::Native,
                ControlRuntime::Native => ControlRuntime::Oracle,
            };
            cross_written = replay(&fixture, reader, oracle, &output, parent, &expected_records);
        }
    }
    let expected_error = match scenario {
        Scenario::Ambiguous => {
            Some("ambiguous pending changelist; candidates: other, wip.".to_owned())
        }
        Scenario::Unknown | Scenario::Blob => Some(format!(
            "Change {} unknown.",
            operand.as_deref().expect("rejected operand")
        )),
        Scenario::Initial => Some(format!("cannot pack initial commit {initial} (no parent).")),
        Scenario::Merge => {
            let oid = Repository::open(&fixture.cwd)
                .expect("merge")
                .revparse_single("owned-merge")
                .expect("merge object")
                .id();
            Some(format!("cannot pack merge commit {oid} (has 2 parents)."))
        }
        Scenario::Empty => {
            let oid = Repository::open(&fixture.cwd)
                .expect("empty")
                .revparse_single("owned-empty")
                .expect("empty object")
                .id();
            Some(format!("changelist {oid} has no files; nothing to pack."))
        }
        _ => None,
    };
    let value: Value = serde_json::from_str(&result.stdout).expect("terminal pack JSON");
    let error_exact = expected_error.as_ref().is_none_or(|expected| {
        value["error"]
            .as_str()
            .is_some_and(|actual| actual.contains(expected))
    });
    let cleanup = fixture.cleanup();
    let evidence = json!({
        "runtime": format!("{runtime:?}"), "scenario": format!("{scenario:?}"), "historical": historical,
        "setup": [init, submit, tracked, named, description], "operand": operand,
        "submitted": submitted.to_string(), "parent": submitted_parent.to_string(), "older": older.to_string(),
        "pending": pending, "before": before, "after": after, "result": result, "journal": journal,
        "diagnostics": diagnostics, "preserved": preserved, "artifactsBefore": artifacts_before,
        "artifactsAfter": artifacts_after, "artifactsEqual": artifacts_before == artifacts_after,
        "facetsExact": facets_exact, "metadataExact": metadata_exact, "archive": archive_evidence,
        "readers": readers, "roundtrip": roundtrip, "crossWritten": cross_written,
        "expectedSuccess": !expected_records.is_empty(),
        "expectedError": expected_error, "errorExact": error_exact, "cleanup": cleanup,
    });
    println!("HISTORICAL_EVIDENCE={evidence}");
    evidence
}

#[test]
#[ignore = "paired immutable-reference/native submitted and smart-default packing campaign"]
fn historical_pack_resolves_submitted_and_pending_namespaces() {
    let oracle = verify_frozen_oracle().expect("immutable reference");
    println!("HISTORICAL_ORACLE={}", pinned_oracle_evidence(&oracle));
    let mut evidence = Vec::new();
    for scenario in [
        Scenario::Head,
        Scenario::Full,
        Scenario::Abbreviated,
        Scenario::Older,
        Scenario::PendingHead,
        Scenario::DefaultFirst,
        Scenario::SoleNamed,
        Scenario::Ambiguous,
        Scenario::Unknown,
        Scenario::Initial,
        Scenario::Merge,
        Scenario::Empty,
        Scenario::Blob,
    ] {
        for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
            evidence.push(measure(runtime, &oracle, scenario));
        }
    }
    let mut failures = Vec::new();
    for row in evidence {
        assert_eq!(
            row["cleanup"],
            json!({"Ok": null}),
            "G_SETUP: explicit cleanup: {row}"
        );
        assert_eq!(row["diagnostics"], true, "G_DIAGNOSTIC: {row}");
        let accepted = row["preserved"] == true
            && if row["expectedSuccess"] == true {
                row["result"]["success"] == true
                    && row["facetsExact"] == true
                    && row["metadataExact"] == true
                    && row["roundtrip"]["apply"]["success"] == true
                    && row["roundtrip"]["rowsExact"] == true
                    && row["roundtrip"]["bytesExact"] == true
                    && row["roundtrip"]["headEqual"] == true
                    && row["roundtrip"]["refsEqual"] == true
                    && row["roundtrip"]["indexEqual"] == true
                    && row["roundtrip"]["cleanup"] == json!({"Ok": null})
                    && (row["historical"] != true
                        || (row["crossWritten"]["apply"]["success"] == true
                            && row["crossWritten"]["rowsExact"] == true
                            && row["crossWritten"]["bytesExact"] == true
                            && row["crossWritten"]["headEqual"] == true
                            && row["crossWritten"]["refsEqual"] == true
                            && row["crossWritten"]["indexEqual"] == true
                            && row["crossWritten"]["cleanup"] == json!({"Ok": null})))
            } else {
                row["result"]["success"] == false
                    && row["errorExact"] == true
                    && row["artifactsEqual"] == true
            };
        if !accepted {
            failures.push(format!("G10_{:?}: {row}", row["scenario"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
