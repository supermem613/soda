#[path = "support/behavior_parity.rs"]
mod behavior_parity;

use behavior_parity::{
    json_contains_canonical_path, pinned_oracle_evidence, reported_child_path,
    verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime, DisposableFixture,
    FileState, VerifiedOracle,
};
use git2::Repository;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

const SCAN_BUCKETS: [&str; 6] = [
    "sidequests",
    "shelves",
    "carryJournals",
    "staleCheckouts",
    "lockCompromises",
    "unsubmits",
];

struct StartedRepo {
    cwd: PathBuf,
    sidequest_root: PathBuf,
    child: PathBuf,
    name: String,
    entry: Value,
    registry: Value,
    repo_identity: Value,
}

fn entry_for_root_and_name(value: &Value, root: &Path, name: &str) -> Option<Value> {
    let mut objects = Vec::new();
    collect_objects(value, &mut objects);
    objects.into_iter().find_map(|object| {
        (object.get("name").and_then(Value::as_str) == Some(name)
            && object
                .get("repoRoot")
                .is_some_and(|candidate| path_matches(candidate, root)))
        .then(|| Value::Object(object.clone()))
    })
}

struct OwnedFixture {
    fixture: DisposableFixture,
    runtime: ControlRuntime,
}

#[derive(serde::Serialize)]
struct ScanView {
    summary: Value,
    sidequests: Vec<Value>,
}

struct ArchiveView {
    manifest: Value,
    sidequests: Value,
    entry: Value,
    members: Vec<String>,
    payloads: BTreeMap<String, Vec<u8>>,
    workspace_files: usize,
    worktree_files: usize,
}

fn oracle() -> VerifiedOracle {
    verify_frozen_oracle().unwrap_or_else(|error| panic!("G5_SETUP_ORACLE: {error}"))
}

fn evidence(label: &str, value: Value) {
    println!(
        "RECOVERY_REGISTRY_EVIDENCE {}",
        json!({ "label": label, "evidence": value })
    );
}

fn emit_command(record: &CommandRecord) {
    println!(
        "RECOVERY_REGISTRY_COMMAND {}",
        serde_json::to_string(record).expect("serialize command evidence")
    );
}

fn invoke(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    label: &'static str,
    args: &[String],
    cwd: &Path,
    oracle: &VerifiedOracle,
) -> CommandRecord {
    let record = fixture.run_public_at(runtime, label, args, cwd, oracle);
    emit_command(&record);
    record
}

fn invoke_control(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    command: ControlCommand,
    oracle: &VerifiedOracle,
) -> CommandRecord {
    let record = fixture.run(runtime, command, oracle);
    emit_command(&record);
    record
}

fn run_args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

fn parsed_stdout(record: &CommandRecord, setup_class: &str) -> Value {
    serde_json::from_str(&record.stdout).unwrap_or_else(|error| {
        panic!(
            "G5_SETUP_{setup_class}: command {} emitted invalid JSON: {error}; stdout={}",
            record.command, record.stdout
        )
    })
}

fn envelope_flag(value: &Value) -> Option<bool> {
    match value {
        Value::Object(object) => {
            for key in ["ok", "success"] {
                if let Some(flag) = object.get(key).and_then(Value::as_bool) {
                    return Some(flag);
                }
            }
            object.values().find_map(envelope_flag)
        }
        Value::Array(values) => values.iter().find_map(envelope_flag),
        _ => None,
    }
}

fn assert_success(record: &CommandRecord, setup_class: &str) -> Value {
    assert!(
        record.success,
        "G5_SETUP_{setup_class}: {} exited {:?}; stdout={}; stderr={}",
        record.command, record.exit_code, record.stdout, record.stderr
    );
    let value = parsed_stdout(record, setup_class);
    assert_ne!(
        envelope_flag(&value),
        Some(false),
        "G5_SETUP_{setup_class}: {} returned a false JSON envelope: {value}",
        record.command
    );
    value
}

fn ensure_version_gate(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
) {
    let record = invoke_control(fixture, runtime, ControlCommand::Version, oracle);
    assert!(
        record.success && !record.stdout.trim().is_empty(),
        "G5_SETUP_VERSION: version gate failed: {:?}; stdout={}; stderr={}",
        record.exit_code,
        record.stdout,
        record.stderr
    );
    if matches!(runtime, ControlRuntime::Oracle) {
        assert!(
            record.stdout.contains("0.50.4"),
            "G5_SETUP_VERSION: pinned oracle version missing: {}",
            record.stdout
        );
    } else {
        assert!(
            record.stdout.contains(env!("CARGO_PKG_VERSION")),
            "G5_SETUP_VERSION: native package version missing: {}",
            record.stdout
        );
    }
}

fn owned_root(fixture: &DisposableFixture) -> &Path {
    fixture.cwd.parent().expect("owned fixture cwd has parent")
}

fn make_sidequest_root(fixture: &DisposableFixture, name: &str, cwd: &Path) -> PathBuf {
    let root = owned_root(fixture).join(format!("sidequests-{name}"));
    assert!(root.starts_with(owned_root(fixture)));
    assert!(!root.starts_with(cwd));
    assert!(!root.starts_with(fixture.home.join(".sd")));
    fs::create_dir_all(&root).expect("create owned sidequest root");
    let canonical_root = fs::canonicalize(&root).expect("canonicalize owned sidequest root");
    let canonical_owner =
        fs::canonicalize(owned_root(fixture)).expect("canonicalize fixture owner");
    let canonical_cwd = fs::canonicalize(cwd).expect("canonicalize fixture cwd");
    let canonical_home = fs::canonicalize(&fixture.home).expect("canonicalize fixture home");
    assert!(canonical_root.starts_with(canonical_owner));
    assert!(!canonical_root.starts_with(canonical_cwd));
    assert!(!canonical_root.starts_with(canonical_home.join(".sd")));
    root
}

fn checked_child(root: &Path, name: &str, fixture: &DisposableFixture, cwd: &Path) -> PathBuf {
    let child = root.join(name);
    assert!(child.starts_with(root));
    assert_ne!(child, root);
    assert!(!child.starts_with(cwd));
    assert!(!child.starts_with(fixture.home.join(".sd")));
    assert!(!child.exists(), "G5_SETUP_OWNERSHIP: child already exists");
    child
}

fn start_repo(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    name: &str,
    cwd: &Path,
    sidequest_root: &Path,
    oracle: &VerifiedOracle,
) -> StartedRepo {
    let init = if cwd == fixture.cwd {
        invoke_control(fixture, runtime, ControlCommand::Init, oracle)
    } else {
        let init_args = run_args(&["init"]);
        invoke(fixture, runtime, "init", &init_args, cwd, oracle)
    };
    assert_success(&init, "INIT");

    let child = checked_child(sidequest_root, name, fixture, cwd);
    let start = if name == "baseline-control" && cwd == fixture.cwd {
        invoke_control(fixture, runtime, ControlCommand::SidequestStart, oracle)
    } else {
        let root_text = sidequest_root.to_string_lossy().into_owned();
        let args = vec![
            "sidequest".to_owned(),
            "start".to_owned(),
            name.to_owned(),
            "-s".to_owned(),
            "off".to_owned(),
            "-r".to_owned(),
            root_text,
        ];
        invoke(fixture, runtime, "sidequest start", &args, cwd, oracle)
    };
    assert_success(&start, "START");
    let reported = reported_child_path(&start, cwd, sidequest_root);
    assert_eq!(
        fs::canonicalize(&reported).expect("canonicalize reported child"),
        fs::canonicalize(&child).expect("canonicalize expected child"),
        "G5_SETUP_OWNERSHIP: reported child differs from owned target"
    );

    let list_args = run_args(&["sidequest", "list"]);
    let list = invoke(fixture, runtime, "sidequest list", &list_args, cwd, oracle);
    let list_value = assert_success(&list, "LIST");
    assert!(
        value_mentions_name(&list_value, name),
        "G5_SETUP_LIST: active sidequest absent from public list: {name}; {list_value}"
    );

    let registry_bytes = fs::read(fixture.registry_path())
        .unwrap_or_else(|error| panic!("G5_SETUP_LIST: read actual registry index: {error}"));
    let registry: Value = serde_json::from_slice(&registry_bytes)
        .unwrap_or_else(|error| panic!("G5_SETUP_LIST: parse actual registry index: {error}"));
    assert!(
        json_contains_canonical_path(&registry, &child),
        "G5_SETUP_LIST: actual index does not register canonical child {}: {registry}",
        child.display()
    );
    assert!(
        json_contains_canonical_path(&registry, cwd),
        "G5_SETUP_LIST: actual index does not register canonical repository {}: {registry}",
        cwd.display()
    );
    let entry = entry_for_root(&registry, cwd).unwrap_or_else(|| {
        panic!(
            "G5_SETUP_LIST: actual registry has no repoRoot for {}: {registry}",
            cwd.display()
        )
    });
    let repo_identity = entry.get("repoIdentity").cloned().unwrap_or_else(|| {
        panic!("G5_SETUP_IDENTITY: registry entry has no repoIdentity: {entry}")
    });

    StartedRepo {
        cwd: cwd.to_path_buf(),
        sidequest_root: sidequest_root.to_path_buf(),
        child,
        name: name.to_owned(),
        entry,
        registry,
        repo_identity,
    }
}

