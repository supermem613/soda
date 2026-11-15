#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{verify_frozen_oracle, ControlRuntime, DisposableFixture, VerifiedOracle};
use git2::Repository;
use serde_json::{json, Value};
use std::fs;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run(
    fixture: &DisposableFixture,
    oracle: &VerifiedOracle,
    runtime: ControlRuntime,
    args: &[&str],
) -> TestResult<Value> {
    let command = fixture.run_public_at(
        runtime,
        "live durable-state handoff",
        &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
        &fixture.cwd,
        oracle,
    );
    assert!(
        command.success,
        "{runtime:?} {args:?}: {} {}",
        command.stdout, command.stderr
    );
    let result: Value = serde_json::from_str(&command.stdout)?;
    assert_eq!(result["ok"], true);
    Ok(result["data"].clone())
}

fn protected(fixture: &DisposableFixture) -> TestResult<Value> {
    let state = fixture.snapshot_origin();
    let repository = Repository::open(&fixture.cwd)?;
    let mut index = repository.index()?;
    index.read(true)?;
    let mut files = state.worktree;
    files.retain(|path, _| !path.starts_with(".sd/"));
    Ok(json!({
        "head": state.head, "refs": state.refs, "files": files,
        "index": index.iter().map(|entry| json!({
            "path": entry.path, "oid": entry.id.to_string(), "mode": entry.mode,
            "stage": (entry.flags >> 12) & 3,
        })).collect::<Vec<_>>(),
        "profile": state.profile, "registry": state.registry,
    }))
}

fn stored(fixture: &DisposableFixture, path: &str) -> TestResult<Value> {
    Ok(serde_json::from_slice(&fs::read(fixture.cwd.join(path))?)?)
}

fn pending_identity(fixture: &DisposableFixture, value: &Value) -> TestResult<Value> {
    let mut value = value.clone();
    for change in value["changelists"]
        .as_object_mut()
        .ok_or("pending changelists")?
        .values_mut()
    {
        for file in change["files"].as_array_mut().ok_or("pending files")? {
            let path = std::path::Path::new(file["workspacePath"].as_str().ok_or("pending path")?);
            let owned = fs::canonicalize(fixture.cwd.join(path))?;
            assert!(owned.starts_with(fs::canonicalize(&fixture.cwd)?));
            file["workspacePath"] = json!(owned);
        }
    }
    Ok(value)
}

fn refuse(
    fixture: &DisposableFixture,
    oracle: &VerifiedOracle,
    runtime: ControlRuntime,
    args: &[&str],
    diagnostic: &str,
) -> TestResult {
    let before = fixture.snapshot_origin();
    let command = fixture.run_public_at(
        runtime,
        "preserved-state refusal",
        &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
        &fixture.cwd,
        oracle,
    );
    assert_eq!(
        command.exit_code,
        Some(1),
        "{} {}",
        command.stdout,
        command.stderr
    );
    let envelope: Value = serde_json::from_str(&command.stdout)?;
    assert_eq!(envelope["ok"], false);
    assert_eq!(
        envelope["error"].as_str().ok_or("emitted error")?,
        format!("soda: {diagnostic}"),
        "{} {}",
        command.stdout,
        command.stderr
    );
    let after = fixture.snapshot_origin();
    assert_eq!(after.head, before.head);
    assert_eq!(after.refs, before.refs);
    assert_eq!(after.index, before.index);
    assert_eq!(after.profile, before.profile);
    assert_eq!(after.registry, before.registry);
    for (path, bytes) in &before.worktree {
        if path == ".sd/meta.json" {
            let old: Value = serde_json::from_slice(bytes.bytes().ok_or("prior metadata bytes")?)?;
            let new = stored(fixture, path)?;
            for (key, value) in old.as_object().ok_or("metadata object")? {
                if key != "lastUsed" {
                    assert_eq!(&new[key], value, "refusal metadata {key}");
                }
            }
        } else if path == ".sd/journal/0000000001.ndjson" {
            let old = bytes.bytes().ok_or("prior journal bytes")?;
            let new = after.worktree[path]
                .bytes()
                .ok_or("continued journal bytes")?;
            assert!(new.starts_with(old), "append-only original journal bytes");
            let rows = new[old.len()..]
                .split(|byte| *byte == b'\n')
                .filter(|line| !line.is_empty())
                .map(serde_json::from_slice::<Value>)
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0]["type"], "begin");
            assert_eq!(rows[1]["type"], "end");
            assert_eq!(rows[1]["eventId"], rows[0]["eventId"]);
            assert_eq!(rows[1]["status"], "error");
            assert_eq!(rows[1]["exitCode"], 1);
        } else {
            assert_eq!(
                after.worktree.get(path),
                Some(bytes),
                "refusal preserves {path}"
            );
        }
    }
    assert_eq!(
        after.worktree.keys().collect::<Vec<_>>(),
        before.worktree.keys().collect::<Vec<_>>(),
        "refusal durable file set"
    );
    Ok(())
}

