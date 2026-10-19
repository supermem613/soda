#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, sha256, verify_frozen_oracle, CommandRecord, DisposableFixture,
    VerifiedOracle,
};
use git2::{Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::git_engine::GitRepository;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const FROZEN_MODULE: &str = r"C:\Users\marcusm\repos\soda-rs\rust\tests\fixtures\typescript-oracle\ab5b5bff3dd7531804f720e3f0cbf579a425d67d\dist\bundle\chunk-EV4QPXXP.js";
const FILTER_PATH: &str = "filter contract 'é.txt";
const MAX_PACKET_DATA: usize = 65_516;

#[derive(Clone)]
enum OneShotKind {
    Transform,
    Identity,
    Failure(&'static str),
}

#[derive(Clone)]
enum Driver {
    OneShot(OneShotKind),
    None,
    Process {
        mode: &'static str,
        failing_oneshot_precedence: bool,
    },
}

#[derive(Clone)]
struct Case {
    name: &'static str,
    required: bool,
    attributes: String,
    canonical: Vec<u8>,
    worktree: Vec<u8>,
    driver: Driver,
}

struct Seeded {
    blob: Oid,
    config_path: PathBuf,
    config_before: Vec<u8>,
}

struct RuntimeOutput {
    forms: Value,
    commands: Value,
    receipts: Value,
    input: Value,
}

struct NodeRuntime {
    executable: PathBuf,
    record: CommandRecord,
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
            .join("filter_contract_probe.mjs"),
    )
}

fn receipt_path(fixture: &DisposableFixture) -> Result<PathBuf, String> {
    let parent = fixture
        .cwd
        .parent()
        .ok_or_else(|| "owned repository has no fixture parent".to_owned())?;
    Ok(parent.join("filter-contract-receipt.jsonl"))
}

fn input_path(fixture: &DisposableFixture) -> Result<PathBuf, String> {
    let parent = fixture
        .cwd
        .parent()
        .ok_or_else(|| "owned repository has no fixture parent".to_owned())?;
    Ok(parent.join("filter-contract-input.bin"))
}

fn fixture_environment(
    fixture: &DisposableFixture,
    receipt: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let home = portable_canonical(&fixture.home)?;
    let config = portable_canonical(&fixture.home.join("empty.gitconfig"))?;
    let environment = BTreeMap::from([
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
        (
            "FILTER_CONTRACT_RECEIPT".to_owned(),
            receipt.to_string_lossy().into_owned(),
        ),
        ("NODE_OPTIONS".to_owned(), "<removed>".to_owned()),
        ("NODE_PATH".to_owned(), "<removed>".to_owned()),
        ("GIT_DIR".to_owned(), "<removed>".to_owned()),
        ("GIT_WORK_TREE".to_owned(), "<removed>".to_owned()),
        ("GIT_INDEX_FILE".to_owned(), "<removed>".to_owned()),
        ("GIT_COMMON_DIR".to_owned(), "<removed>".to_owned()),
    ]);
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

struct EnvironmentGuard {
    previous: Vec<(&'static str, Option<OsString>)>,
}

impl EnvironmentGuard {
    fn install(environment: &BTreeMap<String, String>) -> Self {
        let names = [
            "HOME",
            "USERPROFILE",
            "LOCALAPPDATA",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_SYSTEM",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_TERMINAL_PROMPT",
            "FILTER_CONTRACT_RECEIPT",
            "NODE_OPTIONS",
            "NODE_PATH",
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
        ];
        let previous = names
            .into_iter()
            .map(|name| (name, std::env::var_os(name)))
            .collect::<Vec<_>>();
        for (name, value) in environment {
            if value == "<removed>" {
                std::env::remove_var(name);
            } else {
                std::env::set_var(name, value);
            }
        }
        Self { previous }
    }
}

impl Drop for EnvironmentGuard {
    fn drop(&mut self) {
        for (name, value) in &self.previous {
            if let Some(value) = value {
                std::env::set_var(name, value);
            } else {
                std::env::remove_var(name);
            }
        }
    }
}

fn resolve_node(
    fixture: &DisposableFixture,
    environment: &BTreeMap<String, String>,
) -> Result<NodeRuntime, String> {
    let cwd = portable_canonical(&fixture.cwd)?;
    let mut command = Command::new("node");
    command.args(["-p", "process.execPath"]).current_dir(&cwd);
    apply_environment(&mut command, environment);
    let output = command
        .output()
        .map_err(|error| format!("isolated node -p process.execPath: {error}"))?;
    let stdout = String::from_utf8(output.stdout.clone())
        .map_err(|error| format!("node execPath output is not UTF-8: {error}"))?;
    let stderr = String::from_utf8(output.stderr.clone())
        .map_err(|error| format!("node execPath stderr is not UTF-8: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "isolated node resolution failed: code={:?}, stdout={stdout:?}, stderr={stderr:?}",
            output.status.code()
        ));
    }
    let executable = portable_canonical(Path::new(stdout.trim()))?;
    Ok(NodeRuntime {
        executable: executable.clone(),
        record: CommandRecord {
            runtime: "test-owned",
            command: "node -p process.execPath",
            executable: "node".to_owned(),
            args: vec!["-p".to_owned(), "process.execPath".to_owned()],
            cwd: cwd.to_string_lossy().into_owned(),
            environment_overrides: environment.clone(),
            exit_code: output.status.code(),
            success: output.status.success(),
            stdout,
            stderr,
        },
    })
}

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "/"))
}

