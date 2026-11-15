#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, DisposableFixture, OriginSnapshot,
    VerifiedOracle,
};
use git2::{Repository, Signature, Time};
use gix_packetline::{
    blocking_io::{encode, StreamingPeekableIter, Writer},
    PacketLineRef,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Output, Stdio},
    sync::mpsc::{self, Receiver},
    thread::{self, JoinHandle},
};

const CANONICAL: &[u8] = b"hello \xc3\xa9\n";

#[cfg(windows)]
type SpawnedChild = windows_spawn::Child;
#[cfg(not(windows))]
type SpawnedChild = std::process::Child;

struct NodeRuntime {
    executable: PathBuf,
    record: CommandRecord,
}

struct FilterCommands {
    clean: Option<String>,
    smudge: Option<String>,
    process: Option<String>,
}

struct SeededOrigin {
    blob: String,
    config_path: PathBuf,
    config_before: Vec<u8>,
}

struct AdapterOutput {
    output: Output,
    diagnostic: Value,
    record: Value,
}

struct DrainThread {
    handle: JoinHandle<io::Result<Vec<u8>>>,
}

struct StderrLines {
    receiver: Receiver<io::Result<String>>,
    handle: JoinHandle<io::Result<Vec<u8>>>,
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

fn node_helper() -> Result<PathBuf, String> {
    portable_canonical(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_sdk_probe.mjs"),
    )
}

fn immutable_helper() -> Result<PathBuf, String> {
    portable_canonical(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs"),
    )
}

fn fixture_env(fixture: &DisposableFixture) -> Result<BTreeMap<String, String>, String> {
    let home = portable_canonical(&fixture.home)?;
    let config = portable_canonical(&fixture.home.join("empty.gitconfig"))?;
    Ok(BTreeMap::from([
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
        ("NODE_OPTIONS".to_owned(), "<removed>".to_owned()),
        ("NODE_PATH".to_owned(), "<removed>".to_owned()),
    ]))
}

fn apply_fixture_env(command: &mut Command, environment: &BTreeMap<String, String>) {
    for (key, value) in environment {
        if value == "<removed>" {
            command.env_remove(key);
        } else {
            command.env(key, value);
        }
    }
}

fn resolve_node(fixture: &DisposableFixture) -> Result<NodeRuntime, String> {
    let environment = fixture_env(fixture)?;
    let cwd = portable_canonical(&fixture.cwd)?;
    let mut command = Command::new("node");
    command.args(["-p", "process.execPath"]).current_dir(&cwd);
    apply_fixture_env(&mut command, &environment);
    let output = command
        .output()
        .map_err(|error| format!("isolated node -p process.execPath: {error}"))?;
    let stdout = String::from_utf8(output.stdout.clone())
        .map_err(|error| format!("node execPath output is not UTF-8: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "node -p failed: status={:?}; stdout={stdout:?}; stderr={}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let executable = portable_canonical(Path::new(stdout.trim()))?;
    let record = CommandRecord {
        runtime: "test-owned",
        command: "node -p process.execPath",
        executable: "node".to_owned(),
        args: vec!["-p".to_owned(), "process.execPath".to_owned()],
        cwd: cwd.to_string_lossy().into_owned(),
        environment_overrides: environment,
        exit_code: output.status.code(),
        success: output.status.success(),
        stdout,
        stderr: String::from_utf8(output.stderr)
            .map_err(|error| format!("node -p stderr is not UTF-8: {error}"))?,
    };
    Ok(NodeRuntime { executable, record })
}

fn quoted_path(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "/"))
}

fn owned_command(node: &Path, helper: &Path, root: &Path, mode: &str) -> String {
    format!(
        "{} {} {} {mode}",
        quoted_path(node),
        quoted_path(helper),
        quoted_path(root)
    )
}

fn reference_process_command(node: &Path, helper: &Path) -> String {
    format!("{} {} process", quoted_path(node), quoted_path(helper))
}

fn seed_origin(
    fixture: &DisposableFixture,
    attributes: &str,
    canonical: &[u8],
    worktree: &[u8],
    filters: Option<FilterCommands>,
) -> Result<SeededOrigin, String> {
    let repository = Repository::open(&fixture.cwd)
        .map_err(|error| format!("open owned repository: {error}"))?;
    let blob = repository
        .blob(canonical)
        .map_err(|error| format!("write canonical blob: {error}"))?;
    let attributes_blob = repository
        .blob(attributes.as_bytes())
        .map_err(|error| format!("write attributes blob: {error}"))?;
    let parent = repository
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|error| format!("load parent commit: {error}"))?;
    let parent_tree = parent
        .tree()
        .map_err(|error| format!("load parent tree: {error}"))?;
    let mut builder = repository
        .treebuilder(Some(&parent_tree))
        .map_err(|error| format!("create owned tree builder: {error}"))?;
    builder
        .insert("tracked.txt", blob, 0o100644)
        .map_err(|error| format!("insert tracked blob: {error}"))?;
    builder
        .insert(".gitattributes", attributes_blob, 0o100644)
        .map_err(|error| format!("insert attributes blob: {error}"))?;
    let tree_id = builder
        .write()
        .map_err(|error| format!("write owned tree: {error}"))?;
    let tree = repository
        .find_tree(tree_id)
        .map_err(|error| format!("load owned tree: {error}"))?;
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_010, 0),
    )
    .map_err(|error| format!("create owned signature: {error}"))?;
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "owned SDK feasibility",
            &tree,
            &[&parent],
        )
        .map_err(|error| format!("commit owned fixture: {error}"))?;

    if let Some(filters) = filters {
        let mut config = repository
            .config()
            .map_err(|error| format!("open owned Git config: {error}"))?;
        config
            .set_bool("filter.owned.required", true)
            .map_err(|error| format!("configure required owned filter: {error}"))?;
        if let Some(command) = filters.clean {
            config
                .set_str("filter.owned.clean", &command)
                .map_err(|error| format!("configure owned clean command: {error}"))?;
        }
        if let Some(command) = filters.smudge {
            config
                .set_str("filter.owned.smudge", &command)
                .map_err(|error| format!("configure owned smudge command: {error}"))?;
        }
        if let Some(command) = filters.process {
            config
                .set_str("filter.owned.process", &command)
                .map_err(|error| format!("configure owned process command: {error}"))?;
        }
        drop(config);
    }

    let mut index = repository
        .index()
        .map_err(|error| format!("open owned index: {error}"))?;
    index
        .read_tree(&tree)
        .map_err(|error| format!("seed owned index: {error}"))?;
    index
        .write()
        .map_err(|error| format!("write owned index: {error}"))?;
    fs::write(fixture.cwd.join(".gitattributes"), attributes)
        .map_err(|error| format!("write owned worktree attributes: {error}"))?;
    fs::write(fixture.cwd.join("tracked.txt"), worktree)
        .map_err(|error| format!("write owned worktree file: {error}"))?;
    let config_path = repository.path().join("config");
    let config_before =
        fs::read(&config_path).map_err(|error| format!("snapshot owned Git config: {error}"))?;
    let blob = blob.to_string();

    drop(index);
    drop(tree);
    drop(builder);
    drop(parent_tree);
    drop(parent);
    drop(repository);
    Ok(SeededOrigin {
        blob,
        config_path,
        config_before,
    })
}

