#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime,
    DisposableFixture, OriginSnapshot, VerifiedOracle,
};
use git2::{Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::dpk::read_archive;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug)]
enum Operation {
    Pack,
    Shelf,
}

fn run(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    label: &'static str,
    args: &[String],
) -> CommandRecord {
    fixture.run_public_at(runtime, label, args, &fixture.cwd, oracle)
}

fn public(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    label: &'static str,
    args: &[&str],
) -> CommandRecord {
    run(
        fixture,
        runtime,
        oracle,
        label,
        &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
    )
}

fn cli_data(record: &CommandRecord) -> Value {
    assert!(record.success, "G_SETUP: command {record:?}");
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

fn deltas(before: &OriginSnapshot, after: &OriginSnapshot) -> Value {
    let paths = before
        .worktree
        .keys()
        .chain(after.worktree.keys())
        .collect::<BTreeSet<_>>();
    json!({
        "files": paths.into_iter()
            .filter(|path| before.worktree.get(*path) != after.worktree.get(*path))
            .map(|path| json!({
                "path": path,
                "before": before.worktree.get(path),
                "after": after.worktree.get(path),
                "beforeText": before.worktree.get(path).and_then(|file| file.bytes())
                    .and_then(|bytes| std::str::from_utf8(bytes).ok()),
                "afterText": after.worktree.get(path).and_then(|file| file.bytes())
                    .and_then(|bytes| std::str::from_utf8(bytes).ok()),
            })).collect::<Vec<_>>(),
        "headEqual": before.head == after.head,
        "refsEqual": before.refs == after.refs,
        "indexEqual": before.index == after.index,
        "profileEqual": before.profile == after.profile,
        "registryEqual": before.registry == after.registry,
    })
}

fn diagnostics(before: &OriginSnapshot, after: &OriginSnapshot, result: &CommandRecord) -> bool {
    let journal = ".sd/journal/0000000001.ndjson";
    let old = before.worktree[journal].bytes().expect("existing journal");
    let new = after.worktree[journal].bytes().expect("terminal journal");
    if !new.starts_with(old) {
        return false;
    }
    let rows = new[old.len()..]
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<Result<Vec<_>, _>>()
        .expect("command journal JSON");
    let public_args = if result.runtime == "oracle" {
        &result.args[1..]
    } else {
        &result.args[..]
    };
    if rows.len() != 2
        || rows[0]["v"] != 1
        || rows[1]["v"] != 1
        || rows[0]["type"] != "begin"
        || rows[0]["command"] != public_args[0]
        || rows[0]["argv"] != json!(public_args)
        || rows[0]["cwd"] != result.cwd
        || !rows[0]["eventId"]
            .as_str()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        || rows[1]["type"] != "end"
        || rows[1]["eventId"] != rows[0]["eventId"]
        || rows[1]["status"] != if result.success { "ok" } else { "error" }
        || rows[1]["exitCode"] != json!(result.exit_code)
    {
        return false;
    }
    if before.worktree.get(".sd/meta.json") != after.worktree.get(".sd/meta.json") {
        let mut old = snapshot_json(before, ".sd/meta.json");
        let mut new = snapshot_json(after, ".sd/meta.json");
        if result.runtime != "native"
            || !old["lastUsed"]
                .as_str()
                .is_some_and(|time| time.parse::<u64>().is_ok())
            || !new["lastUsed"]
                .as_str()
                .is_some_and(|time| time.parse::<u64>().is_ok())
        {
            return false;
        }
        old.as_object_mut().expect("meta object").remove("lastUsed");
        new.as_object_mut().expect("meta object").remove("lastUsed");
        if old != new {
            return false;
        }
    }
    true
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

fn invoke(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    operation: Operation,
    cl: &str,
    destination: &Path,
) -> CommandRecord {
    match operation {
        Operation::Pack => run(
            fixture,
            runtime,
            oracle,
            "pack",
            &[
                "pack".to_owned(),
                cl.to_owned(),
                "-o".to_owned(),
                destination.to_str().expect("UTF-8 owned output").to_owned(),
            ],
        ),
        Operation::Shelf => public(
            fixture,
            runtime,
            oracle,
            "shelf save",
            &["shelf", "save", cl],
        ),
    }
}

fn artifact(
    fixture: &DisposableFixture,
    operation: Operation,
    record: &CommandRecord,
    destination: &Path,
) -> PathBuf {
    match operation {
        Operation::Pack => destination.to_owned(),
        Operation::Shelf => {
            let data = cli_data(record);
            fixture.cwd.join(".sd").join("shelves").join(format!(
                "{}.dpk",
                data[0]["id"].as_str().expect("public saved shelf ID")
            ))
        }
    }
}

fn exact_archive(path: &Path, file: &str, original: Option<&[u8]>, changed: &[u8]) -> bool {
    let archive = read_archive(path).expect("read actual emitted DPK");
    let records = archive.manifest.records;
    records.len() == 1
        && records[0].mapped_path.ends_with(file)
        && records[0].orig.as_deref() == original
        && records[0].changed.as_deref() == Some(changed)
}

fn measure(
    runtime: ControlRuntime,
    reader: ControlRuntime,
    oracle: &VerifiedOracle,
    operation: Operation,
    resolved: bool,
) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let root = fixture.home.parent().expect("owned fixture root");
    let bare = root.join("remote.git");
    let safe_output = root.join("safe.dpk");
    let target_output = root.join("target.dpk");
    let remote = git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.cwd.to_str().expect("owned seed path"), &bare)
        .expect("G_SETUP: clone owned local remote");
    {
        let repository = Repository::open(&fixture.cwd).expect("owned seed repository");
        repository
            .remote("origin", bare.to_str().expect("UTF-8 owned bare path"))
            .expect("origin configured before public init");
    }
    let init = fixture.run(runtime, ControlCommand::Init, oracle);
    cli_data(&init);
    let stream = public(
        &fixture,
        runtime,
        oracle,
        "stream create",
        &["stream", "create", "pending-control"],
    );
    cli_data(&stream);
    fs::write(fixture.cwd.join("tracked.txt"), b"ours\n").expect("owned dirty edit");
    fs::write(fixture.cwd.join("safe.txt"), b"safe\n").expect("owned safe CL file");
    let tracked_assign = public(
        &fixture,
        runtime,
        oracle,
        "assign",
        &["assign", "-c", "default", "tracked.txt"],
    );
    cli_data(&tracked_assign);
    let assign = public(
        &fixture,
        runtime,
        oracle,
        "assign",
        &["assign", "-c", "safe", "safe.txt"],
    );
    cli_data(&assign);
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
    let pull = public(&fixture, runtime, oracle, "pull", &["pull", "-f"]);
    eprintln!(
        "PENDING_SETUP={}",
        json!({"runtime": format!("{runtime:?}"), "pull": pull})
    );
    cli_data(&pull);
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
    eprintln!("PENDING_CARRIED={store}");
    assert_eq!(store["version"], 3, "G_SETUP: structured carried store");
    let conflicts = store["conflicts"].as_array().expect("carried rows");
    assert_eq!(
        conflicts.len(),
        1,
        "G_SETUP: one carried edit/edit conflict"
    );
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
        "G_SETUP: actual worktree is the authoritative carried view",
    );
    assert_eq!(
        pending["changelists"]["default"]["files"]
            .as_array()
            .expect("default CL")
            .iter()
            .map(|file| file["depotPath"].clone())
            .collect::<Vec<_>>(),
        vec![json!("//depot/tracked.txt")],
        "G_SETUP: selected CL owns the carried path",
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
    let index_stages = {
        let repository = Repository::open(&fixture.cwd).expect("carried repository");
        assert_eq!(
            repository.head().expect("advanced HEAD").target(),
            Some(remote_tip)
        );
        repository
            .index()
            .expect("carried index")
            .iter()
            .map(|entry| (entry.flags >> 12) & 3)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        index_stages,
        vec![0],
        "G_SETUP: completed pull, carried worktree conflict"
    );
    let mut controls = Vec::new();
    let writer = runtime;
    if matches!(writer, ControlRuntime::Native) {
        for args in [&["status"][..], &["opened"][..]] {
            let result = public(&fixture, writer, oracle, "carried conflict view", args);
            assert_eq!(
                cli_data(&result)["conflicts"],
                json!([{"path": "tracked.txt", "cls": ["default"]}])
            );
            controls.push(result);
        }
    }
    if matches!(
        (writer, reader),
        (ControlRuntime::Native, ControlRuntime::Oracle)
            | (ControlRuntime::Oracle, ControlRuntime::Native)
    ) {
        let repository = Repository::open(&fixture.cwd).expect("cross-written repository");
        let logical_index = || {
            repository
                .index()
                .expect("cross-written index")
                .iter()
                .map(|entry| (entry.path, entry.mode, entry.id, (entry.flags >> 12) & 3))
                .collect::<Vec<_>>()
        };
        let queries = [&["opened"][..], &["conflicts"][..], &["stream"][..]];
        let expected = queries
            .iter()
            .map(|args| public(&fixture, writer, oracle, "writer read", args))
            .collect::<Vec<_>>();
        if matches!(writer, ControlRuntime::Native) {
            assert_eq!(
                cli_data(&expected[0])["conflicts"],
                json!([{"path": "tracked.txt", "cls": ["default"]}])
            );
        }
        let read_before = fixture.snapshot_origin();
        let index_before = logical_index();
        let mut errors = Vec::new();
        for (args, expected) in queries.into_iter().zip(expected) {
            let actual = public(&fixture, reader, oracle, "cross-written read", args);
            if !actual.success {
                errors.push(json!({"args": args, "result": actual}));
            } else {
                let mut actual_data = cli_data(&actual);
                let mut expected_data = cli_data(&expected);
                if args == ["opened"] {
                    for data in [&mut actual_data, &mut expected_data] {
                        for changelist in data["changelists"].as_array_mut().unwrap() {
                            let owner = changelist["cl"].clone();
                            for file in changelist["files"].as_array_mut().unwrap() {
                                if let Some(duplicate) = file.get("cl") {
                                    assert_eq!(duplicate, &owner);
                                    file.as_object_mut().unwrap().remove("cl");
                                }
                            }
                        }
                    }
                }
                assert_eq!(actual_data, expected_data, "{args:?}");
            }
            controls.extend([expected, actual]);
        }
        let after = fixture.snapshot_origin();
        assert_eq!(after.head, read_before.head);
        assert_eq!(after.refs, read_before.refs);
        assert_eq!(logical_index(), index_before);
        let pending_path = ".sd/worktrees/main/pending.json";
        let normalize_pending = |snapshot: &OriginSnapshot| {
            let mut pending = snapshot_json(snapshot, pending_path);
            for changelist in pending["changelists"].as_object_mut().unwrap().values_mut() {
                for file in changelist["files"].as_array_mut().unwrap() {
                    let path = Path::new(file["workspacePath"].as_str().unwrap());
                    let relative = if path.is_absolute() {
                        path.strip_prefix(&fixture.cwd)
                            .expect("owned workspace path")
                    } else {
                        path
                    };
                    file["workspacePath"] = json!(relative.to_string_lossy().replace('\\', "/"));
                }
            }
            pending
        };
        assert_eq!(normalize_pending(&after), normalize_pending(&read_before));
        let mut comparable_after = after.clone();
        comparable_after.worktree.insert(
            pending_path.to_owned(),
            read_before.worktree[pending_path].clone(),
        );
        assert!(
            protected(&read_before, &comparable_after),
            "cross-written protected state: {}",
            deltas(&read_before, &after)
        );
        assert_eq!(after.profile, read_before.profile);
        assert_eq!(after.registry, read_before.registry);
        if !errors.is_empty() {
            drop(repository);
            let cleanup = fixture.cleanup();
            let evidence = json!({
                "writer": format!("{writer:?}"), "reader": format!("{reader:?}"),
                "completed": false, "crossReadErrors": errors,
                "carriedSnapshot": carried, "before": read_before, "after": after, "protected": true,
                "deltas": deltas(&read_before, &after),
                "controls": controls, "cleanup": cleanup.is_ok(), "cleanupResult": cleanup,
            });
            println!("PENDING_EVIDENCE={evidence}");
            return evidence;
        }
    }
    let runtime = reader;
    let mut safe_exact = true;
    if resolved {
        fs::write(fixture.cwd.join("tracked.txt"), b"resolved\n").expect("explicit resolved bytes");
        let resolve = public(
            &fixture,
            runtime,
            oracle,
            "resolve",
            &["resolve", "tracked.txt"],
        );
        cli_data(&resolve);
        controls.push(resolve);
    } else {
        let safe = invoke(&fixture, runtime, oracle, operation, "safe", &safe_output);
        cli_data(&safe);
        safe_exact = exact_archive(
            &artifact(&fixture, operation, &safe, &safe_output),
            "safe.txt",
            None,
            b"safe\n",
        );
        controls.push(safe);
    }
    let before = fixture.snapshot_origin();
    let artifacts_before = artifact_inventory(root);
    let result = invoke(
        &fixture,
        runtime,
        oracle,
        operation,
        "default",
        &target_output,
    );
    let after = fixture.snapshot_origin();
    let artifacts_after = artifact_inventory(root);
    let marker_serialized = if resolved {
        false
    } else {
        let path = match operation {
            Operation::Pack => artifacts_after
                .contains_key("target.dpk")
                .then_some(target_output.clone()),
            Operation::Shelf => after
                .worktree
                .keys()
                .find(|path| {
                    path.starts_with(".sd/shelves/")
                        && path.ends_with(".dpk")
                        && !before.worktree.contains_key(*path)
                })
                .map(|path| fixture.cwd.join(path)),
        };
        path.is_some_and(|path| {
            exact_archive(
                &path,
                "tracked.txt",
                Some(b"theirs\n"),
                before.worktree["tracked.txt"]
                    .bytes()
                    .expect("authoritative marker bytes"),
            )
        })
    };
    let target_exact = if resolved && result.success {
        exact_archive(
            &artifact(&fixture, operation, &result, &target_output),
            "tracked.txt",
            Some(b"theirs\n"),
            b"resolved\n",
        )
    } else {
        false
    };
    let cleanup = fixture.cleanup();
    let evidence = json!({
        "runtime": format!("{runtime:?}"),
        "writer": format!("{writer:?}"),
        "completed": true,
        "operation": format!("{operation:?}"),
        "resolved": resolved,
        "setup": [init, stream, tracked_assign, assign, pull],
        "carried": store,
        "pending": pending,
        "indexStages": index_stages,
        "remoteTip": remote_tip.to_string(),
        "carriedSnapshot": carried,
        "controls": controls,
        "safeExact": safe_exact,
        "before": before,
        "result": result,
        "after": after,
        "deltas": deltas(&before, &after),
        "diagnostics": diagnostics(&before, &after, &result),
        "protected": protected(&before, &after),
        "artifactsBefore": artifacts_before,
        "artifactsAfter": artifacts_after,
        "artifactsEqual": artifacts_before == artifacts_after,
        "markerSerialized": marker_serialized,
        "targetExact": target_exact,
        "recordedCleanup": !resolved || !matches!(operation, Operation::Shelf)
            || after.worktree["tracked.txt"].bytes() == Some(b"second\n"),
        "cleanup": cleanup.is_ok(),
        "cleanupResult": cleanup,
    });
    println!("PENDING_EVIDENCE={evidence}");
    evidence
}