fn filter_command(node: &Path, helper: &Path, arguments: &[&str], pathname: bool) -> String {
    let mut command = format!("{} {}", quoted(node), quoted(helper));
    for argument in arguments {
        command.push(' ');
        command.push_str(argument);
    }
    if pathname {
        command.push_str(" %f");
    }
    command
}

fn configure_filters(
    repository: &Repository,
    case: &Case,
    node: &Path,
    helper: &Path,
) -> Result<(), String> {
    let mut config = repository
        .config()
        .map_err(|error| format!("open fixture config: {error}"))?;
    config
        .set_bool("core.autocrlf", false)
        .map_err(|error| format!("disable autocrlf: {error}"))?;
    config
        .set_bool("filter.owned.required", case.required)
        .map_err(|error| format!("set required-filter policy: {error}"))?;
    match &case.driver {
        Driver::OneShot(OneShotKind::Transform) => {
            for direction in ["clean", "smudge"] {
                let command = filter_command(
                    node,
                    helper,
                    &["oneshot", "transform", case.name, direction],
                    true,
                );
                config
                    .set_str(&format!("filter.owned.{direction}"), &command)
                    .map_err(|error| format!("configure one-shot {direction}: {error}"))?;
            }
        }
        Driver::OneShot(OneShotKind::Identity) => {
            for direction in ["clean", "smudge"] {
                let command = filter_command(
                    node,
                    helper,
                    &["oneshot", "identity", case.name, direction],
                    true,
                );
                config
                    .set_str(&format!("filter.owned.{direction}"), &command)
                    .map_err(|error| format!("configure identity {direction}: {error}"))?;
            }
        }
        Driver::OneShot(OneShotKind::Failure(tag)) => {
            for direction in ["clean", "smudge"] {
                let command = filter_command(node, helper, &["oneshot-fail", tag, direction], true);
                config
                    .set_str(&format!("filter.owned.{direction}"), &command)
                    .map_err(|error| format!("configure failing one-shot {direction}: {error}"))?;
            }
        }
        Driver::None => {}
        Driver::Process {
            mode,
            failing_oneshot_precedence,
        } => {
            let command = filter_command(node, helper, &["process", mode], false);
            config
                .set_str("filter.owned.process", &command)
                .map_err(|error| format!("configure process filter: {error}"))?;
            if *failing_oneshot_precedence {
                for direction in ["clean", "smudge"] {
                    let tag = if direction == "clean" {
                        "precedence-clean"
                    } else {
                        "precedence-smudge"
                    };
                    let command =
                        filter_command(node, helper, &["oneshot-fail", tag, direction], true);
                    config
                        .set_str(&format!("filter.owned.{direction}"), &command)
                        .map_err(|error| {
                            format!("configure precedence one-shot {direction}: {error}")
                        })?;
                }
            }
        }
    }
    Ok(())
}