fn snapshot_origin(fixture: &DisposableFixture) -> OriginSnapshot {
    fixture.snapshot_origin()
}

fn protected_evidence(
    fixture: &DisposableFixture,
    seeded: &SeededOrigin,
    before: &OriginSnapshot,
) -> Result<Value, String> {
    let after = snapshot_origin(fixture);
    let config_after = fs::read(&seeded.config_path)
        .map_err(|error| format!("read retained owned Git config: {error}"))?;
    let origin_preserved = &after == before;
    let config_preserved = config_after == seeded.config_before;
    let evidence = json!({
        "originBefore": before,
        "originAfter": after,
        "originPreserved": origin_preserved,
        "gitConfigBeforeHex": hex(&seeded.config_before),
        "gitConfigAfterHex": hex(&config_after),
        "gitConfigBeforeSha256": behavior_parity::sha256(&seeded.config_before),
        "gitConfigAfterSha256": behavior_parity::sha256(&config_after),
        "gitConfigPreserved": config_preserved,
    });
    if !origin_preserved || !config_preserved {
        return Err(format!("owned source/config protection failed: {evidence}"));
    }
    Ok(evidence)
}

fn reference_forms(
    fixture: &DisposableFixture,
    node: &NodeRuntime,
    oracle: &VerifiedOracle,
    seeded: &SeededOrigin,
    worktree: &[u8],
) -> Result<(CommandRecord, Value), String> {
    let environment = fixture_env(fixture)?;
    let helper = immutable_helper()?;
    let bundle = oracle
        .entrypoint
        .parent()
        .ok_or_else(|| "frozen entrypoint has no bundle directory".to_owned())?
        .join("chunk-EV4QPXXP.js");
    let args = vec![
        helper.to_string_lossy().into_owned(),
        "reference".to_owned(),
        bundle.to_string_lossy().into_owned(),
        fixture.cwd.to_string_lossy().into_owned(),
        "tracked.txt".to_owned(),
        seeded.blob.clone(),
        hex(worktree),
    ];
    let cwd = portable_canonical(&fixture.cwd)?;
    let mut command = Command::new(&node.executable);
    command.args(&args).current_dir(&cwd);
    apply_fixture_env(&mut command, &environment);
    let output = command
        .output()
        .map_err(|error| format!("invoke owned frozen-reference helper: {error}"))?;
    let stdout = String::from_utf8(output.stdout.clone())
        .map_err(|error| format!("frozen-reference output is not UTF-8: {error}"))?;
    let record = CommandRecord {
        runtime: "oracle",
        command: "owned checkout_filter_fixture.mjs reference",
        executable: node.executable.to_string_lossy().into_owned(),
        args,
        cwd: cwd.to_string_lossy().into_owned(),
        environment_overrides: environment,
        exit_code: output.status.code(),
        success: output.status.success(),
        stdout,
        stderr: String::from_utf8(output.stderr)
            .map_err(|error| format!("frozen-reference stderr is not UTF-8: {error}"))?,
    };
    if !record.success {
        return Err(format!("frozen reference failed: {record:?}"));
    }
    let forms: Value = serde_json::from_str(&record.stdout)
        .map_err(|error| format!("parse frozen-reference forms: {error}; {}", record.stdout))?;
    Ok((record, forms))
}

fn parse_diagnostic(line: &str) -> Result<Value, String> {
    serde_json::from_str(line.trim())
        .map_err(|error| format!("owned process diagnostic is not JSON: {error}; {line:?}"))
}

fn assert_diagnostic(
    diagnostic: &Value,
    fixture: &DisposableFixture,
    mode: &str,
) -> Result<(), String> {
    let root = portable_canonical(&fixture.cwd)?;
    let home = portable_canonical(&fixture.home)?;
    let config = portable_canonical(&fixture.home.join("empty.gitconfig"))?;
    if diagnostic["mode"] != mode {
        return Err(format!("owned diagnostic mode mismatch: {diagnostic}"));
    }
    let reported_cwd = diagnostic["cwd"]
        .as_str()
        .ok_or_else(|| format!("owned diagnostic lacks cwd: {diagnostic}"))?;
    if portable_canonical(Path::new(reported_cwd))? != root {
        return Err(format!(
            "owned diagnostic cwd escaped fixture: {diagnostic}"
        ));
    }
    if diagnostic["pid"].as_u64().unwrap_or(0) == 0
        || diagnostic["HOME"].as_str() != Some(home.to_string_lossy().as_ref())
        || diagnostic["USERPROFILE"].as_str() != Some(home.to_string_lossy().as_ref())
        || diagnostic["LOCALAPPDATA"].as_str() != Some(home.to_string_lossy().as_ref())
        || diagnostic["GIT_CONFIG_GLOBAL"].as_str() != Some(config.to_string_lossy().as_ref())
        || diagnostic["GIT_CONFIG_SYSTEM"].as_str() != Some(config.to_string_lossy().as_ref())
        || diagnostic["GIT_CONFIG_NOSYSTEM"].as_str() != Some("1")
        || diagnostic["GIT_TERMINAL_PROMPT"].as_str() != Some("0")
        || diagnostic["nodeOptionsPresent"] != false
        || diagnostic["nodePathPresent"] != false
    {
        return Err(format!("owned process environment mismatch: {diagnostic}"));
    }
    Ok(())
}

