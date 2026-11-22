// Windows sshd.exe resolves remote commands through cmd.exe /c, which opens and steals focus.
#![cfg(not(windows))]

use crate::behavior_parity;
use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime,
    DisposableFixture, OriginSnapshot, VerifiedOracle,
};
use git2::{Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::{self, JoinHandle};

#[derive(Clone, Copy, Debug)]
enum Mode {
    Correct,
    WrongKey,
    WrongHost,
}

#[derive(Clone, Copy, Debug)]
enum Operation {
    Fetch,
    Pull,
    Push,
}

struct Server {
    child: Child,
    drain: Option<JoinHandle<Vec<String>>>,
    log: PathBuf,
    port: u16,
    config: PathBuf,
    correct_key: PathBuf,
    username: String,
}

fn ssh_tool(name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(r"C:\Windows")
            .join("System32")
            .join("OpenSSH")
            .join(format!("{name}.exe"))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/usr/bin").join(format!("{name}"))
    }
}

fn quote(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "\\\\"))
}

fn success(output: std::process::Output, label: &str) -> std::process::Output {
    assert!(
        output.status.success(),
        "SSH_SETUP: {label}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn key(path: &Path) {
    let mut command = Command::new(ssh_tool("ssh-keygen"));
    command
        .args(["-q", "-t", "rsa", "-m", "PEM", "-N", "", "-f"])
        .arg(path);
    crate::ssh_owned_endpoint::hide_console(&mut command);
    success(
        command.output().expect("SSH_SETUP: generate owned key"),
        "owned key generation",
    );
}

fn known_host(path: &Path, public_key: &Path, port: u16) {
    let public = fs::read_to_string(public_key).expect("owned public key");
    let mut fields = public.split_whitespace();
    let kind = fields.next().expect("public key kind");
    let payload = fields.next().expect("public key payload");
    fs::write(path, format!("[127.0.0.1]:{port} {kind} {payload}\n"))
        .expect("write owned host pin");
}

impl Server {
    fn start(fixture: &DisposableFixture, bare: &Path, mode: Mode) -> Self {
        let ssh = fixture.home.join(".ssh");
        fs::create_dir(&ssh).expect("owned SSH home");
        let host = ssh.join("host");
        let correct_key = ssh.join("correct");
        let wrong = ssh.join("wrong");
        for path in [&host, &correct_key, &wrong] {
            key(path);
        }
        fs::copy(
            match mode {
                Mode::WrongKey => &wrong,
                Mode::Correct | Mode::WrongHost => &correct_key,
            },
            ssh.join("id_rsa"),
        )
        .expect("select owned default key");
        fs::copy(
            match mode {
                Mode::WrongKey => wrong.with_extension("pub"),
                Mode::Correct | Mode::WrongHost => correct_key.with_extension("pub"),
            },
            ssh.join("id_rsa.pub"),
        )
        .expect("select owned default public key");
        let authorized = ssh.join("authorized_keys");
        fs::copy(correct_key.with_extension("pub"), &authorized).expect("owned authorization");
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("reserve loopback port");
        let port = listener.local_addr().expect("owned port").port();
        drop(listener);
        let known = ssh.join("known_hosts");
        known_host(&known, &host.with_extension("pub"), port);
        let empty = ssh.join("empty");
        fs::write(&empty, b"").expect("empty owned client config");
        let config = ssh.join("config");
        fs::write(
            &config,
            format!(
                "Host *\n  IdentityAgent none\n  IdentitiesOnly yes\n  StrictHostKeyChecking yes\n  UserKnownHostsFile {}\n  GlobalKnownHostsFile {}\n",
                quote(&known),
                quote(&empty),
            ),
        )
        .expect("owned isolated SSH client configuration");
        let node = success(
            Command::new("node")
                .args([
                    "-p",
                    "require('node:fs').realpathSync.native(process.execPath)",
                ])
                .output()
                .expect("resolve Node executable"),
            "resolve Node",
        );
        let node = PathBuf::from(
            String::from_utf8(node.stdout)
                .expect("UTF-8 Node path")
                .trim(),
        );
        let helper = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("ssh_git_server.cjs");
        let log = ssh.join("requests.ndjson");
        let server_config = ssh.join("sshd_config");
        fs::write(
            &server_config,
            format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile {}\nAuthorizedKeysFile {}\nPubkeyAuthentication yes\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nAuthenticationMethods publickey\nStrictModes yes\nAllowAgentForwarding no\nAllowTcpForwarding no\nX11Forwarding no\nPermitTunnel no\nLogLevel DEBUG3\nForceCommand {} {} {} {} {}\n",
                quote(&host),
                quote(&ssh.join("sshd.pid")),
                quote(&authorized),
                quote(&node),
                quote(&helper),
                quote(bare),
                quote(&fixture.home),
                quote(&log),
            ),
        )
        .expect("write owned server configuration");
        let mut validation = Command::new(ssh_tool("sshd"));
        validation.arg("-t").arg("-f").arg(&server_config);
        crate::ssh_owned_endpoint::hide_console(&mut validation);
        success(
            validation.output().expect("validate owned server"),
            "owned server validation",
        );
        let mut server_command = Command::new(ssh_tool("sshd"));
        server_command
            .args(["-D", "-e", "-f"])
            .arg(&server_config)
            .current_dir(&fixture.home)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        crate::ssh_owned_endpoint::hide_console(&mut server_command);
        let mut child = server_command.spawn().expect("start owned SSH server");
        let stderr = child.stderr.take().expect("owned server stderr");
        let mut reader = BufReader::new(stderr);
        let mut startup = Vec::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).expect("server startup log") == 0 {
                let status = child.wait().expect("wait failed owned server");
                panic!("SSH_SETUP: server exited {status}: {startup:?}");
            }
            let ready = line.contains(&format!("Server listening on 127.0.0.1 port {port}"));
            startup.push(line);
            if ready {
                break;
            }
        }
        let drain = thread::spawn(move || {
            startup.extend(reader.lines().map(|line| line.expect("owned server log")));
            startup
        });
        let username = whoami::username()
            .unwrap_or_else(|_| "unknown-user".to_owned())
            .to_lowercase();
        let server = Self {
            child,
            drain: Some(drain),
            log,
            port,
            config,
            correct_key,
            username,
        };
        let mut probe = Command::new(ssh_tool("ssh"));
        probe
            .arg("-F")
            .arg(&server.config)
            .arg("-i")
            .arg(&server.correct_key)
            .args([
                "-o",
                "IdentityAgent=none",
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "BatchMode=yes",
            ])
            .arg("-p")
            .arg(port.to_string())
            .arg(format!("{}@127.0.0.1", server.username))
            .arg("probe")
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env("LOCALAPPDATA", &fixture.home);
        crate::ssh_owned_endpoint::hide_console(&mut probe);
        success(
            probe.output().expect("owned SSH authentication probe"),
            "correct-key endpoint probe",
        );
        if matches!(mode, Mode::WrongHost) {
            known_host(&known, &wrong.with_extension("pub"), port);
        }
        server
    }

    fn url(&self) -> String {
        let mut encoded = String::new();
        for byte in self.username.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                encoded.push(char::from(byte));
            } else {
                encoded.push_str(&format!("%{byte:02X}"));
            }
        }
        format!("ssh://{encoded}@127.0.0.1:{}/remote.git", self.port)
    }

    fn stop(&mut self) -> Value {
        let kill = self.child.kill().map_err(|error| error.to_string());
        let wait = self.child.wait().map_err(|error| error.to_string());
        let logs = self
            .drain
            .take()
            .expect("owned log reader")
            .join()
            .expect("owned log reader completion");
        assert!(
            kill.is_ok() && wait.is_ok(),
            "SSH_SETUP: owned server cleanup"
        );
        json!({"kill": kill, "wait": wait.map(|status| status.code()), "logs": logs})
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.drain.is_some() {
            let stop = self.stop();
            eprintln!("SSH_SETUP: cleanup during unwind: {stop}");
        }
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
        "ssh-transport",
        &args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>(),
        &fixture.cwd,
        oracle,
    )
}