fn seed_fixture(
    fixture: &DisposableFixture,
    case: &Case,
    node: &Path,
    helper: &Path,
) -> Result<Seeded, String> {
    let repository =
        Repository::open(&fixture.cwd).map_err(|error| format!("open seeded fixture: {error}"))?;
    let blob = repository
        .blob(&case.canonical)
        .map_err(|error| format!("write canonical blob: {error}"))?;
    let attributes = repository
        .blob(case.attributes.as_bytes())
        .map_err(|error| format!("write attributes blob: {error}"))?;
    let parent = repository
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|error| format!("read fixture parent commit: {error}"))?;
    let parent_tree = parent
        .tree()
        .map_err(|error| format!("read fixture parent tree: {error}"))?;
    let mut builder = repository
        .treebuilder(Some(&parent_tree))
        .map_err(|error| format!("create fixture tree: {error}"))?;
    builder
        .insert(FILTER_PATH, blob, 0o100644)
        .map_err(|error| format!("insert canonical fixture blob: {error}"))?;
    builder
        .insert(".gitattributes", attributes, 0o100644)
        .map_err(|error| format!("insert fixture attributes: {error}"))?;
    let tree_id = builder
        .write()
        .map_err(|error| format!("write fixture tree: {error}"))?;
    let tree = repository
        .find_tree(tree_id)
        .map_err(|error| format!("load fixture tree: {error}"))?;
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_010, 0),
    )
    .map_err(|error| format!("create fixture signature: {error}"))?;
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "owned filter-driver contract",
            &tree,
            &[&parent],
        )
        .map_err(|error| format!("commit fixture seed: {error}"))?;
    let mut index = repository
        .index()
        .map_err(|error| format!("open seeded index: {error}"))?;
    index
        .read_tree(&tree)
        .map_err(|error| format!("seed fixture index: {error}"))?;
    index
        .write()
        .map_err(|error| format!("write fixture index: {error}"))?;
    fs::write(fixture.cwd.join(".gitattributes"), &case.attributes)
        .map_err(|error| format!("write fixture worktree attributes: {error}"))?;
    fs::write(fixture.cwd.join(FILTER_PATH), &case.worktree)
        .map_err(|error| format!("write fixture worktree form: {error}"))?;
    configure_filters(&repository, case, node, helper)?;
    let config_path = repository.path().join("config");
    let config_before =
        fs::read(&config_path).map_err(|error| format!("snapshot seeded Git config: {error}"))?;
    Ok(Seeded {
        blob,
        config_path,
        config_before,
    })
}

fn snapshot_git_controls(root: &Path) -> Result<BTreeMap<String, String>, String> {
    fn visit(
        root: &Path,
        directory: &Path,
        result: &mut BTreeMap<String, String>,
    ) -> Result<(), String> {
        for entry in fs::read_dir(directory)
            .map_err(|error| format!("enumerate Git controls {}: {error}", directory.display()))?
        {
            let entry = entry.map_err(|error| format!("read Git control entry: {error}"))?;
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .map_err(|error| format!("Git control path escaped root: {error}"))?;
            if relative
                .components()
                .any(|component| component.as_os_str() == "objects")
            {
                continue;
            }
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| format!("inspect Git control {}: {error}", path.display()))?;
            if metadata.file_type().is_symlink() {
                return Err(format!("symlink in Git control tree: {}", path.display()));
            }
            if metadata.is_dir() {
                visit(root, &path, result)?;
            } else if metadata.is_file() {
                let bytes = fs::read(&path)
                    .map_err(|error| format!("read Git control {}: {error}", path.display()))?;
                result.insert(
                    relative.to_string_lossy().replace('\\', "/"),
                    format!("{}:{}", bytes.len(), sha256(&bytes)),
                );
            } else {
                return Err(format!("unexpected Git control entry: {}", path.display()));
            }
        }
        Ok(())
    }
    let mut result = BTreeMap::new();
    visit(root, root, &mut result)?;
    Ok(result)
}

fn parse_receipts(path: &Path) -> Result<Value, String> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(json!([])),
        Err(error) => return Err(format!("read fixture receipts: {error}")),
    };
    let mut records = Vec::new();
    for (line_number, line) in contents.lines().enumerate() {
        let record = serde_json::from_str::<Value>(line)
            .map_err(|error| format!("parse fixture receipt line {}: {error}", line_number + 1))?;
        records.push(record);
    }
    Ok(json!(records))
}