fn make_prepared_command(
    node: &Path,
    helper: &Path,
    fixture: &DisposableFixture,
    mode: &str,
) -> Result<(Command, Value), String> {
    let root = portable_canonical(&fixture.cwd)?;
    let environment = fixture_env(fixture)?;
    let command_line = owned_command(node, helper, &root, mode);
    let mut prepared = gix_command::prepare(command_line.clone())
        .command_may_be_shell_script()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in &environment {
        if value != "<removed>" {
            prepared = prepared.env(key.clone(), value.clone());
        }
    }
    let mut command = Command::try_from(prepared)
        .map_err(|error| format!("prepare owned SDK command: {error}"))?;
    command.current_dir(&root);
    for key in ["NODE_OPTIONS", "NODE_PATH"] {
        command.env_remove(key);
    }
    let args = command
        .get_args()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let prepared_record = json!({
        "configuredCommand": command_line,
        "executable": command.get_program().to_string_lossy(),
        "args": args,
        "cwd": root,
        "environmentOverrides": environment,
        "stdio": "piped",
        "commandMayBeShellScript": true,
    });
    Ok((command, prepared_record))
}

#[cfg(windows)]
fn spawn_prepared(command: Command) -> io::Result<SpawnedChild> {
    let mut native = windows_spawn::Command::new(command.get_program());
    native.args(command.get_args());
    if let Some(cwd) = command.get_current_dir() {
        native.current_dir(cwd);
    }
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => {
                native.env(key, value);
            }
            None => {
                native.env_remove(key);
            }
        }
    }
    native
        .stdin(windows_spawn::Stdio::piped())
        .stdout(windows_spawn::Stdio::piped())
        .stderr(windows_spawn::Stdio::piped());
    native.spawn_with(
        windows_spawn::SpawnOptions::new().drop_policy(windows_spawn::DropPolicy::KillTree),
    )
}

#[cfg(not(windows))]
fn spawn_prepared(mut command: Command) -> io::Result<SpawnedChild> {
    command.spawn()
}

fn spawn_adapter(
    node: &Path,
    helper: &Path,
    fixture: &DisposableFixture,
    mode: &str,
) -> Result<(SpawnedChild, Value), String> {
    let (command, prepared) = make_prepared_command(node, helper, fixture, mode)?;
    let child = spawn_prepared(command)
        .map_err(|error| format!("spawn owned SDK adapter mode {mode}: {error}"))?;
    Ok((child, prepared))
}

fn run_oneshot(
    node: &Path,
    helper: &Path,
    fixture: &DisposableFixture,
    mode: &str,
    input: &[u8],
) -> Result<AdapterOutput, String> {
    let (mut child, prepared) = spawn_adapter(node, helper, fixture, mode)?;
    let pid = child.id();
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "owned adapter stdin was not piped".to_owned())?;
    let write_result = stdin.write_all(input).and_then(|()| stdin.flush());
    drop(stdin);
    if let Err(error) = write_result {
        child
            .kill()
            .map_err(|kill| format!("kill child after stdin failure {error}: {kill}"))?;
        let _ = child
            .wait_with_output()
            .map_err(|wait| format!("reap child after stdin failure {error}: {wait}"))?;
        return Err(format!("owned adapter stdin write failed: {error}"));
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("wait/reap owned one-shot adapter: {error}"))?;
    let stderr = String::from_utf8(output.stderr.clone())
        .map_err(|error| format!("owned one-shot stderr is not UTF-8: {error}"))?;
    let first_line = stderr
        .lines()
        .next()
        .ok_or_else(|| format!("owned one-shot emitted no diagnostic: {stderr:?}"))?;
    let diagnostic = parse_diagnostic(first_line)?;
    assert_diagnostic(&diagnostic, fixture, mode)?;
    let record = json!({
        "prepared": prepared,
        "mode": mode,
        "pid": pid,
        "exitCode": output.status.code(),
        "success": output.status.success(),
        "stdoutHex": hex(&output.stdout),
        "stderr": stderr,
        "completeOutput": true,
    });
    Ok(AdapterOutput {
        output,
        diagnostic,
        record,
    })
}

fn start_drain<R: Read + Send + 'static>(mut stream: R) -> DrainThread {
    DrainThread {
        handle: thread::spawn(move || {
            let mut output = Vec::new();
            stream.read_to_end(&mut output)?;
            Ok(output)
        }),
    }
}

fn join_drain(thread: DrainThread, label: &str) -> Result<Vec<u8>, String> {
    thread
        .handle
        .join()
        .map_err(|_| format!("{label} reader thread panicked"))?
        .map_err(|error| format!("{label} reader failed: {error}"))
}

fn start_stderr_lines<R: Read + Send + 'static>(mut stream: R) -> StderrLines {
    let (sender, receiver) = mpsc::channel();
    let handle = thread::spawn(move || {
        let mut reader = BufReader::new(&mut stream);
        let mut output = Vec::new();
        loop {
            let mut line = Vec::new();
            let count = reader.read_until(b'\n', &mut line)?;
            if count == 0 {
                break;
            }
            output.extend_from_slice(&line);
            let text = String::from_utf8(line)
                .map_err(|error| io::Error::other(format!("stderr line is not UTF-8: {error}")))?;
            sender
                .send(Ok(text))
                .map_err(|_| io::Error::other("stderr line receiver closed"))?;
        }
        Ok(output)
    });
    StderrLines { receiver, handle }
}

fn receive_stderr_line(lines: &StderrLines) -> Result<String, String> {
    lines
        .receiver
        .recv()
        .map_err(|error| format!("owned stderr ended before diagnostic: {error}"))?
        .map_err(|error| format!("owned stderr capture failed: {error}"))
}

fn join_stderr_lines(lines: StderrLines) -> Result<Vec<u8>, String> {
    lines
        .handle
        .join()
        .map_err(|_| "owned stderr reader thread panicked".to_owned())?
        .map_err(|error| format!("owned stderr reader failed: {error}"))
}