fn setup(record: CommandRecord) {
    assert!(record.success, "SSH_SETUP: {record:?}");
}

fn refs(root: &Path) -> BTreeMap<String, Option<String>> {
    Repository::open(root)
        .expect("owned repository")
        .references()
        .expect("owned refs")
        .map(|reference| {
            let reference = reference.expect("owned ref");
            (
                reference.name().expect("UTF-8 ref").to_owned(),
                reference.target().map(|oid| oid.to_string()),
            )
        })
        .collect()
}

fn protected(before: &OriginSnapshot, after: &OriginSnapshot) -> bool {
    let mut expected = before.clone();
    let mut actual = after.clone();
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

fn journal_valid(
    before: &OriginSnapshot,
    after: &OriginSnapshot,
    result: &CommandRecord,
    args: &[&str],
) -> bool {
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
        && begin["command"] == args[0]
        && begin["argv"] == json!(args)
        && begin["cwd"] == result.cwd
        && begin["eventId"]
            .as_str()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        && end["eventId"] == begin["eventId"]
        && end["type"] == "end"
        && end["status"] == if result.success { "ok" } else { "error" }
        && end["exitCode"] == json!(result.exit_code)
}

fn advance(bare: &Path, base: Oid) -> Oid {
    let repository = Repository::open_bare(bare).expect("owned bare repository");
    let parent = repository.find_commit(base).expect("owned base commit");
    let tree = parent.tree().expect("owned base tree");
    let mut builder = repository
        .treebuilder(Some(&tree))
        .expect("owned tree builder");
    let blob = repository
        .blob(b"SSH remote advance\n")
        .expect("owned blob");
    builder
        .insert("tracked.txt", blob, 0o100644)
        .expect("owned tree entry");
    let tree = repository
        .find_tree(builder.write().expect("owned tree"))
        .expect("owned tree");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_020, 0),
    )
    .expect("owned signature");
    repository
        .commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            "SSH remote advance",
            &tree,
            &[&parent],
        )
        .expect("owned remote advance")
}