fn run_reference(
    fixture: &DisposableFixture,
    case: &Case,
    seeded: &Seeded,
    node: &NodeRuntime,
    helper: &Path,
    environment: &BTreeMap<String, String>,
    (input, receipts): (&Path, &Path),
) -> Result<RuntimeOutput, String> {
    fs::write(input, &case.worktree)
        .map_err(|error| format!("write owned reference input file: {error}"))?;
    let args = vec![
        helper.to_string_lossy().into_owned(),
        "reference".to_owned(),
        FROZEN_MODULE.to_owned(),
        fixture.cwd.to_string_lossy().into_owned(),
        FILTER_PATH.to_owned(),
        seeded.blob.to_string(),
        input.to_string_lossy().into_owned(),
    ];
    let cwd = portable_canonical(&fixture.cwd)?;
    let mut command = Command::new(&node.executable);
    command.args(&args).current_dir(&cwd);
    apply_environment(&mut command, environment);
    let output = command
        .output()
        .map_err(|error| format!("invoke owned frozen reference helper: {error}"))?;
    let stdout = String::from_utf8(output.stdout.clone())
        .map_err(|error| format!("frozen form output is not UTF-8: {error}"))?;
    let stderr = String::from_utf8(output.stderr.clone())
        .map_err(|error| format!("frozen form stderr is not UTF-8: {error}"))?;
    let record = CommandRecord {
        runtime: "oracle",
        command: "filter_contract_probe.mjs reference",
        executable: node.executable.to_string_lossy().into_owned(),
        args,
        cwd: cwd.to_string_lossy().into_owned(),
        environment_overrides: environment.clone(),
        exit_code: output.status.code(),
        success: output.status.success(),
        stdout,
        stderr,
    };
    if !record.success {
        return Err(format!("frozen reference helper failed: {record:?}"));
    }
    let forms = serde_json::from_str::<Value>(&record.stdout)
        .map_err(|error| format!("parse frozen form record: {error}; {}", record.stdout))?;
    let receipts = parse_receipts(receipts)?;
    Ok(RuntimeOutput {
        forms,
        commands: json!({"nodeResolution": node.record, "reference": record}),
        receipts,
        input: json!({
            "attributes": case.attributes,
            "path": FILTER_PATH,
            "canonicalLength": case.canonical.len(),
            "canonicalHex": hex(&case.canonical),
            "worktreeLength": case.worktree.len(),
            "worktreeHex": hex(&case.worktree),
            "inputFile": input,
        }),
    })
}

fn form_result(result: Result<Vec<u8>, impl std::fmt::Display>) -> Value {
    match result {
        Ok(bytes) => json!({"ok": true, "length": bytes.len(), "hex": hex(&bytes)}),
        Err(error) => json!({"ok": false, "error": error.to_string()}),
    }
}

fn head_form_result(result: Result<Option<Vec<u8>>, impl std::fmt::Display>) -> Value {
    match result {
        Ok(Some(bytes)) => json!({"ok": true, "length": bytes.len(), "hex": hex(&bytes)}),
        Ok(None) => json!({"ok": false, "error": "head blob missing"}),
        Err(error) => json!({"ok": false, "error": error.to_string()}),
    }
}

fn run_native(
    fixture: &DisposableFixture,
    case: &Case,
    seeded: &Seeded,
    node: &NodeRuntime,
    environment: &BTreeMap<String, String>,
    receipts: &Path,
) -> Result<RuntimeOutput, String> {
    let repository = GitRepository::discover(&fixture.cwd)
        .map_err(|error| format!("discover native fixture: {error}"))?;
    let clean = form_result(repository.clean_worktree_form(FILTER_PATH, &case.worktree));
    let blob = form_result(repository.read_blob_worktree_form(seeded.blob, FILTER_PATH));
    let head = head_form_result(repository.read_head_worktree_form(FILTER_PATH));
    let observations = json!({
        "clean": clean,
        "readBlobWorktree": blob,
        "readHeadWorktree": head,
    });
    Ok(RuntimeOutput {
        forms: observations,
        commands: json!({"nodeResolution": node.record}),
        receipts: parse_receipts(receipts)?,
        input: json!({
            "attributes": case.attributes,
            "path": FILTER_PATH,
            "canonicalLength": case.canonical.len(),
            "canonicalHex": hex(&case.canonical),
            "worktreeLength": case.worktree.len(),
            "worktreeHex": hex(&case.worktree),
            "environmentOverrides": environment,
        }),
    })
}