fn write_packet_list<W: Write>(writer: &mut Writer<W>, packets: &[&[u8]]) -> Result<(), String> {
    for packet in packets {
        writer
            .write_all(packet)
            .map_err(|error| format!("write SDK packet data: {error}"))?;
    }
    encode::flush_to_write(writer.inner_mut())
        .map_err(|error| format!("write SDK packet flush: {error}"))?;
    Ok(())
}

fn read_packet_list<R: Read>(
    reader: &mut StreamingPeekableIter<R>,
    wire: &mut Vec<u8>,
) -> Result<Vec<Vec<u8>>, String> {
    let mut packets = Vec::new();
    loop {
        let outer = reader
            .read_line()
            .ok_or_else(|| "SDK packet reader stopped before flush/EOF".to_owned())?;
        let inner = outer.map_err(|error| format!("read SDK packet line: {error}"))?;
        let packet = inner.map_err(|error| format!("decode SDK packet line: {error}"))?;
        encode::write_packet_line(&packet, &mut *wire)
            .map_err(|error| format!("retain SDK packet bytes: {error}"))?;
        match packet {
            PacketLineRef::Data(bytes) => packets.push(bytes.to_vec()),
            PacketLineRef::Flush => return Ok(packets),
            PacketLineRef::Delimiter | PacketLineRef::ResponseEnd => {
                return Err(format!("unexpected SDK packet terminator: {packet:?}"));
            }
        }
    }
}

fn assert_packets(actual: &[Vec<u8>], expected: &[&[u8]], label: &str) -> Result<(), String> {
    let expected = expected
        .iter()
        .map(|bytes| bytes.to_vec())
        .collect::<Vec<_>>();
    if actual != expected {
        return Err(format!(
            "{label} mismatch: actual={actual:?} expected={expected:?}"
        ));
    }
    Ok(())
}

fn run_v2(
    node: &Path,
    helper: &Path,
    fixture: &DisposableFixture,
    expected_clean: &[u8],
    expected_smudge: &[u8],
) -> Result<Value, String> {
    let (mut child, prepared) = spawn_adapter(node, helper, fixture, "process")?;
    let pid = child.id();
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "owned v2 stdin was not piped".to_owned())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "owned v2 stdout was not piped".to_owned())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "owned v2 stderr was not piped".to_owned())?;
    let stderr_thread = start_drain(stderr);
    let mut writer = Writer::new(stdin);
    let mut reader = StreamingPeekableIter::new(stdout, &[], false);
    let mut wire = Vec::new();
    let protocol = (|| -> Result<(Vec<u8>, Vec<u8>), String> {
        write_packet_list(&mut writer, &[b"git-filter-client\n", b"version=2\n"])?;
        let server = read_packet_list(&mut reader, &mut wire)?;
        assert_packets(
            &server,
            &[b"git-filter-server\n", b"version=2\n"],
            "v2 server greeting",
        )?;
        write_packet_list(
            &mut writer,
            &[b"capability=clean\n", b"capability=smudge\n"],
        )?;
        let capabilities = read_packet_list(&mut reader, &mut wire)?;
        assert_packets(
            &capabilities,
            &[b"capability=clean\n", b"capability=smudge\n"],
            "v2 capabilities",
        )?;

        let mut outputs = Vec::new();
        for (command, content, expected) in [
            ("clean", b"WORK:hello \xc3\xa9\n".as_slice(), expected_clean),
            ("smudge", CANONICAL, expected_smudge),
        ] {
            let command_header = format!("command={command}\n");
            write_packet_list(
                &mut writer,
                &[command_header.as_bytes(), b"pathname=tracked.txt\n"],
            )?;
            write_packet_list(&mut writer, &[content])?;
            let status = read_packet_list(&mut reader, &mut wire)?;
            assert_packets(&status, &[b"status=success\n"], "v2 success status")?;
            let body = read_packet_list(&mut reader, &mut wire)?;
            assert_packets(&body, &[expected], "v2 content")?;
            let trailing = read_packet_list(&mut reader, &mut wire)?;
            if !trailing.is_empty() {
                return Err(format!(
                    "v2 trailing status list was not empty: {trailing:?}"
                ));
            }
            outputs.push(body[0].clone());
        }
        Ok((outputs.remove(0), outputs.remove(0)))
    })();
    drop(writer);
    let stdout_thread = start_drain(reader.into_inner());
    let wait_result = child
        .wait_with_output()
        .map_err(|error| format!("wait/reap owned v2 process: {error}"));
    let stdout_tail = join_drain(stdout_thread, "v2 stdout");
    let stderr_bytes = join_drain(stderr_thread, "v2 stderr");
    let (clean, smudge) = protocol?;
    let output = wait_result?;
    let stdout_tail = stdout_tail?;
    let stderr_bytes = stderr_bytes?;
    if !output.status.success() {
        return Err(format!(
            "owned v2 process exited unsuccessfully: {:?}",
            output.status.code()
        ));
    }
    if !stdout_tail.is_empty() {
        return Err(format!(
            "unexpected v2 bytes after final flush: {}",
            hex(&stdout_tail)
        ));
    }
    if clean != expected_clean || smudge != expected_smudge {
        return Err("v2 result bytes differ from qualified frozen forms".to_owned());
    }
    let stderr = String::from_utf8(stderr_bytes)
        .map_err(|error| format!("owned v2 stderr is not UTF-8: {error}"))?;
    let diagnostic = parse_diagnostic(
        stderr
            .lines()
            .next()
            .ok_or_else(|| "owned v2 emitted no diagnostic".to_owned())?,
    )?;
    assert_diagnostic(&diagnostic, fixture, "process")?;
    let record = json!({
        "prepared": prepared,
        "mode": "process",
        "pid": pid,
        "exitCode": output.status.code(),
        "success": output.status.success(),
        "stdoutHex": hex(&wire),
        "stderr": stderr,
        "completeProtocolOutput": true,
    });
    Ok(json!({
        "record": record,
        "diagnostic": diagnostic,
        "client": {
            "wire": "gix-packetline blocking_io Writer/StreamingPeekableIter",
            "sameProcessCleanHex": hex(&clean),
            "sameProcessSmudgeHex": hex(&smudge),
            "matchedQualifiedFrozenForms": true,
            "trailingStatusFlushObserved": true,
        },
        "receipt": {
            "pid": pid,
            "exited": true,
            "reaped": true,
            "exitCode": output.status.code(),
            "stdoutEof": true,
            "stderrEof": true,
            "windowsPrivateJobConsumed": cfg!(windows),
        }
    }))
}