fn assert_owner(opened: &Value, path: &str, owner: &str) -> TestResult {
    let changelist = opened["changelists"]
        .as_array()
        .ok_or("opened changelists")?
        .iter()
        .find(|cl| cl["cl"] == owner)
        .ok_or("original changelist owner")?;
    assert!(
        changelist["files"]
            .as_array()
            .ok_or("opened files")?
            .iter()
            .any(|file| file["path"] == path),
        "{path} must belong to {owner}: {opened}"
    );
    Ok(())
}

fn prepare(
    fixture: &DisposableFixture,
    oracle: &VerifiedOracle,
    writer: ControlRuntime,
) -> TestResult {
    run(fixture, oracle, writer, &["init"])?;
    fs::write(fixture.cwd.join("tracked.txt"), b"changed\n")?;
    run(fixture, oracle, writer, &["change", "parity"])?;
    run(
        fixture,
        oracle,
        writer,
        &["assign", "-c", "parity", "tracked.txt"],
    )?;
    Ok(())
}

fn basic(writer: ControlRuntime, reader: ControlRuntime, continuation: bool) -> TestResult {
    let oracle = verify_frozen_oracle()?;
    let mut fixture = DisposableFixture::new(true);
    prepare(&fixture, &oracle, writer)?;
    let original = stored(&fixture, ".sd/worktrees/main/pending.json")?;
    if continuation {
        fs::write(fixture.cwd.join("continued.txt"), b"continued\n")?;
        run(&fixture, &oracle, reader, &["change", "continuation"])?;
        run(
            &fixture,
            &oracle,
            reader,
            &["assign", "-c", "continuation", "continued.txt"],
        )?;
    }
    let before = protected(&fixture)?;
    let pending = stored(&fixture, ".sd/worktrees/main/pending.json")?;
    assert_eq!(
        pending_identity(&fixture, &pending)?["changelists"]["parity"],
        pending_identity(&fixture, &original)?["changelists"]["parity"]
    );
    let meta = stored(&fixture, ".sd/meta.json")?;
    let read_started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis();
    for runtime in [writer, reader] {
        let status = run(&fixture, &oracle, runtime, &["status"])?;
        assert_eq!(status["summary"]["initialized"], true);
        let opened = run(&fixture, &oracle, runtime, &["opened"])?;
        assert_owner(&opened, "tracked.txt", "parity")?;
        if continuation {
            assert_owner(&opened, "continued.txt", "continuation")?;
        }
    }
    assert_eq!(protected(&fixture)?, before);
    assert_eq!(
        pending_identity(
            &fixture,
            &stored(&fixture, ".sd/worktrees/main/pending.json")?
        )?,
        pending_identity(&fixture, &pending)?
    );
    let after = stored(&fixture, ".sd/meta.json")?;
    for key in [
        "version",
        "repoId",
        "originUrl",
        "firstCommitSha",
        "createdAt",
        "clonePrefix",
    ] {
        assert_eq!(after[key], meta[key], "original metadata {key}");
    }
    for metadata in [&meta, &after] {
        assert_eq!(
            fs::canonicalize(metadata["repoPath"].as_str().ok_or("original repoPath")?)?,
            fs::canonicalize(&fixture.cwd)?
        );
    }
    if after["lastUsed"] != meta["lastUsed"] {
        let used = after["lastUsed"]
            .as_str()
            .ok_or("native last-use milliseconds")?
            .parse::<u128>()?;
        assert!(
            used <= std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis()
        );
        assert!(used >= read_started);
    }
    fixture.cleanup()?;
    Ok(())
}