fn run_fixture(case: &Case, frozen: bool, oracle: &VerifiedOracle) -> Value {
    let runtime = if frozen { "frozen" } else { "native" };
    let mut fixture = DisposableFixture::new(true);
    let receipt = match receipt_path(&fixture) {
        Ok(path) => path,
        Err(error) => {
            let cleanup = fixture.cleanup();
            return json!({
                "case": case.name, "runtime": runtime, "qualified": false,
                "setupError": error, "cleanup": {"explicit": true, "success": cleanup.is_ok()}
            });
        }
    };
    let input = match input_path(&fixture) {
        Ok(path) => path,
        Err(error) => {
            let cleanup = fixture.cleanup();
            return json!({
                "case": case.name, "runtime": runtime, "qualified": false,
                "setupError": error, "cleanup": {"explicit": true, "success": cleanup.is_ok()}
            });
        }
    };
    let environment = match fixture_environment(&fixture, &receipt) {
        Ok(value) => value,
        Err(error) => {
            let cleanup = fixture.cleanup();
            return json!({
                "case": case.name, "runtime": runtime, "qualified": false,
                "setupError": error, "cleanup": {"explicit": true, "success": cleanup.is_ok()}
            });
        }
    };
    let helper = match helper_path() {
        Ok(path) => path,
        Err(error) => {
            let cleanup = fixture.cleanup();
            return json!({
                "case": case.name, "runtime": runtime, "qualified": false,
                "setupError": error, "cleanup": {"explicit": true, "success": cleanup.is_ok()}
            });
        }
    };
    let run = (|| -> Result<Value, String> {
        let node = resolve_node(&fixture, &environment)?;
        let seeded = seed_fixture(&fixture, case, &node.executable, &helper)?;
        let before_origin = fixture.snapshot_origin();
        let git_dir = Repository::open(&fixture.cwd)
            .map_err(|error| format!("reopen fixture for protected snapshot: {error}"))?
            .path()
            .to_path_buf();
        let before_controls = snapshot_git_controls(&git_dir)?;
        let config_before = seeded.config_before.clone();
        let _environment_guard = EnvironmentGuard::install(&environment);
        let observation = if frozen {
            run_reference(
                &fixture,
                case,
                &seeded,
                &node,
                &helper,
                &environment,
                (&input, &receipt),
            )?
        } else {
            run_native(&fixture, case, &seeded, &node, &environment, &receipt)?
        };
        let after_origin = fixture.snapshot_origin();
        let after_controls = snapshot_git_controls(&git_dir)?;
        let config_after = fs::read(&seeded.config_path)
            .map_err(|error| format!("read protected config after conversion: {error}"))?;
        let protected = before_origin == after_origin
            && before_controls == after_controls
            && config_before == config_after;
        Ok(json!({
            "case": case.name,
            "runtime": runtime,
            "qualified": true,
            "forms": observation.forms,
            "commands": observation.commands,
            "receipts": observation.receipts,
            "input": observation.input,
            "oracle": pinned_oracle_evidence(oracle),
            "protected": {
                "originBefore": before_origin,
                "originAfter": after_origin,
                "gitControlsBefore": before_controls,
                "gitControlsAfter": after_controls,
                "configBeforeSha256": sha256(&config_before),
                "configAfterSha256": sha256(&config_after),
                "preserved": protected,
            }
        }))
    })();
    let cleanup = fixture.cleanup();
    match run {
        Ok(mut row) => {
            row["cleanup"] = json!({
                "explicit": true,
                "success": cleanup.is_ok(),
                "error": cleanup.as_ref().err(),
            });
            row
        }
        Err(error) => json!({
            "case": case.name,
            "runtime": runtime,
            "qualified": false,
            "setupError": error,
            "cleanup": {
                "explicit": true,
                "success": cleanup.is_ok(),
                "error": cleanup.as_ref().err(),
            }
        }),
    }
}

fn large_payload() -> Vec<u8> {
    let pattern = b"\x00\xffpacket-payload-\xc3\xa9:";
    let target = MAX_PACKET_DATA * 2 + 257;
    let mut bytes = Vec::with_capacity(target);
    while bytes.len() < target {
        bytes.extend_from_slice(pattern);
    }
    bytes.truncate(target);
    bytes
}