#[test]
#[ignore = "paired frozen-reference/native public carried-conflict serialization campaign"]
fn pending_pack_refuses_structured_carried_conflicts() {
    let oracle = verify_frozen_oracle().expect("preserved immutable reference");
    println!("PENDING_ORACLE={}", pinned_oracle_evidence(&oracle));
    let mut evidence = Vec::new();
    for operation in [Operation::Pack, Operation::Shelf] {
        for resolved in [false, true] {
            for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
                evidence.push(measure(runtime, runtime, &oracle, operation, resolved));
            }
        }
    }
    assert!(evidence.iter().all(|row| row["cleanup"] == true));
    assert!(evidence.iter().all(|row| row["diagnostics"] == true));
    assert!(evidence.iter().all(|row| row["safeExact"] == true));
    let mut failures = Vec::new();
    for row in &evidence {
        if row["resolved"] == true {
            if row["targetExact"] != true || row["recordedCleanup"] != true {
                failures.push(format!("G4_RESOLVED_CONTROL: {row}"));
            }
        } else {
            let output: Value =
                serde_json::from_str(row["result"]["stdout"].as_str().expect("terminal output"))
                    .expect("terminal JSON");
            let operation = if row["operation"] == "Pack" {
                "pack"
            } else {
                "shelf save"
            };
            if row["result"]["success"] != false
                || row["protected"] != true
                || row["artifactsEqual"] != true
                || !output["error"].as_str().is_some_and(|error| error.contains(
                    &format!("cannot {operation} change default; unresolved carried conflict in tracked.txt.")
                ))
            {
                failures.push(format!(
                    "G4_{}: unresolved carried conflict must refuse serialization: {row}",
                    if row["operation"] == "Pack" { "PENDING_PACK" } else { "SHELF_SAVE" },
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn assert_cross_written_pending_state(writer: ControlRuntime, reader: ControlRuntime) {
    let oracle = verify_frozen_oracle().expect("immutable cross-written oracle");
    let mut rows = Vec::new();
    for resolved in [false, true] {
        rows.push(measure(writer, reader, &oracle, Operation::Pack, resolved));
    }
    for row in rows {
        assert_eq!(row["cleanup"], true);
        assert_eq!(
            row["completed"], true,
            "G13 cross-written refusal: {}",
            row["crossReadErrors"]
        );
        assert_eq!(row["safeExact"], true);
        assert_eq!(row["diagnostics"], true);
        if row["resolved"] == true {
            assert_eq!(row["targetExact"], true);
        } else {
            let result: Value =
                serde_json::from_str(row["result"]["stdout"].as_str().unwrap()).unwrap();
            assert_eq!(
                result["error"],
                "soda: cannot pack change default; unresolved carried conflict in tracked.txt."
            );
            assert_eq!(row["protected"], true);
            assert_eq!(row["artifactsEqual"], true);
        }
    }
}

#[test]
#[ignore = "explicit G13 cross-written durable-state campaign"]
fn native_pending_streams_and_conflicts_continue_in_typescript() {
    assert_cross_written_pending_state(ControlRuntime::Native, ControlRuntime::Oracle);
}

#[test]
fn native_carried_conflicts_are_visible_in_status_and_opened() {
    let oracle = verify_frozen_oracle().expect("immutable native fixture oracle");
    let row = measure(
        ControlRuntime::Native,
        ControlRuntime::Native,
        &oracle,
        Operation::Pack,
        false,
    );
    assert_eq!(row["completed"], true);
    assert_eq!(row["cleanup"], true);
    assert_eq!(row["safeExact"], true);
    assert_eq!(row["protected"], true);
}

#[test]
fn native_carried_pending_identity_preserves_open_record() {
    let oracle = verify_frozen_oracle().expect("immutable pending-identity oracle");
    let row = measure(
        ControlRuntime::Native,
        ControlRuntime::Native,
        &oracle,
        Operation::Pack,
        false,
    );
    assert_eq!(
        Path::new(
            row["pending"]["changelists"]["default"]["files"][0]["workspacePath"]
                .as_str()
                .expect("recorded carried path")
        ),
        Path::new(row["setup"][0]["cwd"].as_str().expect("owned repository")).join("tracked.txt")
    );
}

#[test]
#[ignore = "explicit G13 cross-written durable-state campaign"]
fn typescript_pending_streams_and_conflicts_continue_in_native() {
    assert_cross_written_pending_state(ControlRuntime::Oracle, ControlRuntime::Native);
}