fn prepare(
    runtime: ControlRuntime,
    name: &str,
    oracle: &VerifiedOracle,
) -> (OwnedFixture, StartedRepo) {
    let mut fixture = DisposableFixture::new(true);
    let tracked = fixture
        .snapshot_origin()
        .worktree
        .get("tracked.txt")
        .and_then(FileState::bytes)
        .unwrap_or_else(|| panic!("G5_SETUP_OWNERSHIP: seed tracked.txt bytes unavailable"))
        .to_vec();
    assert_eq!(tracked, b"second\n");
    ensure_version_gate(&fixture, runtime, oracle);
    let root = make_sidequest_root(&fixture, name, &fixture.cwd);
    if name == "baseline-control" {
        fixture.sidequest_root = Some(root.clone());
    }
    let started = start_repo(&fixture, runtime, name, &fixture.cwd, &root, oracle);
    (OwnedFixture { fixture, runtime }, started)
}

fn prepare_other_repo(owned: &OwnedFixture, oracle: &VerifiedOracle) -> StartedRepo {
    let source = &owned.fixture;
    let seed = source
        .snapshot_origin()
        .worktree
        .get("tracked.txt")
        .and_then(FileState::bytes)
        .unwrap_or_else(|| panic!("G5_SETUP_OWNERSHIP: source tracked bytes unavailable"))
        .to_vec();
    let root_b = owned_root(source).join("repo-b");
    assert!(root_b.starts_with(owned_root(source)));
    assert!(!root_b.starts_with(&source.cwd));
    assert!(!root_b.starts_with(source.home.join(".sd")));
    let clone = Repository::clone(&source.cwd.to_string_lossy(), &root_b)
        .unwrap_or_else(|error| panic!("G5_SETUP_OWNERSHIP: clone owned repository B: {error}"));
    {
        let mut config = clone
            .config()
            .unwrap_or_else(|error| panic!("G5_SETUP_OWNERSHIP: config repo B: {error}"));
        config
            .set_str("user.name", "Marcus Markiewicz")
            .expect("set repo B author name");
        config
            .set_str("user.email", "audit@example.invalid")
            .expect("set repo B author email");
        config
            .set_bool("core.autocrlf", false)
            .expect("disable repo B autocrlf");
    }
    fs::write(root_b.join("tracked.txt"), &seed)
        .unwrap_or_else(|error| panic!("G5_SETUP_OWNERSHIP: seed repo B tracked bytes: {error}"));
    assert_eq!(
        fs::read(root_b.join("tracked.txt")).expect("read repo B tracked file"),
        seed
    );
    let root_b = fs::canonicalize(root_b).expect("canonicalize repo B");
    let sidequest_root_b = make_sidequest_root(source, "g5-other", &root_b);
    start_repo(
        source,
        owned.runtime,
        "g5-other",
        &root_b,
        &sidequest_root_b,
        oracle,
    )
}

fn value_mentions_name(value: &Value, name: &str) -> bool {
    match value {
        Value::Object(object) => {
            object.get("name").and_then(Value::as_str) == Some(name)
                || object
                    .values()
                    .any(|value| value_mentions_name(value, name))
        }
        Value::Array(values) => values.iter().any(|value| value_mentions_name(value, name)),
        Value::String(text) => text.contains(name),
        _ => false,
    }
}

fn path_matches(value: &Value, path: &Path) -> bool {
    let Some(raw) = value.as_str() else {
        return false;
    };
    let candidate = PathBuf::from(raw);
    fs::canonicalize(candidate)
        .is_ok_and(|actual| fs::canonicalize(path).is_ok_and(|expected| actual == expected))
}

fn collect_objects<'a>(value: &'a Value, objects: &mut Vec<&'a Map<String, Value>>) {
    match value {
        Value::Object(object) => {
            objects.push(object);
            for nested in object.values() {
                collect_objects(nested, objects);
            }
        }
        Value::Array(values) => {
            for nested in values {
                collect_objects(nested, objects);
            }
        }
        _ => {}
    }
}

fn entry_for_root(value: &Value, root: &Path) -> Option<Value> {
    let mut objects = Vec::new();
    collect_objects(value, &mut objects);
    objects.into_iter().find_map(|object| {
        object
            .get("repoRoot")
            .filter(|candidate| path_matches(candidate, root))
            .map(|_| Value::Object(object.clone()))
    })
}

fn repo_entries(value: &Value) -> Vec<Value> {
    let mut objects = Vec::new();
    collect_objects(value, &mut objects);
    objects
        .into_iter()
        .filter(|object| object.contains_key("repoRoot"))
        .map(|object| Value::Object(object.clone()))
        .collect()
}

fn summary_object(value: &Value) -> Option<&Map<String, Value>> {
    match value {
        Value::Object(object) => {
            if SCAN_BUCKETS
                .iter()
                .all(|key| object.get(*key).is_some_and(Value::is_array))
            {
                return Some(object);
            }
            object.values().find_map(summary_object)
        }
        Value::Array(values) => values.iter().find_map(summary_object),
        _ => None,
    }
}

fn scan_view(value: &Value) -> Option<ScanView> {
    let summary = summary_object(value)?;
    let sidequests = summary.get("sidequests")?.as_array()?.to_vec();
    Some(ScanView {
        summary: Value::Object(summary.clone()),
        sidequests,
    })
}

fn scan_count_is_consistent(view: &ScanView) -> bool {
    let Some(summary) = view.summary.as_object() else {
        return false;
    };
    let total = SCAN_BUCKETS
        .iter()
        .filter_map(|key| summary.get(*key).and_then(Value::as_array))
        .map(Vec::len)
        .sum::<usize>();
    summary
        .get("count")
        .and_then(Value::as_u64)
        .is_some_and(|count| count == total as u64)
}

fn scan_row<'a>(view: &'a ScanView, name: &str) -> Option<&'a Value> {
    view.sidequests
        .iter()
        .find(|row| row.get("name").and_then(Value::as_str) == Some(name))
}

fn stream_name(entry: &Value) -> Option<&str> {
    entry.get("stream").and_then(Value::as_str)
}

fn resolved_stream_tip(root: &Path, stream: &str) -> Option<String> {
    let repository = Repository::open(root).ok()?;
    let reference = repository
        .find_reference(&format!("refs/sd/streams/{stream}"))
        .ok()?;
    reference
        .peel_to_commit()
        .ok()
        .map(|commit| commit.id().to_string())
}

fn exact_scan_row(
    row: &Value,
    entry: &Value,
    name: &str,
    child: &Path,
    stream_tip: Option<&str>,
    worktree_exists: bool,
    issue: Option<&str>,
) -> bool {
    let Some(object) = row.as_object() else {
        return false;
    };
    let Some(stream) = stream_name(entry) else {
        return false;
    };
    let expected_issue = issue.map_or(Value::Null, |issue| json!(issue));
    object.get("kind").and_then(Value::as_str) == Some("sidequest")
        && object.get("name").and_then(Value::as_str) == Some(name)
        && object.contains_key("state")
        && object.get("path").is_some_and(|value| {
            path_matches(value, child)
                || (!worktree_exists
                    && value.as_str().is_some_and(|raw| {
                        let candidate = Path::new(raw);
                        candidate.file_name() == child.file_name()
                            && candidate.parent().zip(child.parent()).is_some_and(
                                |(actual, expected)| {
                                    fs::canonicalize(actual).is_ok_and(|actual| {
                                        fs::canonicalize(expected)
                                            .is_ok_and(|expected| actual == expected)
                                    })
                                },
                            )
                    }))
        })
        && object.get("stream").and_then(Value::as_str) == Some(stream)
        && object.get("streamTip").and_then(Value::as_str) == stream_tip
        && object.get("worktreeExists").and_then(Value::as_bool) == Some(worktree_exists)
        && object.get("issue") == Some(&expected_issue)
        && entry
            .get("state")
            .is_none_or(|state| object.get("state") == Some(state))
}

fn scan_command(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    cwd: &Path,
    oracle: &VerifiedOracle,
) -> CommandRecord {
    let args = run_args(&["recovery", "scan"]);
    invoke(fixture, runtime, "recovery scan", &args, cwd, oracle)
}

fn snapshot_parts_equal(
    before: &behavior_parity::OriginSnapshot,
    after: &behavior_parity::OriginSnapshot,
) -> bool {
    before.head == after.head
        && before.refs == after.refs
        && before.index == after.index
        && before.worktree == after.worktree
        && before.profile == after.profile
        && before.registry == after.registry
}

fn emit_snapshot_delta(
    label: &str,
    before: &behavior_parity::OriginSnapshot,
    after: &behavior_parity::OriginSnapshot,
) {
    let paths = before
        .worktree
        .keys()
        .chain(after.worktree.keys())
        .collect::<std::collections::BTreeSet<_>>();
    let changed = paths
        .into_iter()
        .filter_map(|path| {
            let old = before.worktree.get(path);
            let new = after.worktree.get(path);
            (old != new).then(|| {
                json!({
                    "path": path, "before": old, "after": new,
                    "beforeBytes": old.and_then(FileState::bytes),
                    "afterBytes": new.and_then(FileState::bytes),
                })
            })
        })
        .collect::<Vec<_>>();
    evidence(
        label,
        json!({
            "changedWorktree": changed, "beforeHead": before.head, "afterHead": after.head,
            "beforeRefs": before.refs, "afterRefs": after.refs,
            "indexPreserved": before.index == after.index,
            "profilePreserved": before.profile == after.profile,
            "registryPreserved": before.registry == after.registry,
        }),
    );
}