fn reap_bad_greeting(mut child: SpawnedChild) -> Result<(ExitStatus, bool), String> {
    let live = child
        .try_wait()
        .map_err(|error| format!("check bad-greeting root status: {error}"))?
        .is_none();
    if live {
        child
            .kill()
            .map_err(|error| format!("kill live bad-greeting root: {error}"))?;
    }
    let status = child
        .wait()
        .map_err(|error| format!("wait/reap bad-greeting root: {error}"))?;
    #[cfg(windows)]
    {
        let output = child
            .wait_with_output()
            .map_err(|error| format!("consume Windows private Job after bad greeting: {error}"))?;
        if output.status.code() != status.code() {
            return Err(format!(
                "bad-greeting root status changed while consuming Job: {:?} vs {:?}",
                status.code(),
                output.status.code()
            ));
        }
    }
    #[cfg(not(windows))]
    drop(child);
    Ok((status, live))
}

fn run_bad_greeting(
    node: &Path,
    helper: &Path,
    fixture: &DisposableFixture,
    descendant: bool,
) -> Result<Value, String> {
    let mode = if descendant {
        "badhello-descendant"
    } else {
        "badhello"
    };
    let (mut child, prepared) = spawn_adapter(node, helper, fixture, mode)?;
    let pid = child.id();
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "bad-greeting stdin was not piped".to_owned())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "bad-greeting stdout was not piped".to_owned())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "bad-greeting stderr was not piped".to_owned())?;
    let stderr_lines = start_stderr_lines(stderr);
    let mut writer = Writer::new(stdin);
    let mut reader = StreamingPeekableIter::new(stdout, &[], false);
    let mut wire = Vec::new();
    let first_line = receive_stderr_line(&stderr_lines)?;
    let first_diagnostic = parse_diagnostic(&first_line)?;
    assert_diagnostic(&first_diagnostic, fixture, mode)?;
    let mut ready_pid = None;
    if descendant {
        loop {
            let line = receive_stderr_line(&stderr_lines)?;
            let value = parse_diagnostic(&line)?;
            if let Some(ready) = value["descendantReady"].as_u64() {
                if ready == 0 {
                    return Err(format!("invalid IPC-ready descendant PID: {value}"));
                }
                ready_pid = Some(ready);
                break;
            }
            if value["mode"] == "watch-grandchild" {
                assert_diagnostic(&value, fixture, "watch-grandchild")?;
            } else {
                return Err(format!("unexpected descendant stderr event: {value}"));
            }
        }
    }
    let protocol = (|| -> Result<String, String> {
        write_packet_list(&mut writer, &[b"git-filter-client\n", b"version=2\n"])?;
        let greeting = read_packet_list(&mut reader, &mut wire)?;
        assert_packets(
            &greeting,
            &[b"git-filter-wrong\n", b"version=2\n"],
            "bad-server-greeting",
        )?;
        Ok("bad-server-greeting".to_owned())
    })();
    drop(writer);
    let stdout_thread = start_drain(reader.into_inner());
    let (status, live_root_killed) = reap_bad_greeting(child)?;
    let stdout_tail = join_drain(stdout_thread, "bad-greeting stdout")?;
    let stderr_bytes = join_stderr_lines(stderr_lines)?;
    let protocol_identity = protocol?;
    let stdout_eof = true;
    let stderr_eof = true;
    let mut full_stdout = wire;
    full_stdout.extend_from_slice(&stdout_tail);
    let stderr_text = String::from_utf8(stderr_bytes)
        .map_err(|error| format!("bad-greeting stderr is not UTF-8: {error}"))?;
    if !stdout_tail.is_empty() {
        return Err(format!(
            "unexpected stdout after bad greeting: {}",
            hex(&stdout_tail)
        ));
    }
    if !stdout_eof || !stderr_eof {
        return Err("bad-greeting process pipes did not reach EOF".to_owned());
    }
    let record = json!({
        "prepared": prepared,
        "mode": mode,
        "pid": pid,
        "protocolErrorIdentity": protocol_identity,
        "exitCode": status.code(),
        "success": status.success(),
        "stdoutHex": hex(&full_stdout),
        "stderr": stderr_text,
        "stderrDiagnosticsComplete": true,
    });
    Ok(json!({
        "record": record,
        "diagnostic": first_diagnostic,
        "descendantReadyPid": ready_pid,
        "receipt": {
            "pid": pid,
            "exited": true,
            "reaped": true,
            "exitCode": status.code(),
            "liveRootWasKilled": live_root_killed,
            "stdoutEof": stdout_eof,
            "stderrEof": stderr_eof,
            "windowsPrivateJobConsumed": cfg!(windows),
            "descendantIPCReadyBeforeGreeting": descendant,
        }
    }))
}

fn utf16(value: &str, big_endian: bool, bom: bool) -> Vec<u8> {
    let mut bytes = match (bom, big_endian) {
        (true, true) => vec![0xfe, 0xff],
        (true, false) => vec![0xff, 0xfe],
        _ => Vec::new(),
    };
    for unit in value.encode_utf16() {
        bytes.extend(if big_endian {
            unit.to_be_bytes()
        } else {
            unit.to_le_bytes()
        });
    }
    bytes
}

fn sdk_utf16_forms(
    label: &str,
    worktree: &[u8],
    expected_bom: Option<&[u8; 2]>,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let content = match expected_bom {
        Some(bom) => {
            if !worktree.starts_with(bom) {
                return Err(format!("expected explicit UTF-16 BOM {}", hex(bom)));
            }
            &worktree[2..]
        }
        None => {
            if worktree.starts_with(&[0xfe, 0xff]) || worktree.starts_with(&[0xff, 0xfe]) {
                return Err("unexpected UTF-16 BOM for explicit endian label".to_owned());
            }
            worktree
        }
    };
    let encoding = gix_filter::worktree::encoding::for_label(label)
        .map_err(|error| format!("SDK encoding label {label}: {error}"))?;
    let mut clean = Vec::new();
    gix_filter::worktree::encode_to_git(
        content,
        encoding,
        &mut clean,
        gix_filter::worktree::encode_to_git::RoundTripCheck::Skip,
    )
    .map_err(|error| format!("SDK strict UTF-16 decode {label}: {error}"))?;
    let utf8 = std::str::from_utf8(&clean)
        .map_err(|error| format!("SDK UTF-16 decode did not yield strict UTF-8: {error}"))?;
    let big_endian = match label {
        "UTF-16LE" => false,
        "UTF-16BE" => true,
        _ => return Err(format!("unsupported explicit UTF-16 label: {label}")),
    };
    let smudge = utf16(utf8, big_endian, expected_bom.is_some());
    if smudge != worktree {
        return Err(format!(
            "native UTF-16 roundtrip changed the input: {label}"
        ));
    }
    Ok((clean, smudge))
}