fn utf16le_crlf(value: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    for unit in value.replace('\n', "\r\n").encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

fn general_case(name: &'static str, required: bool, driver: Driver) -> Case {
    let canonical = b"canonical \xc3\xa9\n".to_vec();
    let worktree = [b"WORK:".as_slice(), canonical.as_slice()].concat();
    Case {
        name,
        required,
        attributes: "*.txt filter=owned\n".to_owned(),
        canonical,
        worktree,
        driver,
    }
}

fn cases() -> Vec<Case> {
    let mut cases = vec![
        general_case(
            "required-oneshot-success",
            true,
            Driver::OneShot(OneShotKind::Transform),
        ),
        general_case(
            "optional-oneshot-exit23",
            false,
            Driver::OneShot(OneShotKind::Failure("optional-oneshot-exit23")),
        ),
        general_case(
            "required-oneshot-exit23",
            true,
            Driver::OneShot(OneShotKind::Failure("required-oneshot-exit23")),
        ),
        general_case("required-no-filter-command", true, Driver::None),
        general_case(
            "process-v2-success-precedence",
            true,
            Driver::Process {
                mode: "success",
                failing_oneshot_precedence: true,
            },
        ),
        general_case(
            "required-process-status-error",
            true,
            Driver::Process {
                mode: "status-error",
                failing_oneshot_precedence: false,
            },
        ),
        general_case(
            "optional-process-status-error",
            false,
            Driver::Process {
                mode: "status-error",
                failing_oneshot_precedence: false,
            },
        ),
        general_case(
            "required-process-status-abort",
            true,
            Driver::Process {
                mode: "status-abort",
                failing_oneshot_precedence: false,
            },
        ),
        general_case(
            "required-malformed-server-greeting",
            true,
            Driver::Process {
                mode: "malformed-greeting",
                failing_oneshot_precedence: false,
            },
        ),
        general_case(
            "required-truncated-content-packet",
            true,
            Driver::Process {
                mode: "truncated-content",
                failing_oneshot_precedence: false,
            },
        ),
        general_case(
            "required-final-status-error-after-content",
            true,
            Driver::Process {
                mode: "final-status-error",
                failing_oneshot_precedence: false,
            },
        ),
        Case {
            name: "required-oneshot-utf16le-crlf-astral",
            required: true,
            attributes: "*.txt filter=owned text eol=crlf working-tree-encoding=UTF-16LE\n"
                .to_owned(),
            canonical: "astral 🧪 café\n".as_bytes().to_vec(),
            worktree: utf16le_crlf("astral 🧪 café\n"),
            driver: Driver::OneShot(OneShotKind::Identity),
        },
        general_case(
            "required-process-missing-smudge-capability",
            true,
            Driver::Process {
                mode: "missing-capability",
                failing_oneshot_precedence: false,
            },
        ),
        general_case(
            "required-unnegotiated-status-delayed",
            true,
            Driver::Process {
                mode: "delayed",
                failing_oneshot_precedence: false,
            },
        ),
    ];
    let large = large_payload();
    let worktree = [b"WORK:".as_slice(), large.as_slice()].concat();
    cases[4].canonical = large;
    cases[4].worktree = worktree;
    cases
}

fn expected_forms<'a>(
    runtime: &str,
    forms: &'a Value,
) -> Option<(&'a Value, &'a Value, &'a Value)> {
    if runtime == "frozen" {
        Some((&forms["clean"], &forms["smudge"], &forms["smudge"]))
    } else {
        Some((
            &forms["clean"],
            &forms["readBlobWorktree"],
            &forms["readHeadWorktree"],
        ))
    }
}

fn diagnostic_list(receipts: &Value) -> BTreeSet<String> {
    let mut diagnostics = BTreeSet::new();
    if let Some(records) = receipts.as_array() {
        for record in records {
            if let Some(message) = record["diagnostic"].as_str() {
                diagnostics.insert(message.to_owned());
            }
        }
    }
    diagnostics
}

fn receipts_have_directions(receipts: &Value, expected: &[&str]) -> bool {
    let mut observed = BTreeSet::new();
    if let Some(records) = receipts.as_array() {
        for record in records {
            if let Some(direction) = record["direction"].as_str() {
                observed.insert(direction.to_owned());
            }
        }
    }
    expected
        .iter()
        .all(|direction| observed.contains(*direction))
}

fn validate_receipts(case: &Case, row: &Value) -> Result<(), String> {
    let receipts = &row["receipts"];
    let diagnostics = diagnostic_list(receipts);
    match &case.driver {
        Driver::OneShot(OneShotKind::Transform | OneShotKind::Identity) => {
            for direction in ["clean", "smudge"] {
                let matching = receipts.as_array().is_some_and(|records| {
                    records.iter().any(|record| {
                        record["kind"] == "oneshot"
                            && record["direction"] == direction
                            && record["pathname"] == FILTER_PATH
                    })
                });
                if !matching {
                    return Err(format!(
                        "frozen one-shot receipt missing {direction} pathname {FILTER_PATH}"
                    ));
                }
            }
        }
        Driver::OneShot(OneShotKind::Failure(tag)) => {
            for direction in ["clean", "smudge"] {
                let expected = format!("filter-contract:{tag}-{direction}-exit23");
                if !diagnostics.contains(&expected) {
                    return Err(format!("frozen failure receipt lacks {expected}"));
                }
            }
        }
        Driver::None => {}
        Driver::Process {
            mode,
            failing_oneshot_precedence,
        } => {
            let has_handshake = receipts.as_array().is_some_and(|records| {
                records
                    .iter()
                    .any(|record| record["kind"] == "process-handshake")
            });
            if !has_handshake {
                return Err("frozen process helper handshake receipt missing".to_owned());
            }
            match *mode {
                "success" => {
                    if !receipts_have_directions(receipts, &["clean", "smudge"]) {
                        return Err(
                            "frozen process success did not receive clean and smudge".to_owned()
                        );
                    }
                    for record in receipts.as_array().into_iter().flatten() {
                        if record["kind"] == "process-request" && record["pathname"] != FILTER_PATH
                        {
                            return Err(format!(
                                "frozen process request pathname mismatch: {}",
                                record["pathname"]
                            ));
                        }
                    }
                    if !failing_oneshot_precedence {
                        return Err(
                            "process precedence fixture omitted failing one-shot controls"
                                .to_owned(),
                        );
                    }
                    if diagnostics
                        .iter()
                        .any(|message| message.contains("precedence-"))
                    {
                        return Err(
                            "process precedence unexpectedly invoked one-shot filters".to_owned()
                        );
                    }
                }
                "status-error" => {
                    let expected = "filter-contract:process-status-error";
                    if !diagnostics.contains(expected) {
                        return Err(format!(
                            "frozen process error diagnostic missing {expected}"
                        ));
                    }
                }
                "status-abort" => {
                    let expected = "filter-contract:process-status-abort";
                    if !diagnostics.contains(expected) {
                        return Err(format!(
                            "frozen process abort diagnostic missing {expected}"
                        ));
                    }
                }
                "malformed-greeting" => {
                    let expected = "filter-contract:malformed-server-greeting";
                    if !diagnostics.contains(expected) {
                        return Err(format!(
                            "frozen malformed-greeting diagnostic missing {expected}"
                        ));
                    }
                }
                "truncated-content" => {
                    if !receipts.as_array().is_some_and(|records| {
                        records.iter().any(|record| {
                            record["diagnostic"] == "filter-contract:process-truncated-content"
                        })
                    }) {
                        return Err("frozen truncated-content diagnostic missing".to_owned());
                    }
                }
                "final-status-error" => {
                    let expected = "filter-contract:final-status-error-after-content";
                    if !diagnostics.contains(expected) {
                        return Err(format!("frozen final status diagnostic missing {expected}"));
                    }
                }
                "missing-capability" => {
                    let expected = "filter-contract:missing-smudge-capability";
                    if !diagnostics.contains(expected) {
                        return Err(format!(
                            "frozen missing-capability diagnostic missing {expected}"
                        ));
                    }
                }
                "delayed" => {
                    let expected = "filter-contract:unnegotiated-status-delayed";
                    if !diagnostics.contains(expected) {
                        return Err(format!("frozen delayed diagnostic missing {expected}"));
                    }
                }
                _ => return Err(format!("unknown process case mode {mode}")),
            }
        }
    }
    Ok(())
}

