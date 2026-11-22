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
use ssh_owned_endpoint::{pageant_absent, ssh_tool, success, Endpoint};
use std::collections::BTreeMap;
use std::fs;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::{self, JoinHandle};

#[derive(Clone, Copy, Debug)]
enum Case {
    IdentityFile,
    Alias,
    UriPrecedence,
    PushUrl,
}

struct Refusal {
    listener: TcpListener,
    worker: Option<JoinHandle<SocketAddr>>,
}

impl Refusal {
    fn bind(host: &str, port: u16) -> Self {
        let listener = TcpListener::bind((host, port))
            .expect("SSH_CONFIG_SETUP: unmapped alias port must be owned");
        let accept = listener.try_clone().expect("owned refusal listener");
        let worker = thread::spawn(move || {
            let (stream, peer) = accept.accept().expect("owned refusal connection");
            drop(stream);
            peer
        });
        Self {
            listener,
            worker: Some(worker),
        }
    }

    fn port(&self) -> u16 {
        self.listener
            .local_addr()
            .expect("owned refusal address")
            .port()
    }

    fn stop(&mut self) -> Value {
        let worker = self.worker.take().expect("owned refusal worker");
        if !worker.is_finished() {
            drop(
                TcpStream::connect(self.listener.local_addr().expect("owned address"))
                    .expect("wake retained owned refusal listener"),
            );
        }
        let peer = worker.join().expect("owned refusal shutdown");
        json!({"address": self.listener.local_addr().expect("owned address"), "peer": peer})
    }
}

impl Drop for Refusal {
    fn drop(&mut self) {
        if self.worker.is_some() {
            eprintln!("SSH_CONFIG_SETUP: refusal unwind cleanup: {}", self.stop());
        }
    }
}