fn check_reference_bytes(forms: &Value, clean: &[u8], smudge: &[u8]) -> Result<(), String> {
    for (direction, expected) in [("clean", clean), ("smudge", smudge)] {
        if forms[direction]["ok"] != true || forms[direction]["hex"] != hex(expected) {
            return Err(format!(
                "frozen {direction} bytes do not qualify the test form: {}",
                forms[direction]
            ));
        }
    }
    Ok(())
}

fn oracle_unchanged(before: &Value) -> Result<Value, String> {
    let after = pinned_oracle_evidence(
        &verify_frozen_oracle().map_err(|error| format!("reverify frozen oracle: {error}"))?,
    );
    if &after != before {
        return Err(format!(
            "frozen oracle seal changed: before={before} after={after}"
        ));
    }
    Ok(after)
}

fn case_platform_coverage() -> Value {
    if cfg!(windows) {
        json!({
            "windowsDescendantProof": "separate badhello-descendant case is executed",
            "unixDescendantProof": "not claimed"
        })
    } else {
        json!({
            "windowsDescendantProof": "not executed because target is not Windows; no proof claimed",
            "unixDescendantProof": "not claimed"
        })
    }
}

fn run_case<F>(name: &str, run: F) -> Result<(), String>
where
    F: FnOnce(&DisposableFixture) -> Result<Value, String>,
{
    let mut fixture = DisposableFixture::new(true);
    let result = run(&fixture);
    let cleanup = fixture.cleanup();
    match (result, cleanup) {
        (Ok(mut evidence), Ok(())) => {
            evidence["case"] = json!(name);
            evidence["cleanup"] = json!({"explicitCleanup": true, "success": true});
            evidence["platformCoverage"] = case_platform_coverage();
            println!("FILTER_SDK_FEASIBILITY={evidence}");
            Ok(())
        }
        (Err(error), Ok(())) => {
            println!(
                "FILTER_SDK_FEASIBILITY={}",
                json!({
                    "case": name,
                    "matched": false,
                    "error": error,
                    "cleanup": {"explicitCleanup": true, "success": true},
                    "platformCoverage": case_platform_coverage(),
                })
            );
            Err(format!("{name}: {error}"))
        }
        (Ok(evidence), Err(cleanup_error)) => {
            println!(
                "FILTER_SDK_FEASIBILITY={}",
                json!({
                    "case": name,
                    "matched": false,
                    "evidence": evidence,
                    "cleanup": {"explicitCleanup": true, "success": false, "error": cleanup_error},
                    "platformCoverage": case_platform_coverage(),
                })
            );
            Err(format!("{name}: fixture cleanup failed: {cleanup_error}"))
        }
        (Err(error), Err(cleanup_error)) => {
            println!(
                "FILTER_SDK_FEASIBILITY={}",
                json!({
                    "case": name,
                    "matched": false,
                    "error": error,
                    "cleanup": {"explicitCleanup": true, "success": false, "error": cleanup_error},
                    "platformCoverage": case_platform_coverage(),
                })
            );
            Err(format!("{name}: {error}; cleanup failed: {cleanup_error}"))
        }
    }
}

fn encoding_case(
    fixture: &DisposableFixture,
    oracle: &VerifiedOracle,
    seal: &Value,
    attribute_encoding: &str,
    sdk_encoding: &str,
    big_endian: bool,
    bom: bool,
) -> Result<Value, String> {
    let node = resolve_node(fixture)?;
    let helper = node_helper()?;
    let worktree = utf16("hello \u{e9}\n", big_endian, bom);
    let attributes =
        format!("tracked.txt text eol=lf working-tree-encoding={attribute_encoding}\n");
    let seeded = seed_origin(fixture, &attributes, CANONICAL, &worktree, None)?;
    let before = snapshot_origin(fixture);
    let (reference_record, reference) =
        reference_forms(fixture, &node, oracle, &seeded, &worktree)?;
    check_reference_bytes(&reference, CANONICAL, &worktree)?;
    let bom_bytes = if bom { Some([0xfe, 0xff]) } else { None };
    let (native_clean, native_smudge) =
        sdk_utf16_forms(sdk_encoding, &worktree, bom_bytes.as_ref())?;
    let reference_clean = decode_hex(
        reference["clean"]["hex"]
            .as_str()
            .ok_or_else(|| "frozen clean form omitted hex".to_owned())?,
    )?;
    let reference_smudge = decode_hex(
        reference["smudge"]["hex"]
            .as_str()
            .ok_or_else(|| "frozen smudge form omitted hex".to_owned())?,
    )?;
    if native_clean != reference_clean || native_smudge != reference_smudge {
        return Err(format!(
            "SDK encoding bytes differ from frozen reference: native-clean={} native-smudge={} reference={reference}",
            hex(&native_clean),
            hex(&native_smudge)
        ));
    }
    let ownership_probe = run_oneshot(&node.executable, &helper, fixture, "clean", &[])?;
    if !ownership_probe.output.status.success() || !ownership_probe.output.stdout.is_empty() {
        return Err(format!(
            "owned encoding-case process probe failed: {}",
            ownership_probe.record
        ));
    }
    let protected = protected_evidence(fixture, &seeded, &before)?;
    let oracle_after = oracle_unchanged(seal)?;
    Ok(json!({
        "commands": {
            "nodeResolution": node.record,
            "frozenReference": reference_record,
            "ownedEnvironmentProbe": ownership_probe.record,
        },
        "reference": reference,
        "native": {
            "encoding": sdk_encoding,
            "explicitBomValidation": if bom { "required FE FF and decoded explicit UTF-16BE payload" } else { "rejected either UTF-16 BOM" },
            "cleanHex": hex(&native_clean),
            "smudgeHex": hex(&native_smudge),
            "matchedFrozenReferenceBytes": true,
        },
        "ownedDiagnostics": ownership_probe.diagnostic,
        "receipt": {
            "pid": ownership_probe.record["pid"],
            "exited": true,
            "reaped": true,
            "exitCode": ownership_probe.output.status.code(),
            "stdoutEof": true,
            "stderrEof": true,
        },
        "protected": protected,
        "oracleBefore": seal,
        "oracleAfter": oracle_after,
    }))
}

