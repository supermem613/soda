#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, DisposableFixture, FileState,
    OriginSnapshot, ReferenceState, VerifiedOracle,
};
use git2::{Oid, Repository, Signature, Time};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const OLD_CANONICAL: &[u8] = b"old \xc3\xa9\n";
const NEW_CANONICAL: &[u8] = b"new \xc3\xa9\n";
const OLD_FILTER_WORK: &[u8] = b"WORK:old \xc3\xa9\n";
const NEW_FILTER_WORK: &[u8] = b"WORK:new \xc3\xa9\n";
const OLD_UTF16LE_CRLF_WORK: &[u8] = b"o\0l\0d\0 \0\xe9\0\r\0\n\0";
const NEW_UTF16LE_CRLF_WORK: &[u8] = b"n\0e\0w\0 \0\xe9\0\r\0\n\0";
const FILTER_ATTRIBUTES: &[u8] = b"tracked.txt filter=owned\n";
const ENCODING_ATTRIBUTES: &[u8] = b"tracked.txt text eol=crlf working-tree-encoding=UTF-16LE\n";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum FilterForm {
    RequiredOneshot,
    RequiredProcessV2,
    Utf16leCrlf,
}

impl FilterForm {
    fn label(self) -> &'static str {
        match self {
            Self::RequiredOneshot => "required-oneshot",
            Self::RequiredProcessV2 => "required-process-v2",
            Self::Utf16leCrlf => "utf16le-crlf",
        }
    }

    fn attributes(self) -> &'static [u8] {
        match self {
            Self::RequiredOneshot | Self::RequiredProcessV2 => FILTER_ATTRIBUTES,
            Self::Utf16leCrlf => ENCODING_ATTRIBUTES,
        }
    }

    fn initial_work(self) -> &'static [u8] {
        match self {
            Self::RequiredOneshot | Self::RequiredProcessV2 => OLD_FILTER_WORK,
            Self::Utf16leCrlf => OLD_UTF16LE_CRLF_WORK,
        }
    }

    fn edited_work(self) -> &'static [u8] {
        match self {
            Self::RequiredOneshot | Self::RequiredProcessV2 => NEW_FILTER_WORK,
            Self::Utf16leCrlf => NEW_UTF16LE_CRLF_WORK,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Scenario {
    Status,
    Submit,
    Revert,
}

impl Scenario {
    fn label(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Submit => "submit",
            Self::Revert => "revert",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Submit => "submit",
            Self::Revert => "revert",
        }
    }

    fn args(self) -> Vec<String> {
        match self {
            Self::Status => vec!["status".to_owned(), "-s".to_owned()],
            Self::Submit => vec![
                "submit".to_owned(),
                "-d".to_owned(),
                "owned filter consumer".to_owned(),
            ],
            Self::Revert => vec!["revert".to_owned(), "-a".to_owned()],
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct LogicalIndexEntry {
    path: String,
    mode: u32,
    oid: String,
    stage: u16,
}

#[derive(Clone, Debug, Serialize)]
struct RepositoryObservation {
    head_oid: String,
    head_parents: Vec<String>,
    head: ReferenceState,
    refs: BTreeMap<String, Option<String>>,
    tracked_blob_oid: String,
    tracked_blob_hex: String,
    attributes_blob_oid: String,
    attributes_blob_hex: String,
    index: Vec<LogicalIndexEntry>,
}

struct SeededFixture {
    old_blob: Oid,
    new_blob: Oid,
    attributes_blob: Oid,
    head_oid: Oid,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn portable_canonical(path: &Path) -> Result<PathBuf, String> {
    let canonical = fs::canonicalize(path)
        .map_err(|error| format!("canonicalize {}: {error}", path.display()))?;
    #[cfg(windows)]
    let canonical = {
        let text = canonical
            .to_str()
            .ok_or_else(|| format!("non-UTF-8 canonical path: {}", canonical.display()))?;
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else if let Some(local) = text.strip_prefix(r"\\?\") {
            PathBuf::from(local)
        } else {
            canonical
        }
    };
    let canonical_again = fs::canonicalize(&canonical)
        .map_err(|error| format!("recheck canonical {}: {error}", canonical.display()))?;
    let source_again = fs::canonicalize(path)
        .map_err(|error| format!("recheck source {}: {error}", path.display()))?;
    if canonical_again != source_again {
        return Err(format!(
            "portable path is not physically canonical: {}",
            canonical.display()
        ));
    }
    Ok(canonical)
}

fn helper_path() -> Result<PathBuf, String> {
    portable_canonical(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs"),
    )
}

fn fixture_environment(fixture: &DisposableFixture) -> Result<BTreeMap<String, String>, String> {
    let home = portable_canonical(&fixture.home)?;
    let config = portable_canonical(&fixture.home.join("empty.gitconfig"))?;
    let mut environment = BTreeMap::from([
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        (
            "USERPROFILE".to_owned(),
            home.to_string_lossy().into_owned(),
        ),
        (
            "LOCALAPPDATA".to_owned(),
            home.to_string_lossy().into_owned(),
        ),
        (
            "GIT_CONFIG_GLOBAL".to_owned(),
            config.to_string_lossy().into_owned(),
        ),
        (
            "GIT_CONFIG_SYSTEM".to_owned(),
            config.to_string_lossy().into_owned(),
        ),
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
        ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
    ]);
    for variable in [
        "NODE_OPTIONS",
        "NODE_PATH",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        environment.insert(variable.to_owned(), "<removed>".to_owned());
    }
    Ok(environment)
}

fn apply_environment(command: &mut Command, environment: &BTreeMap<String, String>) {
    for (name, value) in environment {
        if value == "<removed>" {
            command.env_remove(name);
        } else {
            command.env(name, value);
        }
    }
}

fn output_record(
    runtime: &'static str,
    label: &'static str,
    executable: &Path,
    args: Vec<String>,
    cwd: &Path,
    environment: &BTreeMap<String, String>,
    output: Output,
) -> CommandRecord {
    CommandRecord {
        runtime,
        command: label,
        executable: executable.to_string_lossy().into_owned(),
        args,
        cwd: cwd.to_string_lossy().into_owned(),
        environment_overrides: environment.clone(),
        exit_code: output.status.code(),
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn resolve_node(
    fixture: &DisposableFixture,
    environment: &BTreeMap<String, String>,
) -> Result<(PathBuf, CommandRecord), String> {
    let mut command = Command::new("node");
    command
        .args(["-p", "process.execPath"])
        .current_dir(&fixture.cwd);
    apply_environment(&mut command, environment);
    let output = command
        .output()
        .map_err(|error| format!("invoke owned node executable resolution: {error}"))?;
    let record = output_record(
        "test-owned",
        "node -p process.execPath",
        Path::new("node"),
        vec!["-p".to_owned(), "process.execPath".to_owned()],
        &fixture.cwd,
        environment,
        output,
    );
    if !record.success || record.exit_code != Some(0) {
        return Err(format!("node executable resolution failed: {record:?}"));
    }
    let executable = portable_canonical(Path::new(record.stdout.trim()))?;
    Ok((executable, record))
}

fn run_cli(
    fixture: &DisposableFixture,
    runtime: behavior_parity::ControlRuntime,
    oracle: &VerifiedOracle,
    node: &Path,
    label: &'static str,
    public_args: &[String],
    environment: &BTreeMap<String, String>,
) -> Result<CommandRecord, String> {
    let (runtime_name, executable, args) = match runtime {
        behavior_parity::ControlRuntime::Native => (
            "native",
            portable_canonical(Path::new(env!("CARGO_BIN_EXE_sd")))?,
            public_args.to_vec(),
        ),
        behavior_parity::ControlRuntime::Oracle => {
            let mut args = vec![portable_canonical(&oracle.entrypoint)?
                .to_string_lossy()
                .into_owned()];
            args.extend(public_args.iter().cloned());
            ("oracle", node.to_path_buf(), args)
        }
    };
    let mut command = Command::new(&executable);
    command.args(&args).current_dir(&fixture.cwd);
    apply_environment(&mut command, environment);
    let output = command
        .output()
        .map_err(|error| format!("invoke owned {runtime_name} {label}: {error}"))?;
    Ok(output_record(
        runtime_name,
        label,
        &executable,
        args,
        &fixture.cwd,
        environment,
        output,
    ))
}

fn quoted_path(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "/"))
}

fn configure_filter(
    repository: &Repository,
    form: FilterForm,
    node: &Path,
    helper: &Path,
) -> Result<(), String> {
    let mut config = repository
        .config()
        .map_err(|error| format!("open owned repository config: {error}"))?;
    config
        .set_bool("core.autocrlf", false)
        .map_err(|error| format!("disable owned core.autocrlf: {error}"))?;
    match form {
        FilterForm::RequiredOneshot => {
            config
                .set_bool("filter.owned.required", true)
                .map_err(|error| format!("set required one-shot filter: {error}"))?;
            for direction in ["clean", "smudge"] {
                let command = format!("{} {} {direction}", quoted_path(node), quoted_path(helper));
                config
                    .set_str(&format!("filter.owned.{direction}"), &command)
                    .map_err(|error| format!("configure one-shot {direction}: {error}"))?;
            }
        }
        FilterForm::RequiredProcessV2 => {
            config
                .set_bool("filter.owned.required", true)
                .map_err(|error| format!("set required process filter: {error}"))?;
            config
                .set_str("filter.owned.clean", "")
                .map_err(|error| format!("set empty process clean key: {error}"))?;
            config
                .set_str("filter.owned.smudge", "")
                .map_err(|error| format!("set empty process smudge key: {error}"))?;
            let command = format!("{} {} process", quoted_path(node), quoted_path(helper));
            config
                .set_str("filter.owned.process", &command)
                .map_err(|error| format!("configure process-v2 filter: {error}"))?;
        }
        FilterForm::Utf16leCrlf => {}
    }
    Ok(())
}

fn seed_fixture(
    fixture: &DisposableFixture,
    form: FilterForm,
    node: &Path,
    helper: &Path,
) -> Result<SeededFixture, String> {
    let repository = Repository::open(&fixture.cwd)
        .map_err(|error| format!("open owned seed repository: {error}"))?;
    configure_filter(&repository, form, node, helper)?;
    let old_blob = repository
        .blob(OLD_CANONICAL)
        .map_err(|error| format!("write canonical old blob: {error}"))?;
    let new_blob = repository
        .blob(NEW_CANONICAL)
        .map_err(|error| format!("write canonical edited blob: {error}"))?;
    let attributes_blob = repository
        .blob(form.attributes())
        .map_err(|error| format!("write committed attributes blob: {error}"))?;
    let parent = repository
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|error| format!("read fixture seed parent: {error}"))?;
    let parent_tree = parent
        .tree()
        .map_err(|error| format!("read fixture seed tree: {error}"))?;
    let mut builder = repository
        .treebuilder(Some(&parent_tree))
        .map_err(|error| format!("create fixture seed tree: {error}"))?;
    builder
        .insert("tracked.txt", old_blob, 0o100644)
        .map_err(|error| format!("insert canonical tracked blob: {error}"))?;
    builder
        .insert(".gitattributes", attributes_blob, 0o100644)
        .map_err(|error| format!("insert committed attributes: {error}"))?;
    let tree_id = builder
        .write()
        .map_err(|error| format!("write fixture seed tree: {error}"))?;
    let tree = repository
        .find_tree(tree_id)
        .map_err(|error| format!("load fixture seed tree: {error}"))?;
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_030, 0),
    )
    .map_err(|error| format!("construct fixed fixture signature: {error}"))?;
    let head_oid = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "owned filter consumer seed",
            &tree,
            &[&parent],
        )
        .map_err(|error| format!("commit canonical fixture seed: {error}"))?;
    let mut index = repository
        .index()
        .map_err(|error| format!("open fixture seed index: {error}"))?;
    index
        .read_tree(&tree)
        .map_err(|error| format!("seed fixture index from tree: {error}"))?;
    index
        .write()
        .map_err(|error| format!("write fixture seed index: {error}"))?;
    drop(index);
    drop(tree);
    drop(builder);
    drop(parent_tree);
    drop(parent);
    drop(repository);
    fs::write(fixture.cwd.join(".gitattributes"), form.attributes())
        .map_err(|error| format!("write exact attributes worktree bytes: {error}"))?;
    fs::write(fixture.cwd.join("tracked.txt"), form.initial_work())
        .map_err(|error| format!("write exact initial worktree bytes: {error}"))?;
    Ok(SeededFixture {
        old_blob,
        new_blob,
        attributes_blob,
        head_oid,
    })
}