fn measure(
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    operation: Operation,
    mode: Mode,
) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let bare = fixture
        .home
        .parent()
        .expect("owned root")
        .join("remote.git");
    git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.cwd.to_str().expect("UTF-8 seed path"), &bare)
        .expect("SSH_SETUP: clone owned seed");
    let base = Repository::open(&fixture.cwd)
        .expect("owned seed")
        .refname_to_id("refs/heads/main")
        .expect("owned base");
    let mut server = Server::start(&fixture, &bare, mode);
    {
        let repository = Repository::open(&fixture.cwd).expect("owned local repository");
        repository
            .remote("origin", &server.url())
            .expect("owned SSH remote");
        let mut config = repository.config().expect("owned Git config");
        config
            .set_str("branch.main.remote", "origin")
            .expect("owned upstream");
        config
            .set_str("branch.main.merge", "refs/heads/main")
            .expect("owned merge ref");
        if matches!(runtime, ControlRuntime::Oracle) {
            config
                .set_str(
                    "core.sshCommand",
                    &format!(
                        "\"{}\" -F \"{}\" -i \"{}\" -o BatchMode=yes",
                        ssh_tool("ssh").display(),
                        server.config.display(),
                        fixture.home.join(".ssh").join("id_rsa").display()
                    ),
                )
                .expect("owned Oracle SSH command");
            config
                .set_str("ssh.variant", "ssh")
                .expect("owned Oracle SSH variant");
        }
    }
    setup(fixture.run(runtime, ControlCommand::Init, oracle));
    let remote_tip = match operation {
        Operation::Fetch | Operation::Pull => advance(&bare, base),
        Operation::Push => {
            setup(public(
                &fixture,
                runtime,
                oracle,
                &["stream", "create", "ssh-auth-control"],
            ));
            fs::write(fixture.cwd.join("tracked.txt"), b"SSH local publication\n")
                .expect("owned publication bytes");
            setup(public(
                &fixture,
                runtime,
                oracle,
                &["submit", "-d", "SSH local publication"],
            ));
            base
        }
    };
    setup(public(&fixture, runtime, oracle, &["stream"]));
    let before = fixture.snapshot_origin();
    let remote_before = refs(&bare);
    let args: &[&str] = match operation {
        Operation::Fetch => &["pull", "-e"],
        Operation::Pull => &["pull"],
        Operation::Push => &["push", "topic"],
    };
    let expected_pushed =
        if matches!(runtime, ControlRuntime::Native) && matches!(operation, Operation::Push) {
            let source = Repository::open(&fixture.cwd).expect("owned push source");
            let tip = Oid::from_str(
                before.refs["refs/sd/streams/ssh-auth-control"]
                    .as_ref()
                    .expect("owned push source tip"),
            )
            .expect("owned push source OID");
            let mut history = source.revwalk().expect("owned push history");
            history.push(tip).expect("owned push history tip");
            let count = history
                .try_fold(0_u64, |count, commit| commit.map(|_| count + 1))
                .expect("owned push commit count");
            Some(count)
        } else {
            None
        };
    let expected_pulled =
        if matches!(runtime, ControlRuntime::Native) && matches!(operation, Operation::Pull) {
            let remote = Repository::open_bare(&bare).expect("owned pull source");
            let mut history = remote.revwalk().expect("owned pull history");
            history.push(remote_tip).expect("owned pull history tip");
            history.hide(base).expect("owned pull history base");
            let count = history
                .try_fold(0_u64, |count, commit| commit.map(|_| count + 1))
                .expect("owned pull commit count");
            Some(count)
        } else {
            None
        };
    let result = public(&fixture, runtime, oracle, args);
    let after = fixture.snapshot_origin();
    let remote_after = refs(&bare);
    let requests = fs::read_to_string(&server.log)
        .expect("owned server requests")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("owned request JSON"))
        .collect::<Vec<_>>();
    let publication = match operation {
        Operation::Fetch => {
            after.refs.get("refs/remotes/origin/main") == Some(&Some(remote_tip.to_string()))
                && before.head == after.head
                && before.index == after.index
        }
        Operation::Pull => {
            Repository::open(&fixture.cwd)
                .expect("owned checkout")
                .head()
                .expect("owned HEAD")
                .target()
                == Some(remote_tip)
                && fs::read(fixture.cwd.join("tracked.txt")).expect("owned tracked bytes")
                    == b"SSH remote advance\n"
        }
        Operation::Push => {
            remote_after.get("refs/heads/topic")
                == before.refs.get("refs/sd/streams/ssh-auth-control")
        }
    };
    let state_protected = protected(&before, &after) && remote_before == remote_after;
    let payload: Value = serde_json::from_str(&result.stdout).expect("public JSON envelope");
    let mut expected_data = match operation {
        Operation::Fetch => json!([{
            "status": "fetched", "remote": "origin", "upstream": "origin/main",
            "fetched": remote_tip.to_string(), "behind": 1,
            "worktreeUpdated": false, "published": false,
        }]),
        Operation::Pull => json!([{
            "status": "fast-forward", "branch": "main", "remote": "origin",
            "upstream": "origin/main", "commit": remote_tip.to_string(),
            "worktree": true, "attempts": 1, "unioned": 0, "combined": 0,
        }]),
        Operation::Push => json!([{
            "status": "published", "stream": "ssh-auth-control", "branch": "topic",
            "remote": "origin", "upstream": "origin/topic",
            "commit": before.refs["refs/sd/streams/ssh-auth-control"],
        }]),
    };
    if let Some(pushed) = expected_pushed {
        expected_data[0]["pushed"] = json!(pushed);
    }
    if let Some(pulled) = expected_pulled {
        expected_data[0]["pulled"] = json!(pulled);
    }
    let envelope_valid = payload["ok"] == result.success
        && payload["command"] == args[0]
        && payload["schemaVersion"] == 2
        && payload["timingMs"].as_u64().is_some();
    let outcome_valid = match mode {
        Mode::Correct => payload["data"] == expected_data && result.success,
        Mode::WrongKey | Mode::WrongHost => {
            let message = payload["error"]
                .as_str()
                .expect("explicit public refusal")
                .to_lowercase();
            let correct_reason = match mode {
                Mode::WrongKey => {
                    message.contains("publickey") || message.contains("authentication")
                }
                Mode::WrongHost => {
                    message.contains("host key")
                        || message.contains("hostkey")
                        || message.contains("certificate")
                }
                Mode::Correct => unreachable!(),
            };
            !result.success
                && correct_reason
                && requests == vec![json!({"request": "probe", "status": "authenticated"})]
        }
    };
    let diagnostics_valid = journal_valid(&before, &after, &result, args);
    let stop = server.stop();
    drop(server);
    let cleanup = fixture.cleanup();
    let evidence = json!({
        "runtime": result.runtime, "operation": format!("{operation:?}"), "mode": format!("{mode:?}"),
        "result": result, "before": before, "after": after,
        "remoteBefore": remote_before, "remoteAfter": remote_after,
        "publication": publication, "protected": state_protected, "requests": requests,
        "envelopeValid": envelope_valid, "outcomeValid": outcome_valid,
        "diagnosticsValid": diagnostics_valid,
        "stop": stop, "cleanup": cleanup,
    });
    println!("SSH_EVIDENCE={evidence}");
    assert!(cleanup.is_ok(), "SSH_SETUP: fixture cleanup");
    evidence
}