fn decode_hex(value: &str) -> Result<Vec<u8>, String> {
    if !value.len().is_multiple_of(2) {
        return Err(format!("hex value has odd length: {value}"));
    }
    let (pairs, _) = value.as_bytes().as_chunks::<2>();
    pairs
        .iter()
        .map(|pair| {
            let pair = std::str::from_utf8(pair)
                .map_err(|error| format!("invalid hex characters: {error}"))?;
            u8::from_str_radix(pair, 16).map_err(|error| format!("invalid hex value: {error}"))
        })
        .collect()
}

fn oneshot_case(
    fixture: &DisposableFixture,
    seal: &Value,
    name: &str,
    mode: &str,
) -> Result<Value, String> {
    let node = resolve_node(fixture)?;
    let helper = node_helper()?;
    let worktree = if mode == "clean" {
        [b"WORK:".as_slice(), CANONICAL].concat()
    } else {
        CANONICAL.to_vec()
    };
    let attributes = "tracked.txt filter=owned\n";
    let root = portable_canonical(&fixture.cwd)?;
    let filter = FilterCommands {
        clean: Some(owned_command(&node.executable, &helper, &root, "clean")),
        smudge: Some(owned_command(
            &node.executable,
            &helper,
            &root,
            if mode == "nonzero" { "fail" } else { "smudge" },
        )),
        process: None,
    };
    let seeded = seed_origin(fixture, attributes, CANONICAL, &worktree, Some(filter))?;
    let before = snapshot_origin(fixture);
    let (actual_mode, input, expected, expected_status) = match mode {
        "clean" => ("clean", worktree.as_slice(), CANONICAL, 0),
        "smudge" => ("smudge", CANONICAL, b"WORK:hello \xc3\xa9\n".as_slice(), 0),
        "nonzero" => ("fail", CANONICAL, b"".as_slice(), 23),
        _ => return Err(format!("unknown one-shot case {mode}")),
    };
    let output = run_oneshot(&node.executable, &helper, fixture, actual_mode, input)?;
    if output.output.status.code() != Some(expected_status) {
        return Err(format!(
            "{name} exit status mismatch: {:?}",
            output.output.status.code()
        ));
    }
    if output.output.stdout != expected {
        return Err(format!(
            "{name} complete stdout mismatch: expected={} actual={}",
            hex(expected),
            hex(&output.output.stdout)
        ));
    }
    if mode == "nonzero" {
        if !output
            .output
            .stderr
            .ends_with(b"\nowned required filter failed")
        {
            return Err(format!(
                "nonzero case controlled stderr mismatch: {}",
                output.record
            ));
        }
    } else if output.output.status.success()
        && (output.output.stderr.last() != Some(&b'\n')
            || output
                .output
                .stderr
                .iter()
                .filter(|byte| **byte == b'\n')
                .count()
                != 1)
    {
        return Err(format!(
            "one-shot diagnostic stderr mismatch: {}",
            output.record
        ));
    }
    let protected = protected_evidence(fixture, &seeded, &before)?;
    let oracle_after = oracle_unchanged(seal)?;
    Ok(json!({
        "commands": {
            "nodeResolution": node.record,
            "adapter": output.record,
        },
        "native": {
            "mode": actual_mode,
            "outputHex": hex(&output.output.stdout),
            "expectedHex": hex(expected),
            "matched": true,
            "controlledFailureStderrExactSuffix": mode == "nonzero",
        },
        "ownedDiagnostics": output.diagnostic,
        "receipt": {
            "pid": output.record["pid"],
            "exited": true,
            "reaped": true,
            "exitCode": output.output.status.code(),
            "stdoutEof": true,
            "stderrEof": true,
        },
        "protected": protected,
        "oracleBefore": seal,
        "oracleAfter": oracle_after,
        "referenceApplicability": if name == "clean" || name == "smudge" {
            "canonical bytes are fixed by the task fixture"
        } else {
            "controlled nonzero failure has no successful reference form"
        },
        "oraclePinned": behavior_parity::FROZEN_REFERENCE_COMMIT,
    }))
}