fn scan_snapshot_parts_equal(
    before: &behavior_parity::OriginSnapshot,
    after: &behavior_parity::OriginSnapshot,
    scans: usize,
) -> bool {
    journal_snapshot_parts_equal(before, after, &vec![run_args(&["recovery", "scan"]); scans])
}

fn journal_snapshot_parts_equal(
    before: &behavior_parity::OriginSnapshot,
    after: &behavior_parity::OriginSnapshot,
    commands: &[Vec<String>],
) -> bool {
    journal_snapshot_parts_equal_for_exit(before, after, commands, 0)
}

fn journal_snapshot_parts_equal_for_exit(
    before: &behavior_parity::OriginSnapshot,
    after: &behavior_parity::OriginSnapshot,
    commands: &[Vec<String>],
    exit_code: i64,
) -> bool {
    let journal_path = ".sd/journal/0000000001.ndjson";
    let old = before
        .worktree
        .get(journal_path)
        .and_then(FileState::bytes)
        .unwrap_or_default();
    let Some(new) = after.worktree.get(journal_path).and_then(FileState::bytes) else {
        return false;
    };
    if !new.starts_with(old) {
        return false;
    }
    let rows = new[old.len()..]
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<Result<Vec<_>, _>>();
    let Ok(rows) = rows else {
        return false;
    };
    if rows.len() != commands.len() * 2
        || !rows.chunks_exact(2).zip(commands).all(|(pair, argv)| {
            let begin = &pair[0];
            let end = &pair[1];
            begin["v"] == 1
                && end["v"] == 1
                && begin["type"] == "begin"
                && begin["command"].as_str() == argv.first().map(String::as_str)
                && begin["argv"] == json!(argv)
                && begin["eventId"]
                    .as_str()
                    .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
                && end["eventId"] == begin["eventId"]
                && end["type"] == "end"
                && end["status"] == if exit_code == 0 { "ok" } else { "error" }
                && end["exitCode"] == exit_code
        })
    {
        return false;
    }
    let mut protected_before = before.clone();
    let mut protected_after = after.clone();
    protected_before.worktree.remove(journal_path);
    protected_after.worktree.remove(journal_path);
    snapshot_parts_equal(&protected_before, &protected_after)
}

fn cleanup_fixture(fixture: &mut OwnedFixture, label: &str) {
    fixture
        .fixture
        .cleanup()
        .unwrap_or_else(|error| panic!("G5_SETUP_OWNERSHIP: cleanup {label}: {error}"));
    evidence(
        &format!("cleanup-{label}"),
        json!({ "cleaned": true, "runtime": runtime_name(fixture.runtime) }),
    );
}

fn runtime_name(runtime: ControlRuntime) -> &'static str {
    match runtime {
        ControlRuntime::Native => "native",
        ControlRuntime::Oracle => "oracle",
    }
}

fn ensure_oracle_unchanged() {
    let verified = verify_frozen_oracle()
        .unwrap_or_else(|error| panic!("G5_SETUP_ORACLE: immutable oracle changed: {error}"));
    evidence("pinned-oracle-after", pinned_oracle_evidence(&verified));
}

fn artifact_path(fixture: &DisposableFixture, label: &str) -> PathBuf {
    let path = owned_root(fixture).join(format!("{label}.zip"));
    assert!(path.is_absolute());
    assert!(path.starts_with(owned_root(fixture)));
    assert!(!path.starts_with(&fixture.cwd));
    assert!(!path.starts_with(fixture.home.join(".sd")));
    assert!(!path.exists());
    path
}

fn run_export(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    cwd: &Path,
    destination: &Path,
    oracle: &VerifiedOracle,
) -> CommandRecord {
    let destination = destination.to_string_lossy().into_owned();
    let args = vec![
        "recovery".to_owned(),
        "export".to_owned(),
        "-o".to_owned(),
        destination,
    ];
    invoke(fixture, runtime, "recovery export", &args, cwd, oracle)
}

fn archive_json(archive: &mut ZipArchive<File>, name: &str) -> Result<Value, String> {
    let mut member = archive
        .by_name(name)
        .map_err(|error| format!("missing {name}: {error}"))?;
    let mut bytes = Vec::new();
    member
        .read_to_end(&mut bytes)
        .map_err(|error| format!("read {name}: {error}"))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("parse {name}: {error}"))
}

fn archive_view(path: &Path, repo: &Path) -> Result<ArchiveView, String> {
    let file = File::open(path).map_err(|error| format!("open archive: {error}"))?;
    let mut archive = ZipArchive::new(file).map_err(|error| format!("open zip: {error}"))?;
    let manifest = archive_json(&mut archive, "manifest.json")?;
    let sidequests = archive_json(&mut archive, "sidequests.json")?;
    let members = archive
        .file_names()
        .filter(|name| !name.ends_with('/'))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut payloads = BTreeMap::new();
    for name in &members {
        let mut member = archive
            .by_name(name)
            .map_err(|error| format!("read {name}: {error}"))?;
        let mut bytes = Vec::new();
        member
            .read_to_end(&mut bytes)
            .map_err(|error| format!("read {name}: {error}"))?;
        payloads.insert(name.clone(), bytes);
    }
    let entries = repo_entries(&sidequests);
    if entries.len() != 1 {
        return Err(format!(
            "sidequests.json v2index does not contain only one repository entry: {}",
            entries.len()
        ));
    }
    let entry = entry_for_root(&sidequests, repo)
        .ok_or_else(|| format!("sidequests.json has no repoRoot for {}", repo.display()))?;
    if !is_export_manifest(&manifest) {
        return Err(format!("unexpected export manifest: {manifest}"));
    }
    if named_count(&manifest, "sidequests") != Some(1) {
        return Err(format!("manifest sidequests count is not one: {manifest}"));
    }
    let workspace_files = members
        .iter()
        .filter(|name| name.starts_with("workspace/"))
        .count();
    let worktree_files = members
        .iter()
        .filter(|name| name.starts_with("worktree/"))
        .count();
    if named_count(&manifest, "workspaceFiles") != Some(workspace_files)
        || named_count(&manifest, "worktreeFiles") != Some(worktree_files)
    {
        return Err(format!(
            "manifest member counts differ from archive: workspaceFiles={workspace_files}, worktreeFiles={worktree_files}, manifest={manifest}"
        ));
    }
    Ok(ArchiveView {
        manifest,
        sidequests,
        entry,
        members,
        payloads,
        workspace_files,
        worktree_files,
    })
}

fn is_export_manifest(manifest: &Value) -> bool {
    manifest.get("kind").and_then(Value::as_str) == Some("soda-state-export")
        && manifest.get("version").and_then(Value::as_u64) == Some(1)
}

fn named_count(value: &Value, name: &str) -> Option<usize> {
    match value {
        Value::Object(object) => {
            if let Some(value) = object.get(name) {
                if let Some(count) = value.as_u64() {
                    return usize::try_from(count).ok();
                }
                if let Some(values) = value.as_array() {
                    return Some(values.len());
                }
            }
            object.values().find_map(|nested| named_count(nested, name))
        }
        Value::Array(values) => values.iter().find_map(|nested| named_count(nested, name)),
        _ => None,
    }
}

fn archive_evidence(view: &ArchiveView) -> Value {
    json!({
        "manifest": view.manifest,
        "sidequests": view.sidequests,
        "sourceEntry": view.entry,
        "members": view.members,
        "workspaceFiles": view.workspace_files,
        "worktreeFiles": view.worktree_files,
    })
}

fn run_import(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    cwd: &Path,
    source: &Path,
    oracle: &VerifiedOracle,
) -> CommandRecord {
    let source = source.to_string_lossy().into_owned();
    let args = vec![
        "recovery".to_owned(),
        "import".to_owned(),
        "-i".to_owned(),
        source,
    ];
    invoke(fixture, runtime, "recovery import", &args, cwd, oracle)
}