#[test]
fn ssh_authentication_matches_normal_public_transports() {
    let _ssh_guard = crate::ssh_test_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let oracle = verify_frozen_oracle().expect("frozen oracle verified");
    println!("ORACLE={}", pinned_oracle_evidence(&oracle));
    let mut mismatches = Vec::new();
    let mut setup_failures = Vec::new();
    for operation in [Operation::Fetch, Operation::Pull, Operation::Push] {
        for mode in [Mode::Correct, Mode::WrongKey, Mode::WrongHost] {
            for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
                let evidence = measure(runtime, &oracle, operation, mode);
                let expected = evidence["envelopeValid"] == true
                    && evidence["outcomeValid"] == true
                    && evidence["diagnosticsValid"] == true
                    && match mode {
                        Mode::Correct => {
                            evidence["result"]["success"] == true && evidence["publication"] == true
                        }
                        Mode::WrongKey | Mode::WrongHost => {
                            evidence["result"]["success"] == false && evidence["protected"] == true
                        }
                    };
                if !expected {
                    let mismatch = json!({"runtime": evidence["runtime"], "operation": format!("{operation:?}"), "mode": format!("{mode:?}")});
                    match runtime {
                        ControlRuntime::Oracle => setup_failures.push(mismatch),
                        ControlRuntime::Native => mismatches.push(mismatch),
                    }
                }
            }
            assert!(
                setup_failures.is_empty(),
                "SSH_SETUP: frozen qualification failures: {setup_failures:?}"
            );
        }
    }
    assert!(
        mismatches.is_empty(),
        "G6 public SSH mismatches: {mismatches:?}"
    );
}