fn v2_case(
    fixture: &DisposableFixture,
    oracle: &VerifiedOracle,
    seal: &Value,
) -> Result<Value, String> {
    let node = resolve_node(fixture)?;
    let helper = node_helper()?;
    let reference_helper = immutable_helper()?;
    let root = portable_canonical(&fixture.cwd)?;
    let worktree = [b"WORK:".as_slice(), CANONICAL].concat();
    let filter = FilterCommands {
        clean: None,
        smudge: None,
        process: Some(owned_command(&node.executable, &helper, &root, "process")),
    };
    let seeded = seed_origin(
        fixture,
        "tracked.txt filter=owned\n",
        CANONICAL,
        &worktree,
        Some(filter),
    )?;
    let before = snapshot_origin(fixture);
    let qualified_process = reference_process_command(&node.executable, &reference_helper);
    let mut repository = Repository::open(&fixture.cwd)
        .map_err(|error| format!("reopen v2 fixture for reference setup: {error}"))?;
    {
        let mut config = repository
            .config()
            .map_err(|error| format!("open v2 reference config: {error}"))?;
        config
            .set_str("filter.owned.process", &qualified_process)
            .map_err(|error| format!("set immutable reference process helper: {error}"))?;
    }
    let config_before_reference = fs::read(&seeded.config_path)
        .map_err(|error| format!("snapshot v2 reference config: {error}"))?;
    drop(repository);
    let (reference_record, forms) = reference_forms(fixture, &node, oracle, &seeded, &worktree)?;
    check_reference_bytes(&forms, CANONICAL, &worktree)?;
    if fs::read(&seeded.config_path)
        .map_err(|error| format!("read v2 reference config after operation: {error}"))?
        != config_before_reference
    {
        return Err("frozen reference changed owned v2 Git config".to_owned());
    }

    repository = Repository::open(&fixture.cwd)
        .map_err(|error| format!("reopen v2 fixture for adapter config: {error}"))?;
    {
        let mut config = repository
            .config()
            .map_err(|error| format!("open v2 adapter config: {error}"))?;
        config
            .set_str(
                "filter.owned.process",
                &owned_command(&node.executable, &helper, &root, "process"),
            )
            .map_err(|error| format!("restore owned v2 adapter command: {error}"))?;
    }
    let config_before_adapter = fs::read(&seeded.config_path)
        .map_err(|error| format!("snapshot v2 adapter config: {error}"))?;
    drop(repository);
    let expected_clean = decode_hex(
        forms["clean"]["hex"]
            .as_str()
            .ok_or_else(|| "frozen v2 clean hex missing".to_owned())?,
    )?;
    let expected_smudge = decode_hex(
        forms["smudge"]["hex"]
            .as_str()
            .ok_or_else(|| "frozen v2 smudge hex missing".to_owned())?,
    )?;
    let adapter = run_v2(
        &node.executable,
        &helper,
        fixture,
        &expected_clean,
        &expected_smudge,
    )?;
    if fs::read(&seeded.config_path)
        .map_err(|error| format!("read v2 adapter config after operation: {error}"))?
        != config_before_adapter
    {
        return Err("owned v2 adapter changed its Git config".to_owned());
    }
    let protected = protected_evidence(fixture, &seeded, &before)?;
    let oracle_after = oracle_unchanged(seal)?;
    Ok(json!({
        "commands": {
            "nodeResolution": node.record,
            "frozenReference": reference_record,
            "adapter": adapter["record"],
        },
        "reference": forms,
        "native": adapter["client"],
        "ownedDiagnostics": adapter["diagnostic"],
        "receipt": adapter["receipt"],
        "protected": protected,
        "oracleBefore": seal,
        "oracleAfter": oracle_after,
        "referenceConfigWasIntentionallySeededAndPreserved": true,
    }))
}

fn bad_greeting_case(
    fixture: &DisposableFixture,
    seal: &Value,
    descendant: bool,
) -> Result<Value, String> {
    let node = resolve_node(fixture)?;
    let helper = node_helper()?;
    let root = portable_canonical(&fixture.cwd)?;
    let mode = if descendant {
        "badhello-descendant"
    } else {
        "badhello"
    };
    let filter = FilterCommands {
        clean: None,
        smudge: None,
        process: Some(owned_command(&node.executable, &helper, &root, mode)),
    };
    let seeded = seed_origin(
        fixture,
        "tracked.txt filter=owned\n",
        CANONICAL,
        CANONICAL,
        Some(filter),
    )?;
    let before = snapshot_origin(fixture);
    let adapter = run_bad_greeting(&node.executable, &helper, fixture, descendant)?;
    if adapter["record"]["protocolErrorIdentity"] != "bad-server-greeting" {
        return Err(format!("bad greeting identity missing: {adapter}"));
    }
    if descendant && adapter["descendantReadyPid"].as_u64().unwrap_or(0) == 0 {
        return Err(format!(
            "descendant IPC readiness was not qualified: {adapter}"
        ));
    }
    let protected = protected_evidence(fixture, &seeded, &before)?;
    let oracle_after = oracle_unchanged(seal)?;
    Ok(json!({
        "commands": {
            "nodeResolution": node.record,
            "adapter": adapter["record"],
        },
        "native": {
            "errorIdentity": "bad-server-greeting",
            "matched": true,
        },
        "ownedDiagnostics": adapter["diagnostic"],
        "receipt": adapter["receipt"],
        "protected": protected,
        "oracleBefore": seal,
        "oracleAfter": oracle_after,
    }))
}

#[test]
fn owned_sdk_filter_adapter_has_exact_forms_and_reaped_failures() -> Result<(), String> {
    let oracle =
        verify_frozen_oracle().map_err(|error| format!("frozen oracle preflight: {error}"))?;
    let seal = pinned_oracle_evidence(&oracle);
    let mut case_count = 0usize;

    run_case("utf16le", |fixture| {
        encoding_case(
            fixture, &oracle, &seal, "UTF-16LE", "UTF-16LE", false, false,
        )
    })?;
    case_count += 1;
    run_case("utf16be", |fixture| {
        encoding_case(fixture, &oracle, &seal, "UTF-16BE", "UTF-16BE", true, false)
    })?;
    case_count += 1;
    run_case("utf16bom", |fixture| {
        encoding_case(fixture, &oracle, &seal, "UTF-16", "UTF-16BE", true, true)
    })?;
    case_count += 1;

    run_case("oneshot-smudge", |fixture| {
        oneshot_case(fixture, &seal, "smudge", "smudge")
    })?;
    case_count += 1;
    run_case("oneshot-clean", |fixture| {
        oneshot_case(fixture, &seal, "clean", "clean")
    })?;
    case_count += 1;
    run_case("oneshot-nonzero", |fixture| {
        oneshot_case(fixture, &seal, "nonzero", "nonzero")
    })?;
    case_count += 1;
    run_case("process-v2", |fixture| v2_case(fixture, &oracle, &seal))?;
    case_count += 1;
    run_case("badhello", |fixture| {
        bad_greeting_case(fixture, &seal, false)
    })?;
    case_count += 1;
    #[cfg(windows)]
    {
        run_case("badhello-descendant", |fixture| {
            bad_greeting_case(fixture, &seal, true)
        })?;
        case_count += 1;
    }

    let expected_count = if cfg!(windows) { 9 } else { 8 };
    if case_count != expected_count {
        return Err(format!(
            "qualifying case count mismatch: got {case_count}, expected {expected_count}"
        ));
    }
    let after = pinned_oracle_evidence(
        &verify_frozen_oracle().map_err(|error| format!("frozen oracle final check: {error}"))?,
    );
    if after != seal {
        return Err(format!(
            "frozen oracle changed: before={seal} after={after}"
        ));
    }
    Ok(())
}