fn import_snapshot_valid(
    before: &behavior_parity::OriginSnapshot,
    after: &behavior_parity::OriginSnapshot,
    archive: &ArchiveView,
    artifact: &Path,
    runtime: ControlRuntime,
) -> bool {
    let mut protected_before = before.clone();
    let mut protected_after = after.clone();
    for (member, bytes) in &archive.payloads {
        let path = if let Some(relative) = member.strip_prefix("workspace/") {
            format!(".sd/{relative}")
        } else if let Some(relative) = member.strip_prefix("worktree/") {
            relative.to_owned()
        } else {
            continue;
        };
        if after.worktree.get(&path).and_then(FileState::bytes) != Some(bytes.as_slice()) {
            return false;
        }
        protected_before.worktree.remove(&path);
        protected_after.worktree.remove(&path);
    }
    let journal = ".sd/journal/0000000001.ndjson";
    let old = before
        .worktree
        .get(journal)
        .and_then(FileState::bytes)
        .unwrap_or_default();
    let Some(new) = after.worktree.get(journal).and_then(FileState::bytes) else {
        return false;
    };
    if !new.starts_with(old) {
        return false;
    }
    let rows = new[old.len()..]
        .split(|byte| *byte == b'\n')
        .filter(|row| !row.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<Result<Vec<_>, _>>();
    let Ok(rows) = rows else {
        return false;
    };
    let argv = vec![
        "recovery".to_owned(),
        "import".to_owned(),
        "-i".to_owned(),
        artifact.to_string_lossy().into_owned(),
    ];
    if rows.len() != 2 {
        return false;
    }
    if matches!(runtime, ControlRuntime::Oracle) {
        let Some(event) = rows[0]["eventId"].as_str() else {
            return false;
        };
        let history_path = ".sd/journal/undo/history.json";
        let Some(history) = snapshot_json(after, history_path) else {
            return false;
        };
        let Some(history_rows) = history["undo"].as_array() else {
            return false;
        };
        if history["version"] != 1
            || history_rows.len() != 1
            || history["redo"] != json!([])
            || history_rows[0]["eventId"] != event
            || history_rows[0]["command"] != "recovery"
            || history_rows[0]["argv"] != json!(argv)
            || history_rows[0]["status"] != "ok"
        {
            return false;
        }
        for (phase, state, row) in [("before", before, &rows[0]), ("after", after, &rows[1])] {
            let relative = format!("undo/snapshots/{event}-{phase}");
            let prefix = format!(".sd/journal/{relative}/");
            let Some(manifest) = snapshot_json(after, &format!("{prefix}manifest.json")) else {
                return false;
            };
            if row["undo"]["eligible"] != true
                || row["undo"]["eventId"] != event
                || row["undo"]["snapshot"] != relative
                || history_rows[0][phase]["rel"] != relative
                || history_rows[0][phase]["stateHash"] != manifest["stateHash"]
                || row["undo"]["stateHash"] != manifest["stateHash"]
                || manifest["kind"] != "soda-undo-snapshot"
                || manifest["version"] != 1
                || manifest["worktree"] != "main"
                || manifest["repoRoot"] != rows[0]["cwd"]
                || snapshot_json(after, &format!("{prefix}sidequests.json"))
                    != Some(state.registry_value())
                || manifest["ref"] != json!(state.head.symbolic_target)
                || state
                    .head
                    .symbolic_target
                    .as_ref()
                    .and_then(|name| state.refs.get(name))
                    .and_then(Option::as_deref)
                    != manifest["head"].as_str()
            {
                return false;
            }
            let mut workspace_count = 0;
            let mut worktree_count = 0;
            for (path, file) in after
                .worktree
                .iter()
                .filter(|(path, _)| path.starts_with(&prefix))
            {
                let relative = &path[prefix.len()..];
                if relative == "manifest.json" {
                    continue;
                }
                let expected = if relative == "sidequests.json" {
                    if file
                        .bytes()
                        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
                        != Some(state.registry_value())
                    {
                        return false;
                    }
                    continue;
                } else if let Some(relative) = relative.strip_prefix("workspace/") {
                    workspace_count += 1;
                    state.worktree.get(&format!(".sd/{relative}"))
                } else if let Some(relative) = relative.strip_prefix("worktree/") {
                    worktree_count += 1;
                    state.worktree.get(relative)
                } else {
                    return false;
                };
                if expected.and_then(FileState::bytes) != file.bytes() {
                    return false;
                }
            }
            if manifest["workspaceFiles"] != workspace_count
                || manifest["worktreeFiles"] != worktree_count
                || manifest["sidequests"] != repo_entries(&state.registry_value()).len()
            {
                return false;
            }
            let paths = after
                .worktree
                .keys()
                .filter(|path| path.starts_with(&prefix))
                .cloned()
                .collect::<Vec<_>>();
            for path in paths {
                protected_before.worktree.remove(&path);
                protected_after.worktree.remove(&path);
            }
        }
        protected_before.worktree.remove(history_path);
        protected_after.worktree.remove(history_path);
        for path in [
            ".sd/journal/undo/writer-gc-lease/.lock",
            ".sd/worktrees/main/carry-guard/.lock",
        ] {
            if after.worktree.get(path).and_then(FileState::bytes) != Some(b"".as_slice()) {
                return false;
            }
            protected_before.worktree.remove(path);
            protected_after.worktree.remove(path);
        }
    }
    protected_after.registry = protected_before.registry.clone();
    journal_snapshot_parts_equal(&protected_before, &protected_after, &[argv])
}

fn snapshot_json(snapshot: &behavior_parity::OriginSnapshot, path: &str) -> Option<Value> {
    snapshot
        .worktree
        .get(path)
        .and_then(FileState::bytes)
        .and_then(|bytes| serde_json::from_slice(bytes).ok())
}

fn entry_without_target_root(entry: &Value) -> Value {
    let mut entry = entry.clone();
    if let Some(object) = entry.as_object_mut() {
        object.remove("repoRoot");
    }
    entry
}

fn validate_import(
    receiver: &DisposableFixture,
    source_entry: &Value,
    control_entry: &Value,
    record: &CommandRecord,
    archive: &ArchiveView,
) -> Result<Value, String> {
    if !record.success {
        return Err(format!(
            "import failed with {:?}: {}; {}",
            record.exit_code, record.stdout, record.stderr
        ));
    }
    let value: Value = serde_json::from_str(&record.stdout)
        .map_err(|error| format!("import returned invalid JSON: {error}"))?;
    if envelope_flag(&value) == Some(false) {
        return Err(format!("import returned false envelope: {value}"));
    }
    if named_count(&value, "sidequests") != Some(1)
        || named_count(&value, "workspaceFiles") != Some(archive.workspace_files)
        || named_count(&value, "worktreeFiles") != Some(archive.worktree_files)
    {
        return Err(format!(
            "import result counts differ from artifact: {value}"
        ));
    }
    let bytes = fs::read(receiver.registry_path()).map_err(|error| {
        format!(
            "read merged registry {}: {error}",
            receiver.registry_path().display()
        )
    })?;
    let registry: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse merged registry: {error}"))?;
    let imported_name = source_entry.get("name").and_then(Value::as_str);
    let imported = imported_name
        .and_then(|name| entry_for_root_and_name(&registry, &receiver.cwd, name))
        .ok_or_else(|| "merged registry is missing receiver repoRoot".to_owned())?;
    if entry_without_target_root(&imported) != entry_without_target_root(source_entry) {
        return Err(format!(
            "merged source entry fields changed: source={source_entry}; imported={imported}"
        ));
    }
    if imported
        .get("repoRoot")
        .is_none_or(|value| !path_matches(value, &receiver.cwd))
    {
        return Err(format!(
            "merged entry repoRoot was not rewritten to receiver: {imported}"
        ));
    }
    let retained_control = control_entry
        .get("name")
        .and_then(Value::as_str)
        .and_then(|name| entry_for_root_and_name(&registry, &receiver.cwd, name));
    if retained_control.as_ref() != Some(control_entry) {
        return Err(format!(
            "receiver's distinct control entry changed: before={control_entry}; after={registry}"
        ));
    }
    Ok(value)
}

fn cleanup_pair(first: &mut OwnedFixture, second: &mut OwnedFixture, label: &str) {
    cleanup_fixture(first, &format!("{label}-first"));
    cleanup_fixture(second, &format!("{label}-second"));
    ensure_oracle_unchanged();
}

#[test]
#[ignore = "bounded public recovery registry parity contract"]
fn public_start_scan_includes_identity_scoped_sidequest() {
    let oracle = oracle();
    evidence("pinned-oracle", pinned_oracle_evidence(&oracle));
    let (mut reference, reference_repo) =
        prepare(ControlRuntime::Oracle, "baseline-control", &oracle);
    let (mut native, native_repo) = prepare(ControlRuntime::Native, "baseline-control", &oracle);
    let reference_other = prepare_other_repo(&reference, &oracle);
    let native_other = prepare_other_repo(&native, &oracle);
    for (current, other) in [
        (&reference_repo, &reference_other),
        (&native_repo, &native_other),
    ] {
        assert_ne!(
            current.repo_identity, other.repo_identity,
            "G5_SETUP_IDENTITY: repositories must have distinct identities"
        );
        assert_eq!(
            entry_for_root(&other.registry, &current.cwd),
            Some(current.entry.clone()),
            "G5_SETUP_LIST: source entry must remain registered"
        );
        assert_eq!(
            entry_for_root(&other.registry, &other.cwd),
            Some(other.entry.clone()),
            "G5_SETUP_LIST: second repository entry must be registered"
        );
    }

    let reference_before = reference.fixture.snapshot_origin();
    let reference_scan_record = scan_command(
        &reference.fixture,
        ControlRuntime::Oracle,
        &reference_repo.cwd,
        &oracle,
    );
    let reference_scan_json = assert_success(&reference_scan_record, "LIST");
    let reference_after = reference.fixture.snapshot_origin();
    emit_snapshot_delta("scan-reference-delta", &reference_before, &reference_after);
    let reference_scan_stable = scan_snapshot_parts_equal(&reference_before, &reference_after, 1);
    let reference_scan = scan_view(&reference_scan_json);
    let reference_tip = stream_name(&reference_repo.entry)
        .and_then(|stream| resolved_stream_tip(&reference_repo.cwd, stream));
    let reference_row = reference_scan
        .as_ref()
        .and_then(|view| scan_row(view, "baseline-control"));
    let reference_valid = reference_scan.as_ref().is_some_and(|view| {
        reference_scan_stable
            && view.sidequests.len() == 1
            && scan_count_is_consistent(view)
            && reference_row.is_some_and(|row| {
                exact_scan_row(
                    row,
                    &reference_repo.entry,
                    "baseline-control",
                    &reference_repo.child,
                    reference_tip.as_deref(),
                    true,
                    None,
                )
            })
    });

    let native_before = native.fixture.snapshot_origin();
    let native_scan_record = scan_command(
        &native.fixture,
        ControlRuntime::Native,
        &native_repo.cwd,
        &oracle,
    );
    let native_scan_json = serde_json::from_str::<Value>(&native_scan_record.stdout).ok();
    let native_after = native.fixture.snapshot_origin();
    emit_snapshot_delta("scan-native-delta", &native_before, &native_after);
    let native_scan = native_scan_json.as_ref().and_then(scan_view);
    let native_tip = stream_name(&native_repo.entry)
        .and_then(|stream| resolved_stream_tip(&native_repo.cwd, stream));
    let native_row = native_scan
        .as_ref()
        .and_then(|view| scan_row(view, "baseline-control"));
    let native_valid = native_scan_record.success
        && native_scan_json
            .as_ref()
            .is_some_and(|value| envelope_flag(value) != Some(false))
        && scan_snapshot_parts_equal(&native_before, &native_after, 1)
        && native_scan.as_ref().is_some_and(|view| {
            view.sidequests.len() == 1
                && scan_count_is_consistent(view)
                && native_row.is_some_and(|row| {
                    exact_scan_row(
                        row,
                        &native_repo.entry,
                        "baseline-control",
                        &native_repo.child,
                        native_tip.as_deref(),
                        true,
                        None,
                    )
                })
        });

    let control = json!({
        "oraclePositiveProjection": reference_valid,
        "oracleSnapshotPreserved": reference_scan_stable,
        "oracleIdentity": reference_repo.repo_identity,
        "oracleOtherRepoIdentity": reference_other.repo_identity,
        "oracleRegistryEntry": reference_repo.entry,
        "oracleScan": reference_scan.map(|view| view.summary),
        "nativeIdentity": native_repo.repo_identity,
        "nativeOtherRepoIdentity": native_other.repo_identity,
        "nativeRegistryEntry": native_repo.entry,
        "nativeScanSucceeded": native_scan_record.success,
        "nativeScan": native_scan.map(|view| view.summary),
        "nativeSnapshotPreserved": scan_snapshot_parts_equal(&native_before, &native_after, 1),
    });
    cleanup_pair(&mut reference, &mut native, "scan-inclusion");
    assert!(
        reference_valid,
        "G5_SETUP_LIST: frozen oracle scan did not supply a populated positive projection: {control}"
    );
    assert!(
        native_valid,
        "G5_SCAN_POPULATED: public native recovery scan omitted or corrupted the registered active sidequest: {control}"
    );
}

#[test]
#[ignore = "bounded public recovery fault projection contract"]
fn scan_reports_missing_child_and_missing_stream_ref() {
    let oracle = oracle();
    evidence("pinned-oracle", pinned_oracle_evidence(&oracle));
    let (mut reference, reference_repo) =
        prepare(ControlRuntime::Oracle, "baseline-control", &oracle);
    let (mut native, native_repo) = prepare(ControlRuntime::Native, "baseline-control", &oracle);

    let mut observations = Vec::new();
    let mut oracle_valid = true;
    let mut native_valid = true;
    for (owned, repo) in [
        (&mut reference, &reference_repo),
        (&mut native, &native_repo),
    ] {
        let runtime = owned.runtime;
        let before = owned.fixture.snapshot_origin();
        let healthy_record = scan_command(&owned.fixture, runtime, &repo.cwd, &oracle);
        let healthy_json = serde_json::from_str::<Value>(&healthy_record.stdout).ok();
        let healthy = healthy_json.as_ref().and_then(scan_view);
        let stream = stream_name(&repo.entry).map(str::to_owned);
        let tip = stream
            .as_deref()
            .and_then(|stream| resolved_stream_tip(&repo.cwd, stream));
        let missing_child = repo
            .sidequest_root
            .join(format!("{}-owned-missing", repo.name));
        assert!(
            !missing_child.exists()
                && missing_child.starts_with(&repo.sidequest_root)
                && !missing_child.starts_with(&repo.cwd),
            "G5_SETUP_OWNERSHIP: missing-child fault path is not isolated"
        );
        fs::rename(&repo.child, &missing_child).unwrap_or_else(|error| {
            panic!("G5_SETUP_FAULT_INJECTION: rename owned child: {error}")
        });
        let missing_child_record = scan_command(&owned.fixture, runtime, &repo.cwd, &oracle);
        let missing_child_json = serde_json::from_str::<Value>(&missing_child_record.stdout).ok();
        let missing_child_view = missing_child_json.as_ref().and_then(scan_view);
        let missing_child_row = missing_child_view
            .as_ref()
            .and_then(|view| scan_row(view, &repo.name));
        let missing_child_valid = missing_child_record.success
            && missing_child_row.is_some_and(|row| {
                exact_scan_row(
                    row,
                    &repo.entry,
                    &repo.name,
                    &repo.child,
                    tip.as_deref(),
                    false,
                    Some("missing-worktree"),
                )
            });
        fs::rename(&missing_child, &repo.child).unwrap_or_else(|error| {
            panic!("G5_SETUP_FAULT_INJECTION: restore owned child: {error}")
        });

        let stream = stream.expect("G5_SETUP_IDENTITY: registry stream missing");
        let repository = Repository::open(&repo.cwd)
            .unwrap_or_else(|error| panic!("G5_SETUP_FAULT_INJECTION: open child: {error}"));
        let stream_ref = format!("refs/sd/streams/{stream}");
        let mut reference = repository
            .find_reference(&stream_ref)
            .unwrap_or_else(|error| {
                panic!("G5_SETUP_FAULT_INJECTION: exact owned stream reference missing: {error}")
            });
        reference
            .delete()
            .unwrap_or_else(|error| panic!("G5_SETUP_FAULT_INJECTION: delete owned ref: {error}"));
        let missing_ref_record = scan_command(&owned.fixture, runtime, &repo.cwd, &oracle);
        let missing_ref_json = serde_json::from_str::<Value>(&missing_ref_record.stdout).ok();
        let missing_ref_view = missing_ref_json.as_ref().and_then(scan_view);
        let missing_ref_row = missing_ref_view
            .as_ref()
            .and_then(|view| scan_row(view, &repo.name));
        let missing_ref_valid = missing_ref_record.success
            && missing_ref_row.is_some_and(|row| {
                exact_scan_row(
                    row,
                    &repo.entry,
                    &repo.name,
                    &repo.child,
                    None,
                    true,
                    Some("missing-stream-ref"),
                )
            });

        fs::rename(&repo.child, &missing_child).unwrap_or_else(|error| {
            panic!("G5_SETUP_FAULT_INJECTION: move child for priority check: {error}")
        });
        let both_missing_record = scan_command(&owned.fixture, runtime, &repo.cwd, &oracle);
        let both_missing_json = serde_json::from_str::<Value>(&both_missing_record.stdout).ok();
        let both_missing_view = both_missing_json.as_ref().and_then(scan_view);
        let both_missing_row = both_missing_view
            .as_ref()
            .and_then(|view| scan_row(view, &repo.name));
        let priority_valid = both_missing_record.success
            && both_missing_row.is_some_and(|row| {
                exact_scan_row(
                    row,
                    &repo.entry,
                    &repo.name,
                    &repo.child,
                    None,
                    false,
                    Some("missing-stream-ref"),
                )
            });
        fs::rename(&missing_child, &repo.child).unwrap_or_else(|error| {
            panic!("G5_SETUP_FAULT_INJECTION: restore child after priority check: {error}")
        });
        let target =
            git2::Oid::from_str(tip.as_deref().expect("owned stream target before faults"))
                .expect("owned stream target OID");
        repository
            .reference(&stream_ref, target, false, "restore owned scan fault")
            .expect("restore exact owned stream ref");

        let after = owned.fixture.snapshot_origin();
        emit_snapshot_delta(
            &format!("scan-faults-{}-delta", runtime_name(runtime)),
            &before,
            &after,
        );
        let readonly_stable = scan_snapshot_parts_equal(&before, &after, 4);
        let row_valid = healthy_record.success
            && healthy.as_ref().is_some_and(|view| {
                scan_count_is_consistent(view)
                    && scan_row(view, &repo.name).is_some_and(|row| {
                        exact_scan_row(
                            row,
                            &repo.entry,
                            &repo.name,
                            &repo.child,
                            tip.as_deref(),
                            true,
                            None,
                        )
                    })
            });
        let valid = row_valid
            && missing_child_valid
            && missing_ref_valid
            && priority_valid
            && readonly_stable;
        if matches!(runtime, ControlRuntime::Oracle) {
            oracle_valid &= valid;
        } else {
            native_valid &= valid;
        }
        observations.push(json!({
            "runtime": runtime_name(runtime),
            "healthyProjection": healthy,
            "healthyReferenceTip": tip,
            "missingChildPath": missing_child,
            "missingChildProjection": missing_child_view,
            "missingRefName": stream,
            "missingRefProjection": missing_ref_view,
            "bothMissingProjection": both_missing_view,
            "originAndRegistryStableAcrossScans": readonly_stable,
        }));
    }
    evidence("fault-injection", json!(observations));
    cleanup_pair(&mut reference, &mut native, "scan-faults");
    assert!(
        oracle_valid,
        "G5_SETUP_LIST: frozen oracle did not provide the required fault projections"
    );
    assert!(
        native_valid,
        "G5_SCAN_EVIDENCE: native fault projection diverged, lacked reference evidence, or changed readonly state"
    );
}

#[test]
#[ignore = "bounded recovery raw stream reference contract"]
fn scan_reads_raw_stream_tip_without_loading_its_object() {
    let oracle = oracle();
    let mut reference_valid = true;
    let mut native_valid = true;
    for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
        let (mut owned, started) = prepare(runtime, "baseline-control", &oracle);
        let initial = owned.fixture.snapshot_origin();
        let repository = Repository::open(&started.cwd).expect("open owned raw-ref control");
        let head = repository
            .head()
            .expect("read owned HEAD")
            .peel_to_commit()
            .expect("read owned commit");
        let tree = head.tree().expect("read owned tree");
        let signature = head.author();
        let tip = repository
            .commit(
                None,
                &signature,
                &signature,
                "G5 raw-ref object control",
                &tree,
                &[&head],
            )
            .expect("write owned unreachable control commit");
        let hex = tip.to_string();
        let object_path = repository
            .path()
            .join("objects")
            .join(&hex[..2])
            .join(&hex[2..]);
        let object_bytes = fs::read(&object_path).expect("capture actual loose control object");
        let stream = stream_name(&started.entry).expect("recorded Soda stream");
        let name = format!("refs/sd/streams/{stream}");
        let original_tip = repository
            .find_reference(&name)
            .expect("read original Soda ref")
            .target()
            .expect("original Soda ref is direct");
        let alias = "refs/sd/streams/g5-raw-object-alias";
        repository
            .reference(alias, tip, false, "owned raw-ref alias")
            .expect("create owned alias");
        repository
            .reference(&name, tip, true, "owned direct raw-ref control")
            .expect("set direct Soda control ref");
        fs::remove_file(&object_path).expect("remove only captured owned loose object");
        let mut valid = true;
        for symbolic in [false, true] {
            if symbolic {
                repository
                    .reference_symbolic(&name, alias, true, "owned symbolic raw-ref control")
                    .expect("set symbolic Soda control ref");
            }
            let before = owned.fixture.snapshot_origin();
            let record = scan_command(&owned.fixture, runtime, &started.cwd, &oracle);
            let value = serde_json::from_str::<Value>(&record.stdout).ok();
            let view = value.as_ref().and_then(scan_view);
            let after = owned.fixture.snapshot_origin();
            let protected = scan_snapshot_parts_equal(&before, &after, 1);
            let row_valid = record.success
                && protected
                && view.as_ref().is_some_and(|view| {
                    view.sidequests.len() == 1
                        && scan_count_is_consistent(view)
                        && scan_row(view, "baseline-control").is_some_and(|row| {
                            exact_scan_row(
                                row,
                                &started.entry,
                                "baseline-control",
                                &started.child,
                                Some(&hex),
                                true,
                                None,
                            )
                        })
                });
            valid &= row_valid;
            evidence(
                "raw-ref-control",
                json!({
                    "runtime": runtime_name(runtime), "symbolic": symbolic, "tip": hex,
                    "protected": protected, "valid": row_valid, "scan": view.map(|view| view.summary),
                }),
            );
        }
        repository
            .reference(&name, original_tip, true, "restore owned Soda ref")
            .expect("restore original Soda ref");
        repository
            .find_reference(alias)
            .expect("read owned alias")
            .delete()
            .expect("remove owned alias");
        fs::write(&object_path, &object_bytes).expect("restore captured loose object bytes");
        let restored = owned.fixture.snapshot_origin();
        let restored_valid = fs::read(&object_path).expect("read restored object") == object_bytes
            && scan_snapshot_parts_equal(&initial, &restored, 2);
        drop(signature);
        drop(tree);
        drop(head);
        drop(repository);
        cleanup_fixture(&mut owned, "raw-ref");
        if matches!(runtime, ControlRuntime::Oracle) {
            reference_valid &= valid && restored_valid;
        } else {
            native_valid &= valid && restored_valid;
        }
    }
    ensure_oracle_unchanged();
    assert!(
        reference_valid,
        "G5_SETUP_RAW_REF: reference raw-ref control or restoration failed"
    );
    assert!(
        native_valid,
        "G5_SCAN_RAW_REF: native scan materialized a raw stream target"
    );
}

