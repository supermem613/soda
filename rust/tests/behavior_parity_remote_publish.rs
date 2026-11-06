#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime,
    DisposableFixture, OriginSnapshot, VerifiedOracle,
};
use git2::{Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use tiny_http::{Header, Response, Server};

#[derive(Clone, Copy, Debug)]
enum Scenario {
    Success,
    Race,
    Prefetch,
    Reject,
}

struct GitServer {
    server: Arc<Server>,
    thread: Option<JoinHandle<Result<(), String>>>,
    records: Arc<Mutex<Vec<Value>>>,
    race: Arc<Mutex<Option<Oid>>>,
    url: String,
}

fn git_command(home: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("GIT_CONFIG_GLOBAL", home.join("empty.gitconfig"))
        .env("GIT_CONFIG_SYSTEM", home.join("empty.gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}

fn git_rpc(home: &Path, bare: &Path, service: &str, advertise: bool, body: &[u8]) -> Vec<u8> {
    let mut command = git_command(home);
    command
        .arg(service.strip_prefix("git-").expect("Git service prefix"))
        .arg("--stateless-rpc");
    if advertise {
        command.arg("--advertise-refs");
    }
    let mut child = command
        .arg(bare)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("G_SETUP: start owned Git RPC");
    child
        .stdin
        .take()
        .expect("Git RPC stdin")
        .write_all(body)
        .expect("write owned Git RPC request");
    let output = child.wait_with_output().expect("wait owned Git RPC");
    assert!(
        output.status.success(),
        "G_SETUP: Git RPC {service}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn packet(bytes: &[u8]) -> Vec<u8> {
    let mut result = format!("{:04x}", bytes.len() + 4).into_bytes();
    result.extend_from_slice(bytes);
    result
}

fn rpc_contains(evidence: &Value, target: &str, needle: &[u8]) -> bool {
    evidence["terminalRpc"]
        .as_array()
        .expect("RPC evidence")
        .iter()
        .any(|record| {
            let response = serde_json::from_value::<Vec<u8>>(record["response"].clone())
                .expect("raw RPC response bytes");
            record["target"] == target
                && response.windows(needle.len()).any(|bytes| bytes == needle)
        })
}

impl GitServer {
    fn start(bare: PathBuf, home: PathBuf) -> Self {
        let server = Arc::new(Server::http("127.0.0.1:0").expect("bind owned HTTP server"));
        let url = format!("http://{}/remote.git", server.server_addr());
        let worker = Arc::clone(&server);
        let records = Arc::new(Mutex::new(Vec::new()));
        let worker_records = Arc::clone(&records);
        let race = Arc::new(Mutex::new(None));
        let worker_race = Arc::clone(&race);
        let thread = thread::spawn(move || {
            for mut request in worker.incoming_requests() {
                let target = request.url().to_owned();
                let (service, advertise) = match target.as_str() {
                    "/remote.git/info/refs?service=git-upload-pack" => ("git-upload-pack", true),
                    "/remote.git/info/refs?service=git-receive-pack" => ("git-receive-pack", true),
                    "/remote.git/git-upload-pack" => ("git-upload-pack", false),
                    "/remote.git/git-receive-pack" => ("git-receive-pack", false),
                    other => return Err(format!("unexpected owned HTTP request: {other}")),
                };
                let mut body = Vec::new();
                request
                    .as_reader()
                    .read_to_end(&mut body)
                    .map_err(|error| format!("read owned HTTP request: {error}"))?;
                let advanced = if advertise && service == "git-receive-pack" {
                    worker_race.lock().expect("lock race").take()
                } else {
                    None
                };
                if let Some(oid) = advanced {
                    Repository::open_bare(&bare)
                        .expect("open owned race remote")
                        .reference("refs/heads/topic", oid, true, "owned competitor")
                        .expect("advance owned remote at receive negotiation");
                }
                let mut response = if advertise {
                    let mut prefix = packet(format!("# service={service}\n").as_bytes());
                    prefix.extend_from_slice(b"0000");
                    prefix
                } else {
                    Vec::new()
                };
                response.extend_from_slice(&git_rpc(&home, &bare, service, advertise, &body));
                worker_records.lock().expect("record RPC").push(json!({
                    "target": target,
                    "advanced": advanced.map(|oid| oid.to_string()),
                    "request": body,
                    "response": response,
                }));
                let suffix = if advertise { "advertisement" } else { "result" };
                let header =
                    Header::from_bytes("Content-Type", format!("application/x-{service}-{suffix}"))
                        .map_err(|_| "invalid owned response header".to_owned())?;
                request
                    .respond(Response::from_data(response).with_header(header))
                    .map_err(|error| format!("write owned HTTP response: {error}"))?;
            }
            Ok(())
        });
        Self {
            server,
            thread: Some(thread),
            records,
            race,
            url,
        }
    }

    fn stop(&mut self) -> Result<(), String> {
        self.server.unblock();
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| "owned HTTP worker panicked".to_owned())??;
        }
        Ok(())
    }
}

impl Drop for GitServer {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn public(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    args: &[&str],
) -> CommandRecord {
    fixture.run_public_at(
        runtime,
        "remote-publish",
        &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
        &fixture.cwd,
        oracle,
    )
}

fn require_success(record: CommandRecord) -> CommandRecord {
    assert!(
        record.success,
        "G_SETUP: public command failed: {} {}",
        record.stdout, record.stderr
    );
    record
}

fn tip(root: &Path, reference: &str) -> Oid {
    Repository::open(root)
        .expect("open owned ref repository")
        .refname_to_id(reference)
        .expect("read owned ref")
}

fn sibling(repository: &Repository, published: Oid, message: &str, competitor: bool) -> Oid {
    let old = repository.find_commit(published).expect("published commit");
    let parent = if competitor {
        old.clone()
    } else {
        old.parent(0).expect("published parent")
    };
    let tree = old.tree().expect("published tree");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_010, 0),
    )
    .expect("owned commit signature");
    repository
        .commit(None, &signature, &signature, message, &tree, &[&parent])
        .expect("write real owned commit")
}

fn delta(before: &OriginSnapshot, after: &OriginSnapshot) -> Value {
    let paths = before
        .worktree
        .keys()
        .chain(after.worktree.keys())
        .collect::<std::collections::BTreeSet<_>>();
    json!({
        "paths": paths.into_iter()
            .filter(|path| before.worktree.get(*path) != after.worktree.get(*path))
            .map(|path| json!({
                "path": path, "before": before.worktree.get(path), "after": after.worktree.get(path),
                "beforeText": before.worktree.get(path).and_then(|state| state.bytes())
                    .and_then(|bytes| std::str::from_utf8(bytes).ok()),
                "afterText": after.worktree.get(path).and_then(|state| state.bytes())
                    .and_then(|bytes| std::str::from_utf8(bytes).ok()),
            })).collect::<Vec<_>>(),
        "headEqual": before.head == after.head,
        "indexEqual": before.index == after.index,
        "profileEqual": before.profile == after.profile,
        "registryEqual": before.registry == after.registry,
        "refsBefore": before.refs,
        "refsAfter": after.refs,
    })
}

fn diagnostic_state(
    before: &OriginSnapshot,
    after: &OriginSnapshot,
    result: &CommandRecord,
    published: Oid,
    rewrite: Oid,
) -> bool {
    let journal_path = ".sd/journal/0000000001.ndjson";
    let Some(old) = before
        .worktree
        .get(journal_path)
        .and_then(|state| state.bytes())
    else {
        return false;
    };
    let Some(new) = after
        .worktree
        .get(journal_path)
        .and_then(|state| state.bytes())
    else {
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
    if rows.len() != 2 {
        return false;
    }
    let begin = &rows[0];
    let end = &rows[1];
    if begin["v"] != 1
        || end["v"] != 1
        || begin["type"] != "begin"
        || begin["command"] != "push"
        || begin["argv"] != json!(["push"])
        || begin["cwd"] != result.cwd
        || !begin["eventId"]
            .as_str()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        || end["eventId"] != begin["eventId"]
        || end["type"] != "end"
        || end["status"] != if result.success { "ok" } else { "error" }
        || end["exitCode"] != json!(result.exit_code)
    {
        return false;
    }
    for (path, timestamp) in [
        (".sd/meta.json", "lastUsed"),
        (".sd/worktrees/main/state.json", "lastReconcileAt"),
    ] {
        if before.worktree.get(path) == after.worktree.get(path) {
            continue;
        }
        let parse = |snapshot: &OriginSnapshot| {
            snapshot
                .worktree
                .get(path)
                .and_then(|state| state.bytes())
                .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        };
        let (Some(mut old), Some(mut new)) = (parse(before), parse(after)) else {
            return false;
        };
        if !old[timestamp]
            .as_str()
            .is_some_and(|value| !value.is_empty())
            || !new[timestamp]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        {
            return false;
        }
        if timestamp == "lastReconcileAt" {
            if old["lastKnownHEAD"] != published.to_string()
                && old["lastKnownHEAD"] != rewrite.to_string()
            {
                return false;
            }
            if new["lastKnownHEAD"] != rewrite.to_string() {
                return false;
            }
            old.as_object_mut()
                .expect("state object")
                .remove("lastKnownHEAD");
            new.as_object_mut()
                .expect("state object")
                .remove("lastKnownHEAD");
        }
        old.as_object_mut()
            .expect("diagnostic object")
            .remove(timestamp);
        new.as_object_mut()
            .expect("diagnostic object")
            .remove(timestamp);
        if old != new {
            return false;
        }
    }
    true
}

fn protected_failure(before: &OriginSnapshot, after: &OriginSnapshot, fetched: Oid) -> bool {
    let mut expected = before.clone();
    let mut actual = after.clone();
    for path in [
        ".sd/journal/0000000001.ndjson",
        ".sd/meta.json",
        ".sd/worktrees/main/state.json",
    ] {
        expected.worktree.remove(path);
        actual.worktree.remove(path);
    }
    expected.refs.insert(
        "refs/remotes/origin/topic".to_owned(),
        Some(fetched.to_string()),
    );
    expected == actual
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle, scenario: Scenario) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let bare = fixture
        .home
        .parent()
        .expect("owned fixture parent")
        .join("remote.git");
    let clone = git_command(&fixture.home)
        .args(["clone", "--bare", "--no-hardlinks"])
        .arg(&fixture.cwd)
        .arg(&bare)
        .output()
        .expect("clone owned seed repository");
    assert!(clone.status.success(), "G_SETUP: owned bare clone");
    let repository = Repository::open_bare(&bare).expect("owned bare repository");
    let base = tip(&fixture.cwd, "refs/heads/main");
    repository
        .reference("refs/heads/topic", base, true, "owned topic seed")
        .expect("seed topic");
    drop(repository);
    let mut server = GitServer::start(bare.clone(), fixture.home.clone());
    {
        let local = Repository::open(&fixture.cwd).expect("owned local repository");
        local
            .remote("origin", &server.url)
            .expect("owned HTTP remote");
    }
    require_success(fixture.run(runtime, ControlCommand::Init, oracle));
    require_success(public(
        &fixture,
        runtime,
        oracle,
        &["stream", "create", "transport-control"],
    ));
    fs::write(fixture.cwd.join("tracked.txt"), b"published\n").expect("owned published bytes");
    require_success(public(
        &fixture,
        runtime,
        oracle,
        &["submit", "-d", "owned published commit"],
    ));
    let published = tip(&fixture.cwd, "refs/sd/streams/transport-control");
    let initial = require_success(public(&fixture, runtime, oracle, &["push", "topic"]));
    assert_eq!(
        tip(&bare, "refs/heads/topic"),
        published,
        "G_SETUP: actual HTTP publication"
    );
    let rewrite = {
        let local = Repository::open(&fixture.cwd).expect("open rewrite repository");
        let rewrite = sibling(&local, published, "owned rewritten commit", false);
        local
            .reference(
                "refs/sd/streams/transport-control",
                rewrite,
                true,
                "owned rewrite",
            )
            .expect("rewrite named stream ref");
        local
            .set_head_detached(rewrite)
            .expect("rewrite owned checkout tip");
        assert_eq!(
            local.head().expect("rewritten HEAD").target(),
            Some(rewrite)
        );
        rewrite
    };
    require_success(public(&fixture, runtime, oracle, &["diff"]));
    let competitor = {
        let remote = Repository::open_bare(&bare).expect("open competitor repository");
        let competitor = sibling(&remote, published, "owned competing commit", true);
        match scenario {
            Scenario::Race => *server.race.lock().expect("arm race") = Some(competitor),
            Scenario::Prefetch => {
                remote
                    .reference(
                        "refs/heads/topic",
                        competitor,
                        true,
                        "owned prefetch competitor",
                    )
                    .expect("advance remote before classification");
            }
            Scenario::Reject => remote
                .config()
                .expect("owned server config")
                .set_bool("receive.denyNonFastForwards", true)
                .expect("configure real receive rejection"),
            Scenario::Success => {}
        }
        competitor
    };
    let before = fixture.snapshot_origin();
    let count_before = server.records.lock().expect("RPC boundary").len();
    let result = public(&fixture, runtime, oracle, &["push"]);
    let after = fixture.snapshot_origin();
    let diagnostics_valid = diagnostic_state(&before, &after, &result, published, rewrite);
    let fetched = if matches!(scenario, Scenario::Prefetch) {
        competitor
    } else {
        published
    };
    let protected = protected_failure(&before, &after, fetched);
    let remote_after = tip(&bare, "refs/heads/topic");
    let records = server.records.lock().expect("copy RPC evidence").clone();
    let terminal = records[count_before..].to_vec();
    let stop = server.stop();
    drop(server);
    let cleanup = fixture.cleanup();
    let evidence = json!({
        "runtime": initial.runtime,
        "scenario": format!("{scenario:?}"),
        "base": base.to_string(), "published": published.to_string(),
        "rewrite": rewrite.to_string(), "competitor": competitor.to_string(),
        "initial": initial, "result": result,
        "remoteAfter": remote_after.to_string(),
        "terminalRpc": terminal,
        "delta": delta(&before, &after),
        "diagnosticsValid": diagnostics_valid, "protected": protected,
        "stop": stop, "cleanup": cleanup,
    });
    println!("REMOTE_EVIDENCE={evidence}");
    assert!(
        stop.is_ok() && cleanup.is_ok(),
        "G_SETUP: owned server/fixture cleanup"
    );
    evidence
}

#[test]
#[ignore = "runs the sealed TypeScript oracle and owned smart HTTP Git server"]
fn remote_publish_transport_calibration() {
    let oracle = verify_frozen_oracle().expect("immutable reference oracle");
    println!("REMOTE_ORACLE={}", pinned_oracle_evidence(&oracle));
    let mut evidence = Vec::new();
    for scenario in [
        Scenario::Success,
        Scenario::Race,
        Scenario::Prefetch,
        Scenario::Reject,
    ] {
        for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
            evidence.push(measure(runtime, &oracle, scenario));
        }
    }
    let mut failures = Vec::new();
    for result in &evidence {
        assert_eq!(
            result["diagnosticsValid"], true,
            "G_SETUP: qualified push diagnostics {}",
            result["runtime"]
        );
        let envelope: Value =
            serde_json::from_str(result["result"]["stdout"].as_str().expect("raw CLI stdout"))
                .expect("G_SETUP: structured push output");
        assert_eq!(envelope["command"], "push", "G_SETUP: public command");
        assert_eq!(
            envelope["ok"], result["result"]["success"],
            "G_SETUP: exit/envelope"
        );
        let exit = if envelope["ok"] == true { 0 } else { 1 };
        assert_eq!(result["result"]["exit_code"], exit, "G_SETUP: public exit");
        match result["scenario"].as_str().expect("scenario") {
            "Success" => {
                assert_eq!(
                    result["result"]["success"], true,
                    "G_SETUP: unchanged lease control"
                );
                assert_eq!(
                    result["remoteAfter"], result["rewrite"],
                    "G_SETUP: success ref"
                );
                assert!(
                    rpc_contains(
                        result,
                        "/remote.git/git-receive-pack",
                        b"ok refs/heads/topic"
                    ),
                    "G_SETUP: actual accepted receive-pack"
                );
            }
            "Prefetch" => {
                assert_eq!(
                    result["result"]["success"], false,
                    "G_SETUP: prefetch control"
                );
                assert_eq!(
                    result["remoteAfter"], result["competitor"],
                    "G_SETUP: prefetch ref"
                );
                assert_eq!(
                    result["protected"], true,
                    "G_SETUP: prefetch protected state"
                );
                assert!(envelope["error"]
                    .as_str()
                    .expect("prefetch error")
                    .contains("has work"));
            }
            "Race" => {
                let advanced = result["terminalRpc"]
                    .as_array()
                    .expect("RPC rows")
                    .iter()
                    .any(|row| {
                        row["target"] == "/remote.git/info/refs?service=git-receive-pack"
                            && row["advanced"] == result["competitor"]
                    });
                assert!(advanced, "G_SETUP: actual receive-negotiation race");
                if result["result"]["success"] != false
                    || result["remoteAfter"] != result["competitor"]
                    || result["protected"] != true
                    || !envelope["error"]
                        .as_str()
                        .is_some_and(|error| error.contains("lease refused"))
                {
                    failures.push(format!("G1_NEGOTIATED_LEASE {}", result["runtime"]));
                }
            }
            "Reject" => {
                assert!(
                    rpc_contains(result, "/remote.git/git-receive-pack", b"unpack ok"),
                    "G_SETUP: successful unpack transport"
                );
                assert!(
                    rpc_contains(
                        result,
                        "/remote.git/git-receive-pack",
                        b"ng refs/heads/topic"
                    ),
                    "G_SETUP: real per-reference receive rejection"
                );
                if result["result"]["success"] != false
                    || result["remoteAfter"] != result["published"]
                    || result["protected"] != true
                    || !envelope["error"].as_str().is_some_and(|error| {
                        if result["runtime"] == "native" {
                            error.contains("rejected: non-fast-forward")
                        } else {
                            error.contains("lease refused")
                        }
                    })
                {
                    failures.push(format!("G2_RECEIVE_REJECTION {}", result["runtime"]));
                }
            }
            other => panic!("unexpected measured scenario: {other}"),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join(", "));
}