fn form_matches(
    reference: &Value,
    native: &Value,
    expected_diagnostics: &BTreeSet<String>,
    native_diagnostics: &BTreeSet<String>,
    direction: &str,
) -> bool {
    if reference["ok"] == true {
        return native["ok"] == true
            && reference["hex"] == native["hex"]
            && expected_diagnostics.is_subset(native_diagnostics);
    }
    if native["ok"] != false {
        return false;
    }
    native["error"]
        .as_str()
        .is_some_and(|message| message.contains("owned") && message.contains(direction))
        && expected_diagnostics.is_subset(native_diagnostics)
}

fn compare_rows(case: &Case, frozen: &Value, native: &Value) -> Vec<Value> {
    let mut mismatches = Vec::new();
    let (Some((f_clean, f_blob, f_head)), Some((n_clean, n_blob, n_head))) = (
        expected_forms("frozen", &frozen["forms"]),
        expected_forms("native", &native["forms"]),
    ) else {
        return vec![json!({"case": case.name, "api": "forms", "reason": "missing rows"})];
    };
    let frozen_diagnostics = diagnostic_list(&frozen["receipts"]);
    let native_diagnostics = diagnostic_list(&native["receipts"]);
    for (api, expected, actual) in [
        ("clean_worktree_form", f_clean, n_clean),
        ("read_blob_worktree_form", f_blob, n_blob),
        ("read_head_worktree_form", f_head, n_head),
    ] {
        let direction = if api == "clean_worktree_form" {
            "clean"
        } else {
            "smudge"
        };
        if !form_matches(
            expected,
            actual,
            &frozen_diagnostics,
            &native_diagnostics,
            direction,
        ) {
            mismatches.push(json!({
                "case": case.name,
                "api": api,
                "frozen": expected,
                "native": actual,
                "nativeDiagnostics": native_diagnostics,
            }));
        }
    }
    let expects_requests = matches!(
        &case.driver,
        Driver::OneShot(OneShotKind::Transform | OneShotKind::Identity)
    ) || matches!(
        &case.driver,
        Driver::Process {
            mode: "success",
            ..
        }
    );
    if expects_requests && !receipts_have_directions(&native["receipts"], &["clean", "smudge"]) {
        mismatches.push(json!({
            "case": case.name,
            "api": "filter-requests",
            "reason": "native helper receipts lack clean/smudge requests",
            "receipts": native["receipts"],
        }));
    }
    mismatches
}

fn verify_case_names(cases: &[Case]) -> Result<(), String> {
    let names = cases.iter().map(|case| case.name).collect::<BTreeSet<_>>();
    if cases.len() != 14 || names.len() != 14 {
        return Err(format!(
            "case inventory mismatch: {} unique {:?}",
            names.len(),
            names
        ));
    }
    Ok(())
}