#[test]
#[ignore = "bounded public recovery export index contract"]
fn export_preserves_scoped_registry_index_and_counts() {
    let oracle = oracle();
    evidence("pinned-oracle", pinned_oracle_evidence(&oracle));
    let (mut reference, reference_repo) =
        prepare(ControlRuntime::Oracle, "baseline-control", &oracle);
    let (mut native, native_repo) = prepare(ControlRuntime::Native, "baseline-control", &oracle);
    let mut repo_b_data = Vec::new();
    let mut oracle_export_valid = true;
    let mut native_export_valid = true;

    for (owned, repo) in [
        (&mut reference, &reference_repo),
        (&mut native, &native_repo),
    ] {
        let source = &owned.fixture;
        let repo_b = prepare_other_repo(owned, &oracle);
        assert_ne!(
            repo.repo_identity, repo_b.repo_identity,
            "G5_SETUP_IDENTITY: current repoIdentity is not distinct"
        );
        assert!(
            json_contains_canonical_path(&repo_b.registry, &repo_b.child),
            "G5_SETUP_LIST: repo B entry not preserved in global index"
        );

        let artifact = artifact_path(source, "g5-registry-export");
        let before = source.snapshot_origin();
        let export = run_export(source, owned.runtime, &repo.cwd, &artifact, &oracle);
        let export_json = serde_json::from_str::<Value>(&export.stdout).ok();
        let archive_result = archive_view(&artifact, &repo.cwd);
        let archive_error = archive_result.as_ref().err().cloned();
        let archive = archive_result.ok();
        let after = source.snapshot_origin();
        emit_snapshot_delta("export-index-delta", &before, &after);
        let source_entry = entry_for_root(&before.registry_value(), &repo.cwd);
        let source_entry_matches = source_entry
            .as_ref()
            .is_some_and(|entry| archive.as_ref().is_some_and(|view| &view.entry == entry));
        let output_count_matches = export_json
            .as_ref()
            .is_some_and(|value| named_count(value, "sidequests") == Some(1));
        let index_stable = before.registry == after.registry;
        let origin_stable = journal_snapshot_parts_equal(
            &before,
            &after,
            &[vec![
                "recovery".to_owned(),
                "export".to_owned(),
                "-o".to_owned(),
                artifact.to_string_lossy().into_owned(),
            ]],
        );
        let archive_valid = export.success
            && export_json
                .as_ref()
                .is_some_and(|value| envelope_flag(value) != Some(false))
            && archive.is_some()
            && source_entry_matches
            && output_count_matches
            && index_stable
            && origin_stable;
        repo_b_data.push(json!({
            "runtime": runtime_name(owned.runtime),
            "repoIdentityA": repo.repo_identity,
            "repoIdentityB": repo_b.repo_identity,
            "repoBEntryPreserved": true,
            "exportRecord": export,
            "archive": archive.as_ref().map(archive_evidence),
            "archiveError": archive_error,
            "indexStable": index_stable,
            "originStable": origin_stable,
        }));
        if matches!(owned.runtime, ControlRuntime::Oracle) {
            oracle_export_valid &= archive_valid;
        } else {
            native_export_valid &= archive_valid;
        }
    }
    evidence("export-index", json!(repo_b_data));
    cleanup_pair(&mut reference, &mut native, "export-index-complete");
    assert!(
        oracle_export_valid,
        "G5_SETUP_ARTIFACT: frozen oracle export failed producer controls"
    );
    assert!(
        native_export_valid,
        "G5_EXPORT_INDEX: native recovery export did not preserve scoped index, archive counts, or source state"
    );
}