fn shelf(writer: ControlRuntime, reader: ControlRuntime) -> TestResult {
    let oracle = verify_frozen_oracle()?;
    let mut fixture = DisposableFixture::new(true);
    prepare(&fixture, &oracle, writer)?;
    fs::write(fixture.cwd.join("unaffected.txt"), b"unaffected\n")?;
    run(&fixture, &oracle, writer, &["change", "unaffected"])?;
    run(
        &fixture,
        &oracle,
        writer,
        &["assign", "-c", "unaffected", "unaffected.txt"],
    )?;
    let saved = run(&fixture, &oracle, writer, &["shelf", "save", "parity"])?;
    let id = saved[0]["id"].as_str().ok_or("original shelf ID")?;
    let mut extended = stored(&fixture, ".sd/shelves/index.json")?;
    extended["shelves"][id]["extension"] = json!({"owner": "marcusm", "value": [1, "kept"]});
    fs::write(
        fixture.cwd.join(".sd/shelves/index.json"),
        serde_json::to_vec_pretty(&extended)?,
    )?;
    assert_eq!(fs::read(fixture.cwd.join("tracked.txt"))?, b"second\n");
    let before = protected(&fixture)?;
    let manifest = stored(&fixture, ".sd/shelves/index.json")?;
    let listed = run(&fixture, &oracle, reader, &["shelf", "list"])?;
    assert!(listed
        .as_array()
        .ok_or("shelf rows")?
        .iter()
        .any(|row| row["id"] == id));
    let shown = run(&fixture, &oracle, reader, &["shelf", "show", id])?;
    assert!(shown.to_string().contains("tracked.txt"), "{shown}");
    assert_eq!(protected(&fixture)?, before);
    assert_eq!(stored(&fixture, ".sd/shelves/index.json")?, manifest);
    run(&fixture, &oracle, reader, &["shelf", "restore", id, "-k"])?;
    assert_eq!(fs::read(fixture.cwd.join("tracked.txt"))?, b"changed\n");
    assert_eq!(stored(&fixture, ".sd/shelves/index.json")?, manifest);
    let continue_shelf = || -> TestResult {
        fs::write(fixture.cwd.join("continued.txt"), b"continued\n")?;
        run(
            &fixture,
            &oracle,
            reader,
            &["assign", "-c", "default", "continued.txt"],
        )?;
        let again = run(&fixture, &oracle, reader, &["shelf", "save", "default"])?;
        assert!(again[0]["id"]
            .as_str()
            .ok_or("continued shelf ID")?
            .starts_with("s-"));
        assert_eq!(
            stored(&fixture, ".sd/shelves/index.json")?["shelves"][id],
            manifest["shelves"][id]
        );
        let opened = run(&fixture, &oracle, writer, &["opened"])?;
        assert_owner(&opened, "unaffected.txt", "unaffected")?;
        Ok(())
    };
    if matches!(reader, ControlRuntime::Oracle) {
        continue_shelf()?;
    }
    fs::write(fixture.cwd.join("tracked.txt"), b"local work\n")?;
    run(
        &fixture,
        &oracle,
        reader,
        &["assign", "-c", "default", "tracked.txt"],
    )?;
    let opened = run(&fixture, &oracle, reader, &["opened"])?;
    assert_owner(&opened, "tracked.txt", "default")?;
    let diagnostic = match reader {
        ControlRuntime::Native => "guarded operation failed: refusing to overwrite local work in tracked.txt; current workspace bytes differ from both HEAD and the shelved payload; move the local file aside or revert it before restoring",
        ControlRuntime::Oracle => "workspace file //depot/tracked.txt differs from shelf and has local edits; refusing to overwrite.",
    };
    refuse(
        &fixture,
        &oracle,
        reader,
        &["shelf", "restore", id, "-f"],
        diagnostic,
    )?;
    if matches!(reader, ControlRuntime::Native) {
        fs::write(fixture.cwd.join("tracked.txt"), b"second\n")?;
        let opened = run(&fixture, &oracle, reader, &["opened"])?;
        assert_owner(&opened, "unaffected.txt", "unaffected")?;
        continue_shelf()?;
    } else {
        let before = fixture.snapshot_origin();
        let command = fixture.run_public_at(
            reader,
            "known frozen reference defect after shelf refusal",
            &[
                "assign".into(),
                "-c".into(),
                "default".into(),
                "tracked.txt".into(),
            ],
            &fixture.cwd,
            &oracle,
        );
        assert_eq!(command.exit_code, Some(2));
        assert_eq!(
            command.stderr.trim(),
            "soda: internal error: soda: unsubmit-guard is locked by another sd operation."
        );
        let after = fixture.snapshot_origin();
        assert_eq!(after.head, before.head);
        assert_eq!(after.refs, before.refs);
        assert_eq!(after.index, before.index);
        assert_eq!(after.profile, before.profile);
        assert_eq!(after.registry, before.registry);
        assert_eq!(after.worktree, before.worktree);
    }
    fixture.cleanup()?;
    Ok(())
}

