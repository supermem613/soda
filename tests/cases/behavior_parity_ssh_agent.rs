// Windows sshd.exe resolves remote commands through cmd.exe /c, which opens and steals focus.
#![cfg(not(windows))]

use crate::behavior_parity;
use crate::ssh_owned_endpoint;
use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime,
    DisposableFixture, OriginSnapshot, VerifiedOracle,
};
use git2::{Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use ssh_owned_endpoint::{helper, pageant_absent, ssh_tool, success, Endpoint};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread::{self, JoinHandle};

struct Agent {
    child: Child,
    input: Option<ChildStdin>,
    drain: Option<JoinHandle<Vec<String>>>,
    active: bool,
    pipe: String,
    log: PathBuf,
    ready: Value,
}

impl Agent {
    fn start(fixture: &DisposableFixture, mode: &str) -> Self {
        let id = uuid::Uuid::new_v4();
        let pipe = format!(r"\\.\pipe\soda-g6-agent-{id}");
        let log = fixture.home.join(".ssh").join(format!("agent-{id}.ndjson"));
        let mut agent_command = Command::new("node");
        agent_command
            .arg(helper())
            .arg(&fixture.home)
            .arg(&pipe)
            .arg(mode)
            .arg(&log)
            .current_dir(&fixture.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::ssh_owned_endpoint::hide_console(&mut agent_command);
        let mut child = agent_command
            .spawn()
            .expect("SSH_AGENT_SETUP: start owned agent");
        let input = child.stdin.take().expect("owned agent stdin");
        let stdout = child.stdout.take().expect("owned agent stdout");
        let stderr = child.stderr.take().expect("owned agent stderr");
        let drain = thread::spawn(move || {
            BufReader::new(stderr)
                .lines()
                .map(|line| line.expect("owned agent stderr"))
                .collect()
        });
        let mut agent = Self {
            child,
            input: Some(input),
            drain: Some(drain),
            active: true,
            pipe,
            log,
            ready: Value::Null,
        };
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        assert_ne!(
            reader.read_line(&mut line).expect("owned agent readiness"),
            0,
            "SSH_AGENT_SETUP: owned agent exited before readiness"
        );
        agent.ready = serde_json::from_str(&line).expect("owned agent readiness JSON");
        assert_eq!(agent.ready["ready"], true);
        assert_eq!(agent.ready["pipe"], agent.pipe);
        assert_eq!(agent.ready["pageantAbsent"], true);
        agent
    }

    fn rows(&self) -> Vec<Value> {
        fs::read_to_string(&self.log)
            .expect("owned agent log")
            .lines()
            .map(|line| serde_json::from_str(line).expect("agent log JSON"))
            .collect()
    }

    fn stop(&mut self) -> Value {
        drop(self.input.take());
        let wait = self.child.wait().expect("owned agent shutdown");
        self.active = false;
        let stderr = self
            .drain
            .take()
            .expect("owned agent stderr reader")
            .join()
            .expect("owned agent stderr completion");
        assert!(
            wait.success(),
            "SSH_AGENT_SETUP: agent shutdown: {stderr:?}"
        );
        json!({"exitCode": wait.code(), "stderr": stderr})
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        if self.active {
            let kill = self.child.kill();
            let wait = self.child.wait();
            let stderr = self.drain.take().map(|drain| drain.join());
            eprintln!("SSH_AGENT_SETUP: agent unwind cleanup: {kill:?} {wait:?} {stderr:?}");
        }
    }
}

fn run_agent(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    template: &CommandRecord,
    agent: &Agent,
) -> CommandRecord {
    pageant_absent();
    let owned = fs::canonicalize(fixture.home.parent().expect("owned root")).expect("owned root");
    let cwd = fs::canonicalize(&fixture.cwd).expect("owned cwd");
    assert!(
        cwd.starts_with(owned),
        "SSH_AGENT_SETUP: public cwd must be owned"
    );
    let (executable, args) = match runtime {
        ControlRuntime::Native => (
            PathBuf::from(env!("CARGO_BIN_EXE_sd")),
            vec![
                "--home".to_owned(),
                fixture.home.to_string_lossy().into_owned(),
                "pull".to_owned(),
                "-e".to_owned(),
            ],
        ),
        ControlRuntime::Oracle => (
            PathBuf::from("node"),
            vec![
                oracle
                    .entrypoint
                    .to_str()
                    .expect("UTF-8 oracle path")
                    .to_owned(),
                "pull".to_owned(),
                "-e".to_owned(),
            ],
        ),
    };
    let mut environment_overrides = template.environment_overrides.clone();
    environment_overrides.insert("SSH_AUTH_SOCK".to_owned(), agent.pipe.clone());
    for name in ["GIT_SSH", "GIT_SSH_COMMAND"] {
        environment_overrides.insert(name.to_owned(), "<removed>".to_owned());
    }
    if matches!(runtime, ControlRuntime::Oracle) {
        // The reference Git's bundled client uses a different agent transport.
        // Pin the qualified Windows client, never a native product fallback.
        environment_overrides.insert(
            "GIT_SSH_COMMAND".to_owned(),
            format!(
                "\"{}\" -F \"{}\" -o BatchMode=yes",
                ssh_tool("ssh").display(),
                fixture.home.join(".ssh").join("config").display(),
            ),
        );
        environment_overrides.insert("GIT_SSH_VARIANT".to_owned(), "ssh".to_owned());
    }
    let mut command = Command::new(&executable);
    command.current_dir(&fixture.cwd).args(&args);
    crate::ssh_owned_endpoint::hide_console(&mut command);
    for (name, value) in &environment_overrides {
        if value == "<removed>" {
            command.env_remove(name);
        } else {
            command.env(name, value);
        }
    }
    let output = command
        .output()
        .expect("SSH_AGENT_SETUP: public agent command");
    pageant_absent();
    CommandRecord {
        runtime: match runtime {
            ControlRuntime::Native => "native",
            ControlRuntime::Oracle => "oracle",
        },
        command: "ssh-agent",
        executable: executable.to_string_lossy().into_owned(),
        args,
        cwd: fixture.cwd.to_str().expect("UTF-8 cwd").to_owned(),
        environment_overrides,
        exit_code: output.status.code(),
        success: output.status.success(),
        stdout: String::from_utf8(output.stdout).expect("UTF-8 public stdout"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8 public stderr"),
    }
}

fn protected(before: &OriginSnapshot, after: &OriginSnapshot, tip: Oid, fetched: bool) -> bool {
    let mut expected = before.clone();
    let mut actual = after.clone();
    if fetched {
        expected
            .refs
            .insert("refs/remotes/origin/main".to_owned(), Some(tip.to_string()));
    }
    let lock = ".sd/worktrees/main/carry-guard/.lock";
    if expected.worktree.get(lock) != actual.worktree.get(lock) {
        if actual.worktree.get(lock).and_then(|state| state.bytes()) != Some(b"".as_slice())
            || expected
                .worktree
                .get(lock)
                .is_some_and(|state| state.bytes() != Some(b"".as_slice()))
        {
            return false;
        }
        expected.worktree.remove(lock);
        actual.worktree.remove(lock);
    }
    for (path, field) in [
        (".sd/meta.json", "lastUsed"),
        (".sd/worktrees/main/state.json", "lastReconcileAt"),
    ] {
        if expected.worktree.get(path) != actual.worktree.get(path) {
            if !expected.worktree.contains_key(path) || !actual.worktree.contains_key(path) {
                return false;
            }
            let parse = |snapshot: &OriginSnapshot| {
                serde_json::from_slice::<Value>(
                    snapshot.worktree[path].bytes().expect("diagnostic JSON"),
                )
                .expect("diagnostic JSON")
            };
            let mut old = parse(before);
            let mut new = parse(after);
            old.as_object_mut()
                .expect("diagnostic object")
                .remove(field);
            new.as_object_mut()
                .expect("diagnostic object")
                .remove(field);
            if old != new {
                return false;
            }
        }
        expected.worktree.remove(path);
        actual.worktree.remove(path);
    }
    expected.worktree.remove(".sd/journal/0000000001.ndjson");
    actual.worktree.remove(".sd/journal/0000000001.ndjson");
    expected == actual
}

fn journal_valid(before: &OriginSnapshot, after: &OriginSnapshot, result: &CommandRecord) -> bool {
    let path = ".sd/journal/0000000001.ndjson";
    let old = before.worktree[path].bytes().expect("existing journal");
    let new = after.worktree[path].bytes().expect("updated journal");
    if !new.starts_with(old) {
        return false;
    }
    let rows = new[old.len()..]
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice::<Value>(line).expect("journal JSON"))
        .collect::<Vec<_>>();
    if rows.len() != 2 {
        return false;
    }
    let begin = &rows[0];
    let end = &rows[1];
    begin["v"] == 1
        && end["v"] == 1
        && begin["type"] == "begin"
        && begin["command"] == "pull"
        && begin["argv"] == json!(["pull", "-e"])
        && begin["cwd"] == result.cwd
        && begin["eventId"]
            .as_str()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        && end["eventId"] == begin["eventId"]
        && end["type"] == "end"
        && end["status"] == if result.success { "ok" } else { "error" }
        && end["exitCode"] == json!(result.exit_code)
}

fn refs(bare: &Path) -> BTreeMap<String, Option<String>> {
    Repository::open_bare(bare)
        .expect("owned bare repository")
        .references()
        .expect("owned remote refs")
        .map(|reference| {
            let reference = reference.expect("owned ref");
            (
                reference.name().expect("UTF-8 ref").to_owned(),
                reference.target().map(|oid| oid.to_string()),
            )
        })
        .collect()
}

fn configuration(fixture: &DisposableFixture, excluded: &[&Path]) -> BTreeMap<String, String> {
    let ssh = fixture.home.join(".ssh");
    let files = fs::read_dir(&ssh)
        .expect("owned SSH directory")
        .map(|entry| entry.expect("owned SSH entry").path());
    let mut hashes = BTreeMap::new();
    for path in files.chain(std::iter::once(fixture.cwd.join(".git").join("config"))) {
        if excluded.iter().any(|excluded| **excluded == path) {
            continue;
        }
        let bytes = fs::read(&path).expect("owned configuration bytes");
        let hash = Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        hashes.insert(path.to_string_lossy().into_owned(), hash);
    }
    hashes
}

fn same_owned_path(value: &Value, expected: &Path) -> bool {
    value.as_str().is_some_and(|value| {
        fs::canonicalize(value).expect("canonicalize owned service log path")
            == fs::canonicalize(expected).expect("canonicalize expected owned service path")
    })
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle, mode: &str) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let bare = fixture
        .home
        .parent()
        .expect("owned root")
        .join("remote.git");
    git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.cwd.to_str().expect("UTF-8 seed"), &bare)
        .expect("SSH_AGENT_SETUP: owned bare seed");
    let mut endpoint = Endpoint::start(&fixture, &bare);
    let repository = Repository::open(&fixture.cwd).expect("owned repository");
    repository
        .remote("origin", &endpoint.url())
        .expect("owned SSH remote");
    {
        let mut config = repository.config().expect("owned Git configuration");
        config
            .set_str("branch.main.remote", "origin")
            .expect("owned upstream");
        config
            .set_str("branch.main.merge", "refs/heads/main")
            .expect("owned merge ref");
    }
    let init = fixture.run(runtime, ControlCommand::Init, oracle);
    assert!(init.success, "SSH_AGENT_SETUP: init: {init:?}");
    let branch = fixture.run_public_at(
        runtime,
        "stream",
        &["stream".to_owned()],
        &fixture.cwd,
        oracle,
    );
    assert!(branch.success, "SSH_AGENT_SETUP: stream: {branch:?}");
    let base = repository
        .refname_to_id("refs/heads/main")
        .expect("owned base");
    let tip = {
        let remote = Repository::open_bare(&bare).expect("owned bare remote");
        let parent = remote.find_commit(base).expect("owned parent");
        let tree = parent.tree().expect("owned tree");
        let signature = Signature::new(
            "Marcus Markiewicz",
            "audit@example.invalid",
            &Time::new(1_700_000_020, 0),
        )
        .expect("owned signature");
        remote
            .commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                "Owned agent advance",
                &tree,
                &[&parent],
            )
            .expect("owned remote advance")
    };
    let mut probe = Agent::start(&fixture, "correct");
    pageant_absent();
    success(
        endpoint
            .probe(&fixture)
            .env("SSH_AUTH_SOCK", &probe.pipe)
            .arg(format!("{}@127.0.0.1", endpoint.username))
            .arg("probe")
            .output()
            .expect("owned correct-agent direct probe"),
        "correct-agent endpoint probe",
    );
    pageant_absent();
    let probe_rows = probe.rows();
    assert!(
        probe_rows.iter().any(|row| row["status"] == "signed"),
        "SSH_AGENT_SETUP: actual owned signature required"
    );
    let probe_stop = probe.stop();
    let mut agent = Agent::start(&fixture, mode);
    let excluded = [
        endpoint.log.as_path(),
        agent.log.as_path(),
        probe.log.as_path(),
    ];
    let configuration_before = configuration(&fixture, &excluded);
    let before = fixture.snapshot_origin();
    let remote_before = refs(&bare);
    let result = run_agent(&fixture, runtime, oracle, &init, &agent);
    let after = fixture.snapshot_origin();
    let remote_after = refs(&bare);
    let configuration_after = configuration(&fixture, &excluded);
    let rows = agent.rows();
    let requests = fs::read_to_string(&endpoint.log)
        .expect("owned endpoint requests")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("endpoint request JSON"))
        .collect::<Vec<_>>();
    let payload: Value = serde_json::from_str(&result.stdout).expect("public JSON envelope");
    let fetched = mode == "correct";
    let expected_data = json!([{
        "status": "fetched", "remote": "origin", "upstream": "origin/main",
        "fetched": tip.to_string(), "behind": 1,
        "worktreeUpdated": false, "published": false,
    }]);
    let identities = rows.iter().any(|row| row["status"] == "identities");
    let signed = rows.iter().any(|row| {
        row["status"] == "signed" && row["dataBytes"].as_u64().is_some_and(|bytes| bytes > 0)
    });
    let reason = payload["error"].as_str().unwrap_or("").to_lowercase();
    let requests_valid = requests.len() == if fetched { 4 } else { 2 }
        && requests[..2]
            == [
                json!({"request": "probe", "status": "authenticated"}),
                json!({"request": "probe", "status": "authenticated"}),
            ]
        && (!fetched
            || (same_owned_path(&requests[2]["bare"], &bare)
                && same_owned_path(&requests[2]["cwd"], &fixture.home)
                && requests[2]
                    == json!({
                        "request": "git-upload-pack '/remote.git'", "service": "upload-pack",
                        "bare": requests[2]["bare"], "cwd": requests[2]["cwd"], "status": "started",
                    })
                && requests[3]
                    == json!({
                        "request": "git-upload-pack '/remote.git'", "status": "finished", "code": 0, "signal": null,
                    })));
    let agent_valid = identities
        && (mode == "wrong-key" || signed)
        && rows
            .iter()
            .all(|row| row["fingerprint"] == agent.ready["fingerprint"]);
    let outcome_valid = if fetched {
        result.success && payload["data"] == expected_data
    } else {
        !result.success && (reason.contains("publickey") || reason.contains("authentication"))
    };
    let envelope_valid = payload["ok"] == result.success
        && payload["command"] == "pull"
        && payload["schemaVersion"] == 2
        && payload["timingMs"].as_u64().is_some();
    let state_protected = protected(&before, &after, tip, fetched)
        && remote_before == remote_after
        && configuration_before == configuration_after;
    let diagnostics_valid = journal_valid(&before, &after, &result);
    let agent_ready = agent.ready.clone();
    let agent_stop = agent.stop();
    let endpoint_stop = endpoint.stop();
    drop(agent);
    drop(probe);
    drop(endpoint);
    drop(repository);
    let cleanup = fixture.cleanup();
    let evidence = json!({
        "runtime": result.runtime, "mode": mode, "result": result,
        "before": before, "after": after, "remoteBefore": remote_before, "remoteAfter": remote_after,
        "configurationBefore": configuration_before, "configurationAfter": configuration_after,
        "agent": agent_valid, "agentReady": agent_ready, "agentRequests": rows,
        "probeRequests": probe_rows, "requests": requests, "requestsValid": requests_valid,
        "outcomeValid": outcome_valid, "envelopeValid": envelope_valid,
        "protected": state_protected, "diagnosticsValid": diagnostics_valid,
        "probeStop": probe_stop, "agentStop": agent_stop, "endpointStop": endpoint_stop, "cleanup": cleanup,
    });
    println!("SSH_AGENT_EVIDENCE={evidence}");
    assert!(cleanup.is_ok(), "SSH_AGENT_SETUP: owned fixture cleanup");
    evidence
}

#[test]
fn ssh_agent_matches_public_fetch() {
    let _ssh_guard = crate::ssh_test_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let oracle = verify_frozen_oracle().expect("frozen oracle verified");
    println!("ORACLE={}", pinned_oracle_evidence(&oracle));
    let mut frozen_failures = Vec::new();
    let mut native_failures = Vec::new();
    for mode in ["correct", "wrong-key", "wrong-signature"] {
        for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
            let evidence = measure(runtime, &oracle, mode);
            let valid = [
                "agent",
                "requestsValid",
                "outcomeValid",
                "envelopeValid",
                "protected",
                "diagnosticsValid",
            ]
            .iter()
            .all(|field| evidence[*field] == true);
            if !valid {
                let mismatch = json!({"runtime": evidence["runtime"], "mode": mode});
                match runtime {
                    ControlRuntime::Oracle => frozen_failures.push(mismatch),
                    ControlRuntime::Native => native_failures.push(mismatch),
                }
            }
        }
    }
    assert!(
        frozen_failures.is_empty(),
        "SSH_AGENT_SETUP: frozen qualifications: {frozen_failures:?}"
    );
    assert!(
        native_failures.is_empty(),
        "G6 public SSH agent mismatches: {native_failures:?}"
    );
}