#[test]
#[ignore = "bounded TypeScript producer to Rust consumer preservation contract"]
fn typescript_export_imports_into_rust_preserving_other_entries() {
    cross_import_direction(ControlRuntime::Oracle, ControlRuntime::Native);
}

#[test]
#[ignore = "bounded Rust producer to TypeScript consumer preservation contract"]
fn rust_export_imports_into_typescript_preserving_other_entries() {
    cross_import_direction(ControlRuntime::Native, ControlRuntime::Oracle);
}

fn cross_import_direction(producer_runtime: ControlRuntime, cross_runtime: ControlRuntime) {
    let oracle = oracle();
    evidence("pinned-oracle", pinned_oracle_evidence(&oracle));
    let name = "baseline-control";
    let (mut producer, producer_repo) = prepare(producer_runtime, name, &oracle);
    let local_name = "g5-receiver-control";
    let (mut local_receiver, local_control) = prepare(producer_runtime, local_name, &oracle);
    let cross_name = "g5-receiver-control";
    let (mut cross_receiver, cross_control) = prepare(cross_runtime, cross_name, &oracle);
    let artifact = artifact_path(&producer.fixture, "g5-cross-runtime-export");
    let producer_before = producer.fixture.snapshot_origin();
    let export = run_export(
        &producer.fixture,
        producer_runtime,
        &producer_repo.cwd,
        &artifact,
        &oracle,
    );
    let export_json = serde_json::from_str::<Value>(&export.stdout).ok();
    let archive = archive_view(&artifact, &producer_repo.cwd).ok();
    let producer_after = producer.fixture.snapshot_origin();
    let source_entry = entry_for_root(&producer_before.registry_value(), &producer_repo.cwd);
    let producer_valid = export.success
        && export_json
            .as_ref()
            .is_some_and(|value| envelope_flag(value) != Some(false))
        && export_json
            .as_ref()
            .is_some_and(|value| named_count(value, "sidequests") == Some(1))
        && archive
            .as_ref()
            .is_some_and(|view| source_entry.as_ref() == Some(&view.entry))
        && journal_snapshot_parts_equal(
            &producer_before,
            &producer_after,
            &[vec![
                "recovery".to_owned(),
                "export".to_owned(),
                "-o".to_owned(),
                artifact.to_string_lossy().into_owned(),
            ]],
        );

    let Some(archive_view) = archive else {
        let evidence_row = json!({
            "producerRuntime": runtime_name(producer_runtime),
            "export": export,
            "producerValidated": false,
            "localReaderInvoked": false,
            "crossReaderInvoked": false,
        });
        cleanup_fixture(&mut producer, "cross-producer");
        cleanup_fixture(&mut local_receiver, "cross-local");
        cleanup_fixture(&mut cross_receiver, "cross-receiver");
        ensure_oracle_unchanged();
        evidence("cross-direction", evidence_row);
        assert!(
            producer_valid,
            "G5_EXPORT_INDEX: producer archive did not qualify for consumer testing"
        );
        return;
    };
    if !producer_valid {
        let evidence_row = json!({
            "producerRuntime": runtime_name(producer_runtime),
            "export": export,
            "archive": archive_evidence(&archive_view),
            "producerValidated": false,
            "localReaderInvoked": false,
            "crossReaderInvoked": false,
        });
        cleanup_fixture(&mut producer, "cross-producer");
        cleanup_fixture(&mut local_receiver, "cross-local");
        cleanup_fixture(&mut cross_receiver, "cross-receiver");
        ensure_oracle_unchanged();
        evidence("cross-direction", evidence_row);
        assert!(
            producer_valid,
            "G5_EXPORT_INDEX: producer archive did not qualify for consumer testing"
        );
        return;
    }
    let source_entry = source_entry.expect("validated producer registry source entry");
    let artifact_bytes =
        fs::read(&artifact).expect("read closed, validated producer artifact bytes");
    let local_before = local_receiver.fixture.snapshot_origin();
    let local_control_entry = local_control.entry.clone();
    let local_import = run_import(
        &local_receiver.fixture,
        producer_runtime,
        &local_control.cwd,
        &artifact,
        &oracle,
    );
    let local_result = validate_import(
        &local_receiver.fixture,
        &archive_view.entry,
        &local_control_entry,
        &local_import,
        &archive_view,
    );
    let local_after = local_receiver.fixture.snapshot_origin();
    emit_snapshot_delta("local-import-delta", &local_before, &local_after);

    let cross_before = cross_receiver.fixture.snapshot_origin();
    let cross_control_entry = cross_control.entry.clone();
    let cross_import = run_import(
        &cross_receiver.fixture,
        cross_runtime,
        &cross_control.cwd,
        &artifact,
        &oracle,
    );
    let cross_result = validate_import(
        &cross_receiver.fixture,
        &archive_view.entry,
        &cross_control_entry,
        &cross_import,
        &archive_view,
    );
    let cross_after = cross_receiver.fixture.snapshot_origin();
    emit_snapshot_delta("cross-import-delta", &cross_before, &cross_after);
    let artifact_unchanged = fs::read(&artifact).ok().as_deref() == Some(artifact_bytes.as_slice());
    let local_preserved = import_snapshot_valid(
        &local_before,
        &local_after,
        &archive_view,
        &artifact,
        producer_runtime,
    );
    let cross_preserved = import_snapshot_valid(
        &cross_before,
        &cross_after,
        &archive_view,
        &artifact,
        cross_runtime,
    );
    let local_valid = local_result.is_ok() && local_preserved && artifact_unchanged;
    let cross_valid = cross_result.is_ok() && cross_preserved && artifact_unchanged;
    let stage = json!({
        "producerRuntime": runtime_name(producer_runtime),
        "crossRuntime": runtime_name(cross_runtime),
        "sourceEntry": source_entry,
        "archive": archive_evidence(&archive_view),
        "localImport": local_import,
        "localImportResult": local_result.as_ref().ok(),
        "localImportError": local_result.err(),
        "crossImport": cross_import,
        "crossImportResult": cross_result.as_ref().ok(),
        "crossImportError": cross_result.err(),
        "localOriginPreserved": local_preserved,
        "crossOriginPreserved": cross_preserved,
        "artifactUnchanged": artifact_unchanged,
    });
    cleanup_fixture(&mut producer, "cross-producer");
    cleanup_fixture(&mut local_receiver, "cross-local");
    cleanup_fixture(&mut cross_receiver, "cross-receiver");
    ensure_oracle_unchanged();
    evidence("cross-direction", stage);
    if matches!(producer_runtime, ControlRuntime::Oracle) {
        assert!(
            local_valid,
            "G5_SETUP_LOCAL_CONSUMER: reference import control failed"
        );
    } else {
        assert!(
            local_valid,
            "G5_IMPORT_INDEX: native own-runtime import failed"
        );
    }
    assert!(
        cross_valid,
        "G5_IMPORT_INDEX: cross-runtime recovery import failed to merge scoped entries"
    );
}