fn public(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    template: &CommandRecord,
    args: &[&str],
    config: &Path,
) -> CommandRecord {
    pageant_absent();
    let root = fs::canonicalize(fixture.home.parent().expect("owned root")).expect("owned root");
    assert!(fs::canonicalize(&fixture.cwd)
        .expect("owned cwd")
        .starts_with(root));
    let executable = match runtime {
        ControlRuntime::Native => PathBuf::from(env!("CARGO_BIN_EXE_sd")),
        ControlRuntime::Oracle => PathBuf::from("node"),
    };
    let mut argv = Vec::new();
    if matches!(runtime, ControlRuntime::Native) {
        argv.push("--home".to_owned());
        argv.push(fixture.home.to_string_lossy().into_owned());
    } else {
        argv.push(
            oracle
                .entrypoint
                .to_str()
                .expect("UTF-8 oracle path")
                .to_owned(),
        );
    }
    argv.extend(args.iter().map(|arg| (*arg).to_owned()));
    let mut environment_overrides = template.environment_overrides.clone();
    environment_overrides.insert(
        "SSH_AUTH_SOCK".to_owned(),
        format!(r"\\.\pipe\soda-g6-agent-{}", uuid::Uuid::new_v4()),
    );
    for name in ["GIT_SSH", "GIT_SSH_COMMAND", "GIT_SSH_VARIANT"] {
        environment_overrides.insert(name.to_owned(), "<removed>".to_owned());
    }
    if matches!(runtime, ControlRuntime::Oracle) {
        environment_overrides.insert(
            "GIT_SSH_COMMAND".to_owned(),
            format!(
                "\"{}\" -F \"{}\" -o BatchMode=yes",
                ssh_tool("ssh").display(),
                config.display()
            ),
        );
        environment_overrides.insert("GIT_SSH_VARIANT".to_owned(), "ssh".to_owned());
    }
    let mut command = Command::new(&executable);
    command.current_dir(&fixture.cwd).args(&argv);
    crate::ssh_owned_endpoint::hide_console(&mut command);
    for (name, value) in &environment_overrides {
        if value == "<removed>" {
            command.env_remove(name);
        } else {
            command.env(name, value);
        }
    }
    let output = command.output().expect("SSH_CONFIG_SETUP: public command");
    pageant_absent();
    CommandRecord {
        runtime: match runtime {
            ControlRuntime::Native => "native",
            ControlRuntime::Oracle => "oracle",
        },
        command: "ssh-config",
        executable: executable.to_string_lossy().into_owned(),
        args: argv,
        cwd: fixture.cwd.to_str().expect("UTF-8 cwd").to_owned(),
        environment_overrides,
        exit_code: output.status.code(),
        success: output.status.success(),
        stdout: String::from_utf8(output.stdout).expect("UTF-8 public stdout"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8 public stderr"),
    }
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

fn configuration(fixture: &DisposableFixture, log: &Path) -> BTreeMap<String, String> {
    fs::read_dir(fixture.home.join(".ssh"))
        .expect("owned SSH directory")
        .map(|entry| entry.expect("owned SSH entry").path())
        .chain(std::iter::once(fixture.cwd.join(".git").join("config")))
        .filter(|path| path != log)
        .map(|path| {
            let hash = Sha256::digest(fs::read(&path).expect("owned configuration"))
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            (path.to_string_lossy().into_owned(), hash)
        })
        .collect()
}

fn service_valid(
    requests: &[Value],
    bare: &Path,
    home: &Path,
    service: &str,
    missing_topic_inspection: bool,
) -> bool {
    if requests.first() != Some(&json!({"request": "probe", "status": "authenticated"}))
        || requests.len() <= 1
    {
        return false;
    }
    let (pairs, remainder) = requests[1..].as_chunks::<2>();
    if !remainder.is_empty() {
        return false;
    }
    pairs.iter().all(|pair| {
        let started = &pair[0];
        let finished = &pair[1];
        started["status"] == "started"
            && started["service"] == service
            && started["request"] == format!("git-{service} '/remote.git'")
            && started["bare"]
                .as_str()
                .and_then(|path| fs::canonicalize(path).ok())
                == Some(fs::canonicalize(bare).expect("owned bare identity"))
            && started["cwd"]
                .as_str()
                .and_then(|path| fs::canonicalize(path).ok())
                == Some(fs::canonicalize(home).expect("owned service home identity"))
            && finished["status"] == "finished"
            && finished["request"] == started["request"]
            // Git closes the absent-topic inspection with exit 128 before publication.
            && (finished["code"] == 0
                || (missing_topic_inspection && service == "upload-pack" && finished["code"] == 128))
            && finished["signal"].is_null()
    })
}

fn json_file(snapshot: &OriginSnapshot, path: &str) -> Value {
    serde_json::from_slice(snapshot.worktree[path].bytes().expect("owned JSON bytes"))
        .expect("owned JSON")
}

fn protected(
    before: &OriginSnapshot,
    after: &OriginSnapshot,
    tip: Oid,
    push: bool,
    succeeded: bool,
) -> bool {
    let mut expected = before.clone();
    let mut actual = after.clone();
    if succeeded {
        expected.refs.insert(
            if push {
                "refs/remotes/origin/topic"
            } else {
                "refs/remotes/origin/main"
            }
            .to_owned(),
            Some(tip.to_string()),
        );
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
            let mut old = json_file(before, path);
            let mut new = json_file(after, path);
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
    if push && succeeded {
        let path = ".sd/streams.json";
        let mut old = json_file(before, path);
        let new = json_file(after, path);
        let entry = old["streams"]["ssh-config-control"]
            .as_object_mut()
            .expect("owned stream entry");
        entry.insert("remote".to_owned(), json!("origin"));
        entry.insert("remoteBranch".to_owned(), json!("topic"));
        entry.insert("lastPushedTip".to_owned(), json!(tip.to_string()));
        entry.insert(
            "pr".to_owned(),
            json!({
                "sourceRef": "refs/heads/topic",
                "targetRef": "refs/heads/main", "targetSource": "repo-default",
                "lastSeenRemoteTip": tip.to_string(),
            }),
        );
        let timestamp = &new["streams"]["ssh-config-control"]["pr"]["boundAt"];
        if !timestamp
            .as_str()
            .is_some_and(|value| value.contains('T') && value.ends_with('Z'))
            || new["streams"]["ssh-config-control"]["pr"]["updatedAt"] != *timestamp
        {
            return false;
        }
        let pr = old["streams"]["ssh-config-control"]["pr"]
            .as_object_mut()
            .expect("published PR");
        pr.insert("boundAt".to_owned(), timestamp.clone());
        pr.insert("updatedAt".to_owned(), timestamp.clone());
        if old != new {
            return false;
        }
        expected.worktree.remove(path);
        actual.worktree.remove(path);
        let history = ".sd/journal/undo/history.json";
        for (path, state) in &expected.worktree {
            if path.starts_with(".sd/journal/undo/")
                && path != history
                && actual.worktree.get(path) != Some(state)
            {
                return false;
            }
        }
        expected
            .worktree
            .retain(|path, _| !path.starts_with(".sd/journal/undo/"));
        actual
            .worktree
            .retain(|path, _| !path.starts_with(".sd/journal/undo/"));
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
    rows[0]["v"] == 1
        && rows[1]["v"] == 1
        && rows[0]["type"] == "begin"
        && rows[0]["command"] == args[0]
        && rows[0]["argv"] == json!(args)
        && rows[0]["cwd"] == result.cwd
        && rows[0]["eventId"]
            .as_str()
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        && rows[1]["eventId"] == rows[0]["eventId"]
        && rows[1]["type"] == "end"
        && rows[1]["status"] == if result.success { "ok" } else { "error" }
        && rows[1]["exitCode"] == json!(result.exit_code)
}

fn setup(record: CommandRecord) -> CommandRecord {
    assert!(record.success, "SSH_CONFIG_SETUP: {record:?}");
    record
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle, case: Case) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let bare = fixture
        .home
        .parent()
        .expect("owned root")
        .join("remote.git");
    git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.cwd.to_str().expect("UTF-8 seed"), &bare)
        .expect("owned bare seed");
    let mut endpoint = Endpoint::start(&fixture, &bare);
    let mut destination = if matches!(case, Case::PushUrl) {
        let destination_fixture = DisposableFixture::new(true);
        let destination_bare = destination_fixture
            .home
            .parent()
            .expect("owned destination root")
            .join("remote.git");
        git2::build::RepoBuilder::new()
            .bare(true)
            .clone(fixture.cwd.to_str().expect("UTF-8 seed"), &destination_bare)
            .expect("separate owned push destination");
        let destination_endpoint = Endpoint::start(&destination_fixture, &destination_bare);
        let pins = fs::read(destination_fixture.home.join(".ssh").join("known_hosts"))
            .expect("owned destination pins");
        let known_hosts = fixture.home.join(".ssh").join("known_hosts");
        let mut combined = fs::read(&known_hosts).expect("owned fetch pins");
        combined.extend(pins);
        fs::write(known_hosts, combined).expect("both owned endpoint pins");
        Some((destination_endpoint, destination_fixture, destination_bare))
    } else {
        None
    };
    let selected = destination
        .as_ref()
        .map_or(&endpoint, |(endpoint, _, _)| endpoint);
    let alias = !matches!(case, Case::IdentityFile);
    let mut refusals = Vec::new();
    if alias {
        // SSH's default port is part of the URL contract. Own the unmapped route.
        refusals.push(Refusal::bind("127.0.0.2", 22));
        refusals.push(Refusal::bind("127.0.0.2", selected.port));
    }
    let profile_port = if matches!(case, Case::UriPrecedence) {
        let wrong = Refusal::bind("127.0.0.1", 0);
        let port = wrong.port();
        refusals.push(Refusal::bind("127.0.0.2", port));
        refusals.push(wrong);
        port
    } else {
        selected.port
    };
    let ssh = fixture.home.join(".ssh");
    let mapped = if alias {
        format!(
            "Host 127.0.0.2\n  HostName 127.0.0.1\n  User {}\n  Port {profile_port}\n",
            if matches!(case, Case::UriPrecedence) {
                "soda-fixture-invalid-user"
            } else {
                &selected.username
            }
        )
    } else {
        String::new()
    };
    let destination_identity = destination
        .as_ref()
        .map(|(_, fixture, _)| {
            format!(
                "  IdentityFile \"{}\"\n",
                fixture.home.join(".ssh").join("correct").display()
            )
        })
        .unwrap_or_default();
    fs::write(&endpoint.config, format!(
        "{mapped}{destination_identity}Host *\n  IdentityAgent none\n  IdentitiesOnly yes\n  IdentityFile \"{}\"\n  StrictHostKeyChecking yes\n  UserKnownHostsFile \"{}\"\n  GlobalKnownHostsFile \"{}\"\n",
        ssh.join("correct").display(), ssh.join("known_hosts").display(), ssh.join("empty").display()
    )).expect("owned identity and alias profile");
    let url = match case {
        Case::IdentityFile => endpoint.url(),
        Case::Alias | Case::PushUrl => "ssh://127.0.0.2/remote.git".to_owned(),
        Case::UriPrecedence => endpoint.url().replace("127.0.0.1", "127.0.0.2"),
    };
    let push = matches!(case, Case::PushUrl);
    let repository = Repository::open(&fixture.cwd).expect("owned repository");
    let fetch_url = if push { endpoint.url() } else { url.clone() };
    repository
        .remote("origin", &fetch_url)
        .expect("owned SSH remote");
    if push {
        repository
            .remote_set_pushurl("origin", Some(&url))
            .expect("owned push URL");
    }
    {
        let mut config = repository.config().expect("owned Git config");
        config
            .set_str("branch.main.remote", "origin")
            .expect("owned upstream");
        config
            .set_str("branch.main.merge", "refs/heads/main")
            .expect("owned merge ref");
    }
    let init = setup(fixture.run(runtime, ControlCommand::Init, oracle));
    if push {
        setup(public(
            &fixture,
            runtime,
            oracle,
            &init,
            &["stream", "create", "ssh-config-control"],
            &endpoint.config,
        ));
        fs::write(
            fixture.cwd.join("tracked.txt"),
            b"SSH profile publication\n",
        )
        .expect("owned publication");
        setup(public(
            &fixture,
            runtime,
            oracle,
            &init,
            &["submit", "-d", "SSH profile publication"],
            &endpoint.config,
        ));
    }
    setup(public(
        &fixture,
        runtime,
        oracle,
        &init,
        &["stream"],
        &endpoint.config,
    ));
    let tip = if push {
        repository
            .refname_to_id("refs/sd/streams/ssh-config-control")
            .expect("owned stream tip")
    } else {
        let remote = Repository::open_bare(&bare).expect("owned bare remote");
        let parent = remote
            .find_commit(
                repository
                    .refname_to_id("refs/heads/main")
                    .expect("owned base"),
            )
            .expect("owned parent");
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
                "Owned SSH profile advance",
                &tree,
                &[&parent],
            )
            .expect("owned advance")
    };
    let mut inspect = Command::new(ssh_tool("ssh"));
    crate::ssh_owned_endpoint::hide_console(&mut inspect);
    inspect
        .args(["-G", "-F"])
        .arg(&endpoint.config)
        .args(["-o", "BatchMode=yes"]);
    if matches!(case, Case::IdentityFile | Case::UriPrecedence) {
        inspect
            .arg("-p")
            .arg(endpoint.port.to_string())
            .arg(format!(
                "{}@{}",
                endpoint.username,
                if alias { "127.0.0.2" } else { "127.0.0.1" }
            ));
    } else {
        inspect.arg("127.0.0.2");
    }
    let inspected = success(
        inspect.output().expect("owned effective SSH config"),
        "effective profile",
    );
    let effective = String::from_utf8(inspected.stdout).expect("UTF-8 effective profile");
    let values = effective
        .lines()
        .filter_map(|line| line.split_once(' '))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(values["hostname"], "127.0.0.1");
    assert_eq!(values["user"], selected.username);
    assert_eq!(values["port"], selected.port.to_string());
    assert_eq!(values["identityagent"], "none");
    let mut configuration_before = configuration(&fixture, &endpoint.log);
    if let Some((endpoint, fixture, _)) = &destination {
        configuration_before.extend(configuration(fixture, &endpoint.log));
    }
    let before = fixture.snapshot_origin();
    let fetch_remote_before = refs(&bare);
    let remote_before = refs(destination.as_ref().map_or(&bare, |(_, _, bare)| bare));
    let args: &[&str] = if push {
        &["push", "topic"]
    } else {
        &["pull", "-e"]
    };
    let expected_pushed = if push && matches!(runtime, ControlRuntime::Native) {
        let mut history = repository.revwalk().expect("owned push history");
        history.push(tip).expect("owned push history tip");
        let count = history
            .try_fold(0_u64, |count, commit| commit.map(|_| count + 1))
            .expect("owned push commit count");
        Some(count)
    } else {
        None
    };
    let result = public(&fixture, runtime, oracle, &init, args, &endpoint.config);
    let after = fixture.snapshot_origin();
    let fetch_remote_after = refs(&bare);
    let remote_after = refs(destination.as_ref().map_or(&bare, |(_, _, bare)| bare));
    let mut configuration_after = configuration(&fixture, &endpoint.log);
    if let Some((endpoint, fixture, _)) = &destination {
        configuration_after.extend(configuration(fixture, &endpoint.log));
    }
    let requests = fs::read_to_string(&endpoint.log)
        .expect("owned service requests")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("service JSON"))
        .collect::<Vec<_>>();
    let destination_requests = destination.as_ref().map(|(endpoint, _, _)| {
        fs::read_to_string(&endpoint.log)
            .expect("owned push service requests")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("service JSON"))
            .collect::<Vec<_>>()
    });
    let payload: Value = serde_json::from_str(&result.stdout).expect("public envelope");
    let mut data = if push {
        json!([{
            "status": "published", "stream": "ssh-config-control", "branch": "topic",
            "remote": "origin", "upstream": "origin/topic", "commit": tip.to_string(),
        }])
    } else {
        json!([{
            "status": "fetched", "remote": "origin", "upstream": "origin/main", "fetched": tip.to_string(),
            "behind": 1, "worktreeUpdated": false, "published": false,
        }])
    };
    if let Some(pushed) = expected_pushed {
        data[0]["pushed"] = json!(pushed);
    }
    let mut expected_remote = remote_before.clone();
    if push {
        expected_remote.insert("refs/heads/topic".to_owned(), Some(tip.to_string()));
    }
    let mut service_valid = service_valid(&requests, &bare, &fixture.home, "upload-pack", push);
    if let Some((_, fixture, bare)) = &destination {
        service_valid &= self::service_valid(
            destination_requests.as_ref().expect("push requests"),
            bare,
            &fixture.home,
            "receive-pack",
            false,
        );
    }
    let outcome_valid = result.success
        && payload["data"] == data
        && remote_after == expected_remote
        && (!push || fetch_remote_after == fetch_remote_before);
    let envelope_valid = payload["ok"] == result.success
        && payload["command"] == args[0]
        && payload["schemaVersion"] == 2
        && payload["timingMs"].as_u64().is_some();
    let protected = protected(&before, &after, tip, push, result.success)
        && configuration_before == configuration_after;
    let journal_valid = journal_valid(&before, &after, &result, args);
    let stream_before = if push {
        Some(json_file(&before, ".sd/streams.json"))
    } else {
        None
    };
    let stream_after = if push {
        Some(json_file(&after, ".sd/streams.json"))
    } else {
        None
    };
    let undo_history = after
        .worktree
        .get(".sd/journal/undo/history.json")
        .map(|state| {
            serde_json::from_slice::<Value>(state.bytes().expect("owned undo history bytes"))
                .expect("owned undo history JSON")
        });
    let refusal_stop = refusals.iter_mut().map(Refusal::stop).collect::<Vec<_>>();
    drop(refusals);
    let endpoint_stop = endpoint.stop();
    drop(endpoint);
    let (destination_stop, destination_cleanup) =
        if let Some((mut endpoint, mut fixture, _)) = destination.take() {
            let stop = endpoint.stop();
            drop(endpoint);
            (Some(stop), Some(fixture.cleanup()))
        } else {
            (None, None)
        };
    drop(repository);
    let cleanup = fixture.cleanup();
    let evidence = json!({
        "runtime": result.runtime, "case": format!("{case:?}"), "effective": effective, "result": result,
        "before": before, "after": after, "remoteBefore": remote_before, "remoteAfter": remote_after,
        "fetchRemoteBefore": fetch_remote_before, "fetchRemoteAfter": fetch_remote_after,
        "configurationBefore": configuration_before, "configurationAfter": configuration_after,
        "streamBefore": stream_before, "streamAfter": stream_after, "requests": requests,
        "destinationRequests": destination_requests, "destinationStop": destination_stop,
        "destinationCleanup": destination_cleanup,
        "undoHistory": undo_history,
        "serviceValid": service_valid, "outcomeValid": outcome_valid, "envelopeValid": envelope_valid,
        "protected": protected, "journalValid": journal_valid,
        "refusalStop": refusal_stop, "endpointStop": endpoint_stop, "cleanup": cleanup,
    });
    println!("SSH_CONFIG_EVIDENCE={evidence}");
    assert!(cleanup.is_ok(), "SSH_CONFIG_SETUP: fixture cleanup");
    assert!(
        destination_cleanup.as_ref().is_none_or(Result::is_ok),
        "SSH_CONFIG_SETUP: destination cleanup"
    );
    evidence
}

#[test]
fn profile_and_push_url_match_public_transports() {
    let _ssh_guard = crate::ssh_test_lock()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let oracle = verify_frozen_oracle().expect("frozen oracle verified");
    println!("ORACLE={}", pinned_oracle_evidence(&oracle));
    let mut frozen = Vec::new();
    let mut native = Vec::new();
    for case in [
        Case::IdentityFile,
        Case::Alias,
        Case::UriPrecedence,
        Case::PushUrl,
    ] {
        for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
            let evidence = measure(runtime, &oracle, case);
            if ![
                "serviceValid",
                "outcomeValid",
                "envelopeValid",
                "protected",
                "journalValid",
            ]
            .iter()
            .all(|field| evidence[*field] == true)
            {
                let mismatch = json!({"runtime": evidence["runtime"], "case": format!("{case:?}")});
                match runtime {
                    ControlRuntime::Oracle => frozen.push(mismatch),
                    ControlRuntime::Native => native.push(mismatch),
                }
            }
        }
    }
    assert!(
        frozen.is_empty(),
        "SSH_CONFIG_SETUP: frozen qualification: {frozen:?}"
    );
    assert!(
        native.is_empty(),
        "G6 SSH configuration mismatches: {native:?}"
    );
}