fn journal(writer: ControlRuntime, reader: ControlRuntime, extensions: bool) -> TestResult {
    let oracle = verify_frozen_oracle()?;
    let mut fixture = DisposableFixture::new(true);
    prepare(&fixture, &oracle, writer)?;
    fixture.sidequest_root = Some(
        fixture
            .cwd
            .parent()
            .ok_or("owned fixture parent")?
            .join("owned-sidequests"),
    );
    let setup = fixture.run(
        writer,
        behavior_parity::ControlCommand::SidequestStart,
        &oracle,
    );
    assert!(
        setup.success,
        "owned registry setup: {} {}",
        setup.stdout, setup.stderr
    );
    run(&fixture, &oracle, writer, &["revert", "tracked.txt"])?;
    if extensions {
        let mut history = stored(&fixture, ".sd/journal/undo/history.json")?;
        history["historyExtension"] = json!({"owner": "marcusm", "values": [1, "kept", null]});
        history["undo"]
            .as_array_mut()
            .ok_or("real undo history")?
            .last_mut()
            .ok_or("real revert operation")?["operationExtension"] =
            json!({"owner": "marcusm", "nested": {"kept": true}});
        fs::write(
            fixture.cwd.join(".sd/journal/undo/history.json"),
            serde_json::to_vec_pretty(&history)?,
        )?;
    }
    let history = stored(&fixture, ".sd/journal/undo/history.json")?;
    let operation = history["undo"]
        .as_array()
        .ok_or("undo history")?
        .last()
        .ok_or("revert event")?;
    let event = operation["eventId"].as_str().ok_or("original event ID")?;
    let journal_path = fixture.cwd.join(".sd/journal/0000000001.ndjson");
    let journal_bytes = fs::read(&journal_path)?;
    assert_eq!(operation["command"], "revert");
    let before = protected(&fixture)?;
    let original_detail = run(&fixture, &oracle, writer, &["journal", event])?;
    for runtime in [writer, reader] {
        let detail = run(&fixture, &oracle, runtime, &["journal", event])?;
        assert_eq!(detail["eventId"], event);
        assert_eq!(detail["operation"]["command"], "revert");
        assert_eq!(detail["operation"]["status"], "ok");
        assert_eq!(
            detail["operation"]["startedAt"],
            original_detail["operation"]["startedAt"]
        );
        assert_eq!(
            detail["operation"]["endedAt"],
            original_detail["operation"]["endedAt"]
        );
        assert_eq!(detail["operation"]["worktree"], operation["worktree"]);
        assert_eq!(
            detail["operation"]["undo"],
            original_detail["operation"]["undo"]
        );
    }
    assert_eq!(protected(&fixture)?, before);
    assert_eq!(stored(&fixture, ".sd/journal/undo/history.json")?, history);
    let undone = run(&fixture, &oracle, reader, &["undo", event])?;
    assert_eq!(undone["eventId"], event);
    let moved = stored(&fixture, ".sd/journal/undo/history.json")?;
    if extensions {
        let moved_operation = moved["redo"]
            .as_array()
            .ok_or("extended redo stack")?
            .last()
            .ok_or("extended moved operation")?;
        assert_eq!(
            (
                &moved["historyExtension"],
                &moved_operation["operationExtension"]
            ),
            (
                &history["historyExtension"],
                &operation["operationExtension"]
            )
        );
    }
    let moved = moved["redo"]
        .as_array()
        .ok_or("redo stack")?
        .last()
        .ok_or("moved event")?;
    for (key, value) in operation.as_object().ok_or("original operation")? {
        assert_eq!(&moved[key], value, "original undo field {key}");
    }
    let opened = run(&fixture, &oracle, writer, &["opened"])?;
    assert_owner(&opened, "tracked.txt", "parity")?;
    assert_eq!(fs::read(fixture.cwd.join("tracked.txt"))?, b"changed\n");
    let preview = run(&fixture, &oracle, reader, &["redo", event, "-n"])?;
    assert_eq!(preview["eventId"], event);
    assert_eq!(preview["dryRun"], true);
    let redone = run(&fixture, &oracle, reader, &["redo", event])?;
    assert_eq!(redone["eventId"], event);
    assert_eq!(
        fs::read(fixture.cwd.join("tracked.txt"))?,
        b"second\n",
        "preview={preview} undo={undone} redo={redone}"
    );
    assert_eq!(protected(&fixture)?, before);
    let continued = stored(&fixture, ".sd/journal/undo/history.json")?;
    if extensions {
        assert_eq!(continued["historyExtension"], history["historyExtension"]);
    }
    let moved = continued["undo"]
        .as_array()
        .ok_or("undo stack")?
        .last()
        .ok_or("redone event")?;
    for (key, value) in operation.as_object().ok_or("original operation")? {
        assert_eq!(&moved[key], value, "original redo field {key}");
    }
    fs::write(fixture.cwd.join("tracked.txt"), b"continued\n")?;
    run(
        &fixture,
        &oracle,
        reader,
        &["assign", "-c", "parity", "tracked.txt"],
    )?;
    run(&fixture, &oracle, reader, &["revert", "tracked.txt"])?;
    let continued = stored(&fixture, ".sd/journal/undo/history.json")?;
    if extensions {
        assert_eq!(continued["historyExtension"], history["historyExtension"]);
        let retained = continued["undo"]
            .as_array()
            .ok_or("retained undo stack")?
            .iter()
            .find(|row| row["eventId"] == event)
            .ok_or("retained original operation")?;
        assert_eq!(
            retained["operationExtension"],
            operation["operationExtension"]
        );
    }
    let stack = continued["undo"].as_array().ok_or("continued undo stack")?;
    assert!(stack.iter().any(|row| row["eventId"] == event));
    let latest = stack.last().ok_or("continued event")?;
    assert_eq!(latest["command"], "revert");
    let latest = latest["eventId"].as_str().ok_or("continued event ID")?;
    assert!(fs::read(&journal_path)?.starts_with(&journal_bytes));
    let punctuation = match reader {
        ControlRuntime::Oracle => ".",
        ControlRuntime::Native => "",
    };
    refuse(
        &fixture,
        &oracle,
        reader,
        &["undo", event],
        &format!(
            "event id \"{event}\" does not match the next undoable event \"{latest}\"{punctuation}"
        ),
    )?;
    fixture.cleanup()?;
    Ok(())
}