#[test]
#[ignore = "bounded native malformed recovery error-boundary controls"]
fn native_recovery_preserves_malformed_error_boundaries() {
    let oracle = oracle();
    evidence("pinned-oracle", pinned_oracle_evidence(&oracle));
    let cases = [
        "missing-input",
        "non-zip",
        "zip-without-manifest",
        "unsafe-member",
    ];
    let mut all_valid = true;
    let mut case_evidence = Vec::new();
    for case in cases {
        let (mut reference, reference_repo) =
            prepare(ControlRuntime::Oracle, "baseline-control", &oracle);
        let (mut native, native_repo) =
            prepare(ControlRuntime::Native, "baseline-control", &oracle);
        let reference_path = owned_root(&reference.fixture).join(format!("invalid-{case}.zip"));
        let native_path = owned_root(&native.fixture).join(format!("invalid-{case}.zip"));
        assert!(!reference_path.starts_with(&reference_repo.cwd));
        assert!(!native_path.starts_with(&native_repo.cwd));
        match case {
            "missing-input" => {}
            "non-zip" => {
                fs::write(&reference_path, b"not a zip archive")
                    .expect("write owned oracle non-zip input");
                fs::write(&native_path, b"not a zip archive")
                    .expect("write owned native non-zip input");
            }
            "zip-without-manifest" => {
                write_zip(&reference_path, &[("unrelated.txt", b"owned")]);
                write_zip(&native_path, &[("unrelated.txt", b"owned")]);
            }
            "unsafe-member" => {
                let valid_oracle_artifact =
                    artifact_path(&reference.fixture, "g5-valid-oracle-export");
                let export = run_export(
                    &reference.fixture,
                    ControlRuntime::Oracle,
                    &reference_repo.cwd,
                    &valid_oracle_artifact,
                    &oracle,
                );
                assert!(
                    export.success
                        && archive_view(&valid_oracle_artifact, &reference_repo.cwd).is_ok(),
                    "G5_SETUP_ARTIFACT: oracle producer did not create a valid archive"
                );
                let base = valid_oracle_artifact.as_path();
                append_unsafe_member(base, &reference_path);
                append_unsafe_member(base, &native_path);
            }
            _ => unreachable!(),
        }
        let reference_before = reference.fixture.snapshot_origin();
        let native_before = native.fixture.snapshot_origin();
        let reference_import = run_import(
            &reference.fixture,
            ControlRuntime::Oracle,
            &reference_repo.cwd,
            &reference_path,
            &oracle,
        );
        let native_import = run_import(
            &native.fixture,
            ControlRuntime::Native,
            &native_repo.cwd,
            &native_path,
            &oracle,
        );
        let reference_after = reference.fixture.snapshot_origin();
        let native_after = native.fixture.snapshot_origin();
        emit_snapshot_delta(
            &format!("failure-{case}-oracle"),
            &reference_before,
            &reference_after,
        );
        emit_snapshot_delta(
            &format!("failure-{case}-native"),
            &native_before,
            &native_after,
        );
        let reference_exit = if case == "missing-input" { 2 } else { 1 };
        let mut protected_reference_after = reference_after.clone();
        let carry_lock = ".sd/worktrees/main/carry-guard/.lock";
        let reference_lock_valid = reference_after
            .worktree
            .get(carry_lock)
            .and_then(FileState::bytes)
            == Some(b"".as_slice());
        let mut protected_reference_before = reference_before.clone();
        protected_reference_before.worktree.remove(carry_lock);
        protected_reference_after.worktree.remove(carry_lock);
        let reference_preserved = reference_lock_valid
            && journal_snapshot_parts_equal_for_exit(
                &protected_reference_before,
                &protected_reference_after,
                &[vec![
                    "recovery".to_owned(),
                    "import".to_owned(),
                    "-i".to_owned(),
                    reference_path.to_string_lossy().into_owned(),
                ]],
                reference_exit,
            );
        let native_preserved = journal_snapshot_parts_equal_for_exit(
            &native_before,
            &native_after,
            &[vec![
                "recovery".to_owned(),
                "import".to_owned(),
                "-i".to_owned(),
                native_path.to_string_lossy().into_owned(),
            ]],
            1,
        );
        let valid = expected_rejection(case, ControlRuntime::Oracle, &reference_import)
            && expected_rejection(case, ControlRuntime::Native, &native_import)
            && reference_preserved
            && native_preserved;
        all_valid &= valid;
        case_evidence.push(json!({
            "case": case,
            "oracleRecord": reference_import,
            "nativeRecord": native_import,
            "referenceProtected": reference_preserved,
            "nativeProtected": native_preserved,
            "valid": valid,
        }));
        cleanup_pair(&mut reference, &mut native, case);
    }

    for kind in ["corrupt", "future"] {
        let (mut reference, reference_repo) =
            prepare(ControlRuntime::Oracle, "baseline-control", &oracle);
        let (mut native, native_repo) =
            prepare(ControlRuntime::Native, "baseline-control", &oracle);
        let malformed_bytes = if kind == "corrupt" {
            b"{broken registry".to_vec()
        } else {
            future_registry(&native.fixture)
        };
        let reference_original = fs::read(reference.fixture.registry_path())
            .expect("read oracle original registry for restore");
        let native_original =
            fs::read(native.fixture.registry_path()).expect("read native original registry");
        let reference_before = reference.fixture.snapshot_origin();
        let native_before = native.fixture.snapshot_origin();
        fs::write(reference.fixture.registry_path(), &malformed_bytes)
            .expect("inject owned oracle malformed registry");
        fs::write(native.fixture.registry_path(), &malformed_bytes)
            .expect("inject owned native malformed registry");
        let list_args = run_args(&["sidequest", "list"]);
        let reference_list = invoke(
            &reference.fixture,
            ControlRuntime::Oracle,
            "sidequest list",
            &list_args,
            &reference_repo.cwd,
            &oracle,
        );
        let native_list = invoke(
            &native.fixture,
            ControlRuntime::Native,
            "sidequest list",
            &list_args,
            &native_repo.cwd,
            &oracle,
        );
        let reference_after = reference.fixture.snapshot_origin();
        let native_after = native.fixture.snapshot_origin();
        emit_snapshot_delta(
            &format!("registry-{kind}-oracle"),
            &reference_before,
            &reference_after,
        );
        emit_snapshot_delta(
            &format!("registry-{kind}-native"),
            &native_before,
            &native_after,
        );
        let registry_unchanged = fs::read(reference.fixture.registry_path()).ok()
            == Some(malformed_bytes.clone())
            && fs::read(native.fixture.registry_path()).ok() == Some(malformed_bytes.clone());
        let mut protected_reference_after = reference_after.clone();
        protected_reference_after.registry = reference_before.registry.clone();
        let mut protected_native_after = native_after.clone();
        protected_native_after.registry = native_before.registry.clone();
        let reference_preserved = journal_snapshot_parts_equal_for_exit(
            &reference_before,
            &protected_reference_after,
            &[run_args(&["sidequest", "list"])],
            2,
        );
        let native_preserved = snapshot_parts_equal(&native_before, &protected_native_after);
        let nonregistry_unchanged = reference_preserved && native_preserved;
        let case = format!("registry-{kind}");
        let valid = expected_rejection(&case, ControlRuntime::Oracle, &reference_list)
            && expected_rejection(&case, ControlRuntime::Native, &native_list)
            && registry_unchanged
            && nonregistry_unchanged;
        all_valid &= valid;
        case_evidence.push(json!({
            "case": format!("registry-{kind}"),
            "oracleRecord": reference_list,
            "nativeRecord": native_list,
            "injectedBytesPreserved": registry_unchanged,
            "nonRegistryStatePreserved": nonregistry_unchanged,
            "valid": valid,
        }));
        fs::write(reference.fixture.registry_path(), reference_original)
            .expect("restore oracle registry");
        fs::write(native.fixture.registry_path(), native_original)
            .expect("restore native registry");
        let reference_restored = reference.fixture.snapshot_origin();
        let native_restored = native.fixture.snapshot_origin();
        all_valid &= reference_restored.registry == reference_before.registry;
        all_valid &= native_restored.registry == native_before.registry;
        all_valid &= journal_snapshot_parts_equal_for_exit(
            &reference_before,
            &reference_restored,
            &[run_args(&["sidequest", "list"])],
            2,
        );
        all_valid &= snapshot_parts_equal(&native_before, &native_restored);
        cleanup_pair(&mut reference, &mut native, kind);
    }

    evidence("malformed-boundaries", json!(case_evidence));
    assert!(
        all_valid,
        "G5_SAFETY_GUARD: malformed public recovery inputs did not preserve typed refusal and owned state"
    );
}