#[test]
fn filter_driver_contract_matches_frozen_forms() {
    let oracle = verify_frozen_oracle().expect("frozen oracle preflight");
    let oracle_seal = pinned_oracle_evidence(&oracle);
    let cases = cases();
    verify_case_names(&cases).expect("exact filter case inventory");

    let mut frozen_rows = Vec::new();
    let mut native_rows = Vec::new();
    let mut setup_errors = Vec::new();
    let mut cleanup_errors = Vec::new();
    let mut protection_errors = Vec::new();
    let mut api_mismatches = Vec::new();
    let mut frozen_qualified = 0usize;
    let mut native_qualified = 0usize;
    let mut owned_fixtures = 0usize;

    for case in &cases {
        let frozen = run_fixture(case, true, &oracle);
        owned_fixtures += 1;
        println!("FILTER_DRIVER_CONTRACT_ROW={frozen}");
        if frozen["qualified"] == true {
            frozen_qualified += 1;
        } else {
            setup_errors.push(json!({
                "case": case.name,
                "runtime": "frozen",
                "error": frozen["setupError"],
            }));
        }
        if frozen["cleanup"]["success"] != true {
            cleanup_errors.push(json!({
                "case": case.name,
                "runtime": "frozen",
                "cleanup": frozen["cleanup"],
            }));
        }
        if frozen["protected"]["preserved"] != true {
            protection_errors.push(json!({
                "case": case.name,
                "runtime": "frozen",
                "protected": frozen["protected"],
            }));
        }
        if frozen["qualified"] == true {
            if let Err(error) = validate_receipts(case, &frozen) {
                setup_errors.push(json!({"case": case.name, "runtime": "frozen", "error": error}));
            }
        }
        frozen_rows.push(frozen.clone());

        let native = run_fixture(case, false, &oracle);
        owned_fixtures += 1;
        println!("FILTER_DRIVER_CONTRACT_ROW={native}");
        if native["qualified"] == false && native["setupError"].is_string() {
            setup_errors.push(json!({
                "case": case.name,
                "runtime": "native",
                "error": native["setupError"],
            }));
        } else {
            native_qualified += 1;
        }
        if native["cleanup"]["success"] != true {
            cleanup_errors.push(json!({
                "case": case.name,
                "runtime": "native",
                "cleanup": native["cleanup"],
            }));
        }
        if native["protected"]["preserved"] != true {
            protection_errors.push(json!({
                "case": case.name,
                "runtime": "native",
                "protected": native["protected"],
            }));
        }
        if frozen["qualified"] == true && native["setupError"].is_null() {
            api_mismatches.extend(compare_rows(case, &frozen, &native));
        }
        native_rows.push(native);
    }

    let oracle_after =
        pinned_oracle_evidence(&verify_frozen_oracle().expect("frozen oracle final seal"));
    if oracle_after != oracle_seal {
        setup_errors.push(json!({
            "error": "frozen oracle seal changed",
            "before": oracle_seal,
            "after": oracle_after,
        }));
    }
    let evidence = json!({
        "frozenRows": frozen_qualified,
        "nativeRows": native_qualified,
        "ownedFixtures": owned_fixtures,
        "caseCount": cases.len(),
        "oracleBefore": oracle_seal,
        "oracleAfter": oracle_after,
        "setupErrors": setup_errors,
        "protectionErrors": protection_errors,
        "cleanupErrors": cleanup_errors,
        "apiMismatches": api_mismatches,
        "frozenEvidenceRows": frozen_rows,
        "nativeEvidenceRows": native_rows,
    });
    println!("G7_FILTER_CONTRACT_EVIDENCE={evidence}");
    assert!(
        setup_errors.is_empty(),
        "FILTER_CONTRACT_SETUP: frozen qualification or runtime setup failed"
    );
    assert!(
        protection_errors.is_empty(),
        "FILTER_CONTRACT_PROTECTION: source or Git control state changed"
    );
    assert!(
        cleanup_errors.is_empty() && owned_fixtures == 28,
        "FILTER_CONTRACT_CLEANUP: fixture cleanup failed or count != 28"
    );
    assert_eq!(
        frozen_qualified, 14,
        "FILTER_CONTRACT_SETUP: frozen row count"
    );
    assert_eq!(
        native_qualified, 14,
        "FILTER_CONTRACT_SETUP: native row count"
    );
    assert!(
        api_mismatches.is_empty(),
        "G7_FILTER_CONTRACT: {api_mismatches:?}"
    );
}