macro_rules! cases {
    ($function:ident; $( $name:ident: $writer:ident, $reader:ident $(, $continuation:literal)?; )*) => {
        $(#[test]
        fn $name() -> TestResult {
            $function(ControlRuntime::$writer, ControlRuntime::$reader $(, $continuation)?)
        })*
    };
}

cases!(basic;
    typescript_writes_native_reads: Oracle, Native, false;
    native_writes_typescript_reads: Native, Oracle, false;
    typescript_starts_native_continues: Oracle, Native, true;
    native_starts_typescript_continues: Native, Oracle, true;
    native_basic_control: Native, Native, true;
    frozen_basic_control: Oracle, Oracle, true;
);
cases!(shelf;
    typescript_shelf_native_continuation: Oracle, Native;
    native_shelf_control: Native, Native;
    native_shelf_frozen_reader_reference_defect_control: Native, Oracle;
    frozen_shelf_reference_defect_control: Oracle, Oracle;
);
cases!(journal;
    typescript_journal_native_undo_redo: Oracle, Native, false;
    native_journal_typescript_undo_redo: Native, Oracle, false;
    native_journal_control: Native, Native, false;
    frozen_journal_control: Oracle, Oracle, false;
    typescript_history_extensions_native_round_trip: Oracle, Native, true;
    native_history_extensions_typescript_round_trip: Native, Oracle, true;
    native_history_extensions_control: Native, Native, true;
    frozen_history_extensions_control: Oracle, Oracle, true;
);