fn expected_rejection(case: &str, runtime: ControlRuntime, record: &CommandRecord) -> bool {
    let internal = matches!(runtime, ControlRuntime::Oracle)
        && matches!(
            case,
            "missing-input" | "registry-corrupt" | "registry-future"
        );
    let value = serde_json::from_str::<Value>(&record.stdout).ok();
    let message = if internal {
        if record.exit_code != Some(2)
            || !record.stdout.is_empty()
            || !record.stderr.starts_with("soda: internal error: ")
        {
            return false;
        }
        record.stderr.as_str()
    } else {
        let command = if case.starts_with("registry-") {
            "sidequest"
        } else {
            "recovery"
        };
        if record.exit_code != Some(1)
            || value.as_ref().is_none_or(|value| {
                value["ok"] != false || value["command"] != command || value["schemaVersion"] != 2
            })
        {
            return false;
        }
        let Some(message) = value.as_ref().and_then(|value| value["error"].as_str()) else {
            return false;
        };
        message
    };
    let marker = match (case, runtime) {
        ("missing-input", ControlRuntime::Oracle) => "ENOENT",
        ("missing-input", ControlRuntime::Native) => "does not exist",
        ("non-zip", _) => "cannot open",
        ("zip-without-manifest", _) => "missing manifest.json",
        ("unsafe-member", ControlRuntime::Oracle) => "invalid relative path: workspace/../member",
        ("unsafe-member", ControlRuntime::Native) => "unsafe state archive path",
        ("registry-corrupt", _) => "is corrupt",
        ("registry-future", _) => "this soda speaks version 2",
        _ => return false,
    };
    !record.success && message.contains(marker)
}

fn future_registry(fixture: &DisposableFixture) -> Vec<u8> {
    let bytes = fs::read(fixture.registry_path()).expect("read valid registry for future version");
    let mut value: Value = serde_json::from_slice(&bytes).expect("parse valid registry");
    let object = value
        .as_object_mut()
        .expect("registry has JSON object root");
    assert!(
        object.contains_key("version"),
        "G5_SETUP_LIST: registry lacks explicit version field"
    );
    object.insert("version".to_owned(), json!(u64::MAX));
    serde_json::to_vec(&value).expect("serialize future registry")
}

fn write_zip(path: &Path, members: &[(&str, &[u8])]) {
    let file = File::create(path).expect("create owned ZIP fixture");
    let mut writer = ZipWriter::new(file);
    for (name, bytes) in members {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("start owned ZIP member");
        writer.write_all(bytes).expect("write owned ZIP member");
    }
    writer.finish().expect("finish owned ZIP fixture");
}

fn append_unsafe_member(source: &Path, destination: &Path) {
    let source_file = File::open(source).expect("open validated source ZIP");
    let mut archive = ZipArchive::new(source_file).expect("read validated source ZIP");
    let output = File::create(destination).expect("create owned unsafe ZIP copy");
    let mut writer = ZipWriter::new(output);
    for index in 0..archive.len() {
        let mut member = archive.by_index(index).expect("read source ZIP member");
        if member.is_dir() {
            continue;
        }
        let name = member.name().to_owned();
        let mut bytes = Vec::new();
        member
            .read_to_end(&mut bytes)
            .expect("read source ZIP member bytes");
        writer
            .start_file(name, SimpleFileOptions::default())
            .expect("copy source ZIP member");
        writer
            .write_all(&bytes)
            .expect("write copied source ZIP member");
    }
    writer
        .start_file("workspace/../member", SimpleFileOptions::default())
        .expect("add owned unsafe ZIP member");
    writer
        .write_all(b"unsafe")
        .expect("write owned unsafe ZIP member");
    writer.finish().expect("finish owned unsafe ZIP copy");
}

// Tests need snapshot registry bytes as opaque state as well as parsed JSON.
trait SnapshotRegistryValue {
    fn registry_value(&self) -> Value;
}

impl SnapshotRegistryValue for behavior_parity::OriginSnapshot {
    fn registry_value(&self) -> Value {
        self.registry
            .bytes()
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or(Value::Null)
    }
}