fn logical_index(repository: &Repository) -> Result<Vec<LogicalIndexEntry>, String> {
    let mut index = repository
        .index()
        .map_err(|error| format!("open fixture logical index: {error}"))?;
    index
        .read(true)
        .map_err(|error| format!("reload fixture logical index: {error}"))?;
    let mut entries = index
        .iter()
        .map(|entry| {
            let path = String::from_utf8(entry.path)
                .map_err(|error| format!("fixture index path is not UTF-8: {error}"))?;
            Ok(LogicalIndexEntry {
                path,
                mode: entry.mode,
                oid: entry.id.to_string(),
                stage: (entry.flags >> 12) & 0x3,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(entries)
}

fn observe_repository(root: &Path) -> Result<RepositoryObservation, String> {
    let repository = Repository::open(root)
        .map_err(|error| format!("open fixture repository state: {error}"))?;
    let head_symbolic_reference = repository
        .find_reference("HEAD")
        .map_err(|error| format!("read fixture HEAD reference: {error}"))?;
    let resolved_head = repository
        .head()
        .map_err(|error| format!("resolve fixture HEAD: {error}"))?;
    let head = ReferenceState {
        symbolic_target: head_symbolic_reference
            .symbolic_target()
            .ok()
            .flatten()
            .map(str::to_owned),
        target: resolved_head.target().map(|oid| oid.to_string()),
    };
    let head_oid = head
        .target
        .as_deref()
        .ok_or_else(|| "fixture HEAD has no direct target".to_owned())?;
    let commit = repository
        .find_commit(Oid::from_str(head_oid).map_err(|error| format!("parse HEAD oid: {error}"))?)
        .map_err(|error| format!("read fixture HEAD commit: {error}"))?;
    let head_parents = commit
        .parent_ids()
        .map(|oid| oid.to_string())
        .collect::<Vec<_>>();
    let tree = commit
        .tree()
        .map_err(|error| format!("read fixture HEAD tree: {error}"))?;
    let tracked_entry = tree
        .get_path(Path::new("tracked.txt"))
        .map_err(|error| format!("read tracked HEAD tree entry: {error}"))?;
    let tracked_blob = repository
        .find_blob(tracked_entry.id())
        .map_err(|error| format!("read tracked HEAD blob: {error}"))?;
    let attributes_entry = tree
        .get_path(Path::new(".gitattributes"))
        .map_err(|error| format!("read attributes HEAD tree entry: {error}"))?;
    let attributes_blob = repository
        .find_blob(attributes_entry.id())
        .map_err(|error| format!("read attributes HEAD blob: {error}"))?;
    let mut refs = BTreeMap::new();
    for reference in repository
        .references()
        .map_err(|error| format!("enumerate fixture references: {error}"))?
    {
        let reference = reference.map_err(|error| format!("read fixture reference: {error}"))?;
        if let Ok(name) = reference.name() {
            refs.insert(
                name.to_owned(),
                reference.target().map(|oid| oid.to_string()),
            );
        }
    }
    let index = logical_index(&repository)?;
    Ok(RepositoryObservation {
        head_oid: head_oid.to_owned(),
        head_parents,
        head,
        refs,
        tracked_blob_oid: tracked_entry.id().to_string(),
        tracked_blob_hex: hex(tracked_blob.content()),
        attributes_blob_oid: attributes_entry.id().to_string(),
        attributes_blob_hex: hex(attributes_blob.content()),
        index,
    })
}

fn repository_config(root: &Path) -> Result<Vec<u8>, String> {
    let repository = Repository::open(root)
        .map_err(|error| format!("open fixture config repository: {error}"))?;
    fs::read(repository.path().join("config"))
        .map_err(|error| format!("read fixture repository config: {error}"))
}

fn parse_cli(record: &CommandRecord, expected_command: &str) -> Result<Value, String> {
    let envelope: Value = serde_json::from_str(&record.stdout).map_err(|error| {
        format!(
            "invalid {} CLI JSON output: {error}; stdout={:?}",
            record.command, record.stdout
        )
    })?;
    if !envelope.is_object()
        || !envelope["ok"].is_boolean()
        || envelope["command"].as_str() != Some(expected_command)
        || envelope["schemaVersion"] != json!(2)
    {
        return Err(format!("invalid {} CLI schema: {envelope}", record.command));
    }
    if expected_command == "status" && !envelope["data"]["summary"]["clean"].is_boolean() {
        return Err(format!("invalid status summary CLI shape: {envelope}"));
    }
    Ok(envelope)
}

fn state_without_sd(snapshot: &OriginSnapshot) -> BTreeMap<String, FileState> {
    snapshot
        .worktree
        .iter()
        .filter(|(path, _)| !path.starts_with(".sd/"))
        .map(|(path, state)| (path.clone(), state.clone()))
        .collect()
}

fn state_without_paths(
    snapshot: &OriginSnapshot,
    excluded: &[&str],
) -> BTreeMap<String, FileState> {
    state_without_sd(snapshot)
        .into_iter()
        .filter(|(path, _)| !excluded.contains(&path.as_str()))
        .collect()
}

fn snapshot_file_bytes(snapshot: &OriginSnapshot, path: &str) -> Option<Vec<u8>> {
    snapshot
        .worktree
        .get(path)
        .and_then(FileState::bytes)
        .map(<[u8]>::to_vec)
}

fn seed_is_exact(
    snapshot: &OriginSnapshot,
    observation: &RepositoryObservation,
    seeded: &SeededFixture,
    form: FilterForm,
) -> bool {
    let tracked_index = observation
        .index
        .iter()
        .find(|entry| entry.path == "tracked.txt");
    let attributes_index = observation
        .index
        .iter()
        .find(|entry| entry.path == ".gitattributes");
    observation.head_oid == seeded.head_oid.to_string()
        && observation.tracked_blob_oid == seeded.old_blob.to_string()
        && observation.tracked_blob_hex == hex(OLD_CANONICAL)
        && observation.attributes_blob_oid == seeded.attributes_blob.to_string()
        && observation.attributes_blob_hex == hex(form.attributes())
        && observation.index.len() == 2
        && tracked_index.is_some_and(|entry| {
            entry.oid == seeded.old_blob.to_string() && entry.stage == 0 && entry.mode == 0o100644
        })
        && attributes_index.is_some_and(|entry| {
            entry.oid == seeded.attributes_blob.to_string()
                && entry.stage == 0
                && entry.mode == 0o100644
        })
        && snapshot_file_bytes(snapshot, "tracked.txt") == Some(form.initial_work().to_vec())
        && snapshot_file_bytes(snapshot, ".gitattributes") == Some(form.attributes().to_vec())
}

fn init_is_qualified(record: &CommandRecord) -> Result<(), String> {
    let envelope = parse_cli(record, "init")?;
    if !record.success || record.exit_code != Some(0) || envelope["ok"] != true {
        return Err(format!("owned fixture init failed: {record:?}"));
    }
    Ok(())
}

fn check_init_preserved(
    before: &OriginSnapshot,
    after: &OriginSnapshot,
    repository_before: &RepositoryObservation,
    repository_after: &RepositoryObservation,
) -> Result<(), String> {
    if before.head != after.head
        || before.refs != after.refs
        || repository_before.index != repository_after.index
        || state_without_sd(before) != state_without_sd(after)
        || before.profile != after.profile
        || before.registry != after.registry
    {
        return Err("owned fixture init changed protected seed state".to_owned());
    }
    Ok(())
}

fn index_with_blob(entries: &[LogicalIndexEntry], path: &str, oid: Oid) -> Vec<LogicalIndexEntry> {
    let mut expected = entries.to_vec();
    if let Some(entry) = expected.iter_mut().find(|entry| entry.path == path) {
        entry.oid = oid.to_string();
    }
    expected
}

fn metadata_preserved(
    before: &OriginSnapshot,
    after: &OriginSnapshot,
    config_before: &[u8],
    config_after: &[u8],
) -> bool {
    before.profile == after.profile
        && before.registry == after.registry
        && config_before == config_after
        && snapshot_file_bytes(before, ".gitattributes")
            == snapshot_file_bytes(after, ".gitattributes")
}

fn expected_refs_after_submit(
    before: &RepositoryObservation,
    new_head: &str,
) -> Option<BTreeMap<String, Option<String>>> {
    let branch = before.head.symbolic_target.as_ref()?;
    let mut refs = before.refs.clone();
    if !refs.contains_key(branch) {
        return None;
    }
    refs.insert(branch.clone(), Some(new_head.to_owned()));
    Some(refs)
}

fn consumer_observation(envelope: &Value, scenario: Scenario) -> Value {
    let clean = if scenario == Scenario::Status {
        envelope["data"]["summary"]["clean"].clone()
    } else {
        Value::Null
    };
    json!({
        "ok": envelope["ok"],
        "command": envelope["command"],
        "schemaVersion": envelope["schemaVersion"],
        "clean": clean,
    })
}

fn input_evidence(form: FilterForm) -> Value {
    json!({
        "attributesHex": hex(form.attributes()),
        "canonicalHex": hex(OLD_CANONICAL),
        "workHex": hex(form.initial_work()),
        "editedCanonicalHex": hex(NEW_CANONICAL),
        "editedWorkHex": hex(form.edited_work()),
    })
}

fn run_case(
    form: FilterForm,
    scenario: Scenario,
    runtime: behavior_parity::ControlRuntime,
    oracle: &VerifiedOracle,
    helper: &Path,
) -> Value {
    let runtime_name = match runtime {
        behavior_parity::ControlRuntime::Native => "native",
        behavior_parity::ControlRuntime::Oracle => "frozen",
    };
    let mut fixture = DisposableFixture::new(true);
    let mut node_resolution: Option<CommandRecord> = None;
    let mut init_record: Option<CommandRecord> = None;
    let mut consumer_record: Option<CommandRecord> = None;
    let run = (|| -> Result<Value, String> {
        let environment = fixture_environment(&fixture)?;
        let (node, resolution) = resolve_node(&fixture, &environment)?;
        node_resolution = Some(resolution);
        let seeded = seed_fixture(&fixture, form, &node, helper)?;

        let before_init = fixture.snapshot_origin();
        let repository_before_init = observe_repository(&fixture.cwd)?;
        if !seed_is_exact(&before_init, &repository_before_init, &seeded, form) {
            return Err("seeded tree, index, or exact work bytes did not qualify".to_owned());
        }
        let init = run_cli(
            &fixture,
            runtime,
            oracle,
            &node,
            "init",
            &["init".to_owned()],
            &environment,
        )?;
        init_record = Some(init.clone());
        init_is_qualified(&init)?;
        let after_init = fixture.snapshot_origin();
        let repository_after_init = observe_repository(&fixture.cwd)?;
        check_init_preserved(
            &before_init,
            &after_init,
            &repository_before_init,
            &repository_after_init,
        )?;

        if matches!(scenario, Scenario::Submit | Scenario::Revert) {
            fs::write(fixture.cwd.join("tracked.txt"), form.edited_work())
                .map_err(|error| format!("write exact owned edit: {error}"))?;
        }
        let before = fixture.snapshot_origin();
        let repository_before = observe_repository(&fixture.cwd)?;
        let config_before = repository_config(&fixture.cwd)?;
        let command = run_cli(
            &fixture,
            runtime,
            oracle,
            &node,
            scenario.command(),
            &scenario.args(),
            &environment,
        )?;
        consumer_record = Some(command.clone());
        let envelope = parse_cli(&command, scenario.command())?;
        let after = fixture.snapshot_origin();
        let repository_after = observe_repository(&fixture.cwd)?;
        let config_after = repository_config(&fixture.cwd)?;
        let metadata_ok = metadata_preserved(&before, &after, &config_before, &config_after);
        let protected = match scenario {
            Scenario::Status => {
                metadata_ok
                    && before.head == after.head
                    && before.refs == after.refs
                    && repository_before.index == repository_after.index
                    && state_without_sd(&before) == state_without_sd(&after)
            }
            Scenario::Submit => {
                metadata_ok
                    && state_without_paths(&before, &["tracked.txt"])
                        == state_without_paths(&after, &["tracked.txt"])
            }
            Scenario::Revert => {
                metadata_ok
                    && state_without_paths(&before, &["tracked.txt"])
                        == state_without_paths(&after, &["tracked.txt"])
            }
        };
        let command_ok = command.success && command.exit_code == Some(0) && envelope["ok"] == true;
        let expected_state = match scenario {
            Scenario::Status => {
                command_ok
                    && envelope["data"]["summary"]["clean"] == true
                    && before.head == after.head
                    && before.refs == after.refs
                    && repository_before.index == repository_after.index
                    && repository_after.tracked_blob_oid == seeded.old_blob.to_string()
                    && repository_after.tracked_blob_hex == hex(OLD_CANONICAL)
                    && state_without_sd(&before) == state_without_sd(&after)
                    && metadata_ok
            }
            Scenario::Submit => {
                let expected_refs =
                    expected_refs_after_submit(&repository_before, &repository_after.head_oid);
                let expected_index =
                    index_with_blob(&repository_before.index, "tracked.txt", seeded.new_blob);
                let expected_user_files = state_without_paths(&before, &["tracked.txt"])
                    == state_without_paths(&after, &["tracked.txt"]);
                command_ok
                    && repository_after.head_oid != repository_before.head_oid
                    && repository_after.head_parents == vec![repository_before.head_oid.clone()]
                    && repository_after.tracked_blob_oid == seeded.new_blob.to_string()
                    && repository_after.tracked_blob_hex == hex(NEW_CANONICAL)
                    && repository_after.index == expected_index
                    && repository_after.head.symbolic_target
                        == repository_before.head.symbolic_target
                    && expected_refs.as_ref() == Some(&repository_after.refs)
                    && snapshot_file_bytes(&after, "tracked.txt")
                        == Some(form.edited_work().to_vec())
                    && expected_user_files
                    && metadata_ok
            }
            Scenario::Revert => {
                command_ok
                    && repository_after.head_oid == repository_before.head_oid
                    && repository_after.head_parents == repository_before.head_parents
                    && repository_after.refs == repository_before.refs
                    && repository_after.index == repository_before.index
                    && repository_after.tracked_blob_oid == seeded.old_blob.to_string()
                    && repository_after.tracked_blob_hex == hex(OLD_CANONICAL)
                    && state_without_sd(&after) == state_without_sd(&after_init)
                    && snapshot_file_bytes(&after, "tracked.txt")
                        == Some(form.initial_work().to_vec())
                    && metadata_ok
            }
        };
        let qualified = match runtime {
            behavior_parity::ControlRuntime::Native => true,
            behavior_parity::ControlRuntime::Oracle => expected_state && protected,
        };
        let consumer = consumer_observation(&envelope, scenario);
        let row = json!({
            "form": form.label(),
            "scenario": scenario.label(),
            "runtime": runtime_name,
            "input": input_evidence(form),
            "commands": {
                "nodeResolution": node_resolution,
                "init": init_record,
                "consumer": consumer_record,
            },
            "before": {
                "origin": before,
                "repository": repository_before,
                "configBytes": config_before.len(),
                "configSha256": behavior_parity::sha256(&config_before),
            },
            "after": {
                "origin": after,
                "repository": repository_after,
                "configBytes": config_after.len(),
                "configSha256": behavior_parity::sha256(&config_after),
            },
            "expected": {
                "seededHead": seeded.head_oid.to_string(),
                "oldBlobOid": seeded.old_blob.to_string(),
                "newBlobOid": seeded.new_blob.to_string(),
                "oldCanonicalHex": hex(OLD_CANONICAL),
                "newCanonicalHex": hex(NEW_CANONICAL),
                "initialWorkHex": hex(form.initial_work()),
                "editedWorkHex": hex(form.edited_work()),
            },
            "consumerObservation": consumer,
            "qualified": qualified,
            "protected": protected,
            "expectedState": expected_state,
            "initPreserved": true,
        });
        let mut row = row;
        if matches!(runtime, behavior_parity::ControlRuntime::Oracle)
            && (!expected_state || !protected)
        {
            row["setupError"] = json!(format!(
                "frozen consumer row did not qualify: form={} scenario={} state={} protected={}",
                form.label(),
                scenario.label(),
                expected_state,
                protected
            ));
        }
        Ok(row)
    })();
    let cleanup = fixture.cleanup();
    let mut row = match run {
        Ok(row) => row,
        Err(error) => json!({
            "form": form.label(),
            "scenario": scenario.label(),
            "runtime": runtime_name,
            "input": input_evidence(form),
            "commands": {
                "nodeResolution": node_resolution,
                "init": init_record,
                "consumer": consumer_record,
            },
            "qualified": false,
            "protected": false,
            "expectedState": false,
            "setupError": error,
        }),
    };
    row["cleanup"] = json!({
        "explicit": true,
        "success": cleanup.is_ok(),
        "error": cleanup.as_ref().err(),
    });
    println!("FILTER_CONSUMER_ROW={row}");
    row
}

fn expected_frozen_rows(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .filter(|row| row["runtime"] == "frozen")
        .map(|row| {
            json!({
                "form": row["form"],
                "scenario": row["scenario"],
                "qualified": row["qualified"],
                "expectedState": row["expectedState"],
                "protected": row["protected"],
            })
        })
        .collect()
}

fn setup_errors(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .filter_map(|row| {
            row.get("setupError").map(|error| {
                json!({
                    "form": row["form"],
                    "scenario": row["scenario"],
                    "runtime": row["runtime"],
                    "error": error,
                })
            })
        })
        .collect()
}

fn protection_errors(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .filter(|row| row["protected"] == false)
        .map(|row| {
            json!({
                "form": row["form"],
                "scenario": row["scenario"],
                "runtime": row["runtime"],
                "before": row["before"],
                "after": row["after"],
            })
        })
        .collect()
}

fn cleanup_errors(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .filter(|row| row["cleanup"]["explicit"] != true || row["cleanup"]["success"] != true)
        .map(|row| {
            json!({
                "form": row["form"],
                "scenario": row["scenario"],
                "runtime": row["runtime"],
                "cleanup": row["cleanup"],
            })
        })
        .collect()
}

fn mismatches(rows: &[Value]) -> Vec<Value> {
    let frozen = rows
        .iter()
        .filter(|row| row["runtime"] == "frozen")
        .map(|row| {
            (
                (
                    row["form"].as_str().unwrap_or_default().to_owned(),
                    row["scenario"].as_str().unwrap_or_default().to_owned(),
                ),
                row,
            )
        })
        .collect::<BTreeMap<_, _>>();
    rows.iter()
        .filter(|row| row["runtime"] == "native")
        .filter_map(|native| {
            let key = (
                native["form"].as_str()?.to_owned(),
                native["scenario"].as_str()?.to_owned(),
            );
            let reference = frozen.get(&key)?;
            let parity_differs = native["consumerObservation"] != reference["consumerObservation"];
            if native["expectedState"] == true && !parity_differs {
                return None;
            }
            Some(json!({
                "form": key.0,
                "scenario": key.1,
                "expected": {
                    "frozenConsumer": reference["consumerObservation"],
                    "frozenState": reference["expectedState"],
                },
                "actual": {
                    "nativeConsumer": native["consumerObservation"],
                    "nativeState": native["expectedState"],
                    "nativeBlobsIndex": native["after"]["repository"],
                },
                "parityDiffers": parity_differs,
            }))
        })
        .collect()
}

#[test]
fn filter_consumers_match_frozen_forms() {
    let oracle = verify_frozen_oracle().unwrap_or_else(|error| {
        panic!("G7_CONSUMER_SETUP: frozen oracle verification before test failed: {error}")
    });
    let oracle_before = pinned_oracle_evidence(&oracle);
    let helper = helper_path().unwrap_or_else(|error| {
        panic!("G7_CONSUMER_SETUP: immutable filter helper path failed: {error}")
    });
    let forms = [
        FilterForm::RequiredOneshot,
        FilterForm::RequiredProcessV2,
        FilterForm::Utf16leCrlf,
    ];
    let scenarios = [Scenario::Status, Scenario::Submit, Scenario::Revert];
    let runtimes = [
        behavior_parity::ControlRuntime::Oracle,
        behavior_parity::ControlRuntime::Native,
    ];
    let mut rows = Vec::with_capacity(18);
    for form in forms {
        for scenario in scenarios {
            for runtime in runtimes {
                rows.push(run_case(form, scenario, runtime, &oracle, &helper));
            }
        }
    }
    let oracle_after_result = verify_frozen_oracle();
    let oracle_after = match &oracle_after_result {
        Ok(verified) => pinned_oracle_evidence(verified),
        Err(error) => json!({"error": error.to_string()}),
    };
    let mut setup_errors = setup_errors(&rows);
    if let Err(error) = &oracle_after_result {
        setup_errors.push(json!({"oracleAfterError": error.to_string()}));
    }
    if oracle_before != oracle_after {
        setup_errors.push(json!({
            "oracleBefore": oracle_before,
            "oracleAfter": oracle_after,
            "error": "frozen oracle evidence changed during test",
        }));
    }
    let protections = protection_errors(&rows);
    let cleanup_failures = cleanup_errors(&rows);
    let frozen_rows = rows.iter().filter(|row| row["runtime"] == "frozen").count();
    let native_rows = rows.iter().filter(|row| row["runtime"] == "native").count();
    let cleanups = rows
        .iter()
        .map(|row| {
            json!({
                "form": row["form"],
                "scenario": row["scenario"],
                "runtime": row["runtime"],
                "explicit": row["cleanup"]["explicit"],
                "success": row["cleanup"]["success"],
                "error": row["cleanup"]["error"],
            })
        })
        .collect::<Vec<_>>();
    let mismatches = mismatches(&rows);
    println!(
        "G7_CONSUMER_FORMS_EVIDENCE={}",
        json!({
            "frozenRows": frozen_rows,
            "nativeRows": native_rows,
            "ownedFixtures": rows.len(),
            "frozenQualificationFlags": expected_frozen_rows(&rows),
            "explicitCleanups": cleanups,
            "setupErrors": setup_errors,
            "protectionErrors": protections,
            "cleanupErrors": cleanup_failures,
            "oracleBefore": oracle_before,
            "oracleAfter": oracle_after,
            "mismatches": mismatches,
        })
    );
    assert!(
        frozen_rows == 9
            && native_rows == 9
            && rows.len() == 18
            && setup_errors.is_empty()
            && protections.is_empty()
            && cleanup_failures.is_empty()
            && oracle_before == oracle_after,
        "G7_CONSUMER_SETUP: qualification/control failure: frozen={frozen_rows}, native={native_rows}, owned={}, setup={setup_errors:?}, protections={protections:?}, cleanups={cleanup_failures:?}, oracleBefore={oracle_before}, oracleAfter={oracle_after}",
        rows.len()
    );
    assert!(
        mismatches.is_empty(),
        "G7_CONSUMER_FORMS: native status/submit/revert consumers differ from frozen forms: {mismatches:?}"
    );
}
