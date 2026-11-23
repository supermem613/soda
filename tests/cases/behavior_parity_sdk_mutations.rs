use crate::behavior_parity;
use behavior_parity::{pinned_oracle_evidence, verify_frozen_oracle, DisposableFixture};
use git2::{Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::git_engine::GitRepository;
use std::{collections::BTreeMap, fs, path::Path, process::Command, time::Instant};

const TEXT: &str = "hello \u{e9}\n";
const OPERATIONS: &[&str] = &[
    "stage",
    "path",
    "path_at",
    "detached",
    "branch",
    "reset",
    "merge_ff",
    "restore_head",
];
const FORMS: &[&str] = &[
    "plain",
    "crlf",
    "utf16le",
    "utf16be",
    "utf16bom",
    "oneshot",
    "process",
    "required_failure",
    "encoding_failure",
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn utf16(text: &str, big_endian: bool, bom: bool) -> Vec<u8> {
    let mut bytes = if bom { vec![0xfe, 0xff] } else { Vec::new() };
    for unit in text.encode_utf16() {
        bytes.extend(if big_endian {
            unit.to_be_bytes()
        } else {
            unit.to_le_bytes()
        });
    }
    bytes
}

fn work(form: &str, text: &str) -> Vec<u8> {
    match form {
        "crlf" => text.replace('\n', "\r\n").into_bytes(),
        "utf16le" | "encoding_failure" => utf16(text, false, false),
        "utf16be" => utf16(text, true, false),
        "utf16bom" => utf16(text, true, true),
        "oneshot" | "process" | "required_failure" => {
            [b"WORK:".as_slice(), text.as_bytes()].concat()
        }
        _ => text.as_bytes().to_vec(),
    }
}

fn attributes(form: &str) -> &'static str {
    match form {
        "crlf" => "tracked.txt text eol=crlf\n",
        "utf16le" | "encoding_failure" => {
            "tracked.txt text eol=lf working-tree-encoding=UTF-16LE\n"
        }
        "utf16be" => "tracked.txt text eol=lf working-tree-encoding=UTF-16BE\n",
        "utf16bom" => "tracked.txt text eol=lf working-tree-encoding=UTF-16\n",
        "oneshot" | "process" | "required_failure" => "tracked.txt filter=owned\n",
        _ => "tracked.txt -text\n",
    }
}

fn helper() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("support")
        .join("sdk_mutation_reference.mjs")
}

fn commit(repository: &Repository, parent: Oid, form: &str, bytes: &[u8], time: i64) -> Oid {
    let parent = repository.find_commit(parent).expect("SETUP parent");
    let tree = parent.tree().expect("SETUP parent tree");
    let mut builder = repository.treebuilder(Some(&tree)).expect("SETUP builder");
    for (path, bytes) in [
        ("tracked.txt", bytes),
        (".gitattributes", attributes(form).as_bytes()),
        ("protected.txt", b"protected canonical\n".as_slice()),
    ] {
        let blob = repository.blob(bytes).expect("SETUP blob");
        builder.insert(path, blob, 0o100644).expect("SETUP entry");
    }
    let tree = repository
        .find_tree(builder.write().expect("SETUP tree"))
        .expect("SETUP written tree");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(time, 0),
    )
    .expect("SETUP signature");
    repository
        .commit(
            None,
            &signature,
            &signature,
            "SDK fixture",
            &tree,
            &[&parent],
        )
        .expect("SETUP commit")
}

fn seed(fixture: &DisposableFixture, form: &str, operation: &str) -> (Oid, Oid) {
    let repository = Repository::open(&fixture.cwd).expect("SETUP repository");
    let original = repository
        .head()
        .expect("SETUP head")
        .target()
        .expect("SETUP oid");
    let start = commit(
        &repository,
        original,
        form,
        b"before \xc3\xa9\n",
        1_700_000_010,
    );
    let target_bytes = if form == "encoding_failure" && operation != "stage" {
        b"\xff".as_slice()
    } else {
        TEXT.as_bytes()
    };
    let target = commit(&repository, start, form, target_bytes, 1_700_000_011);
    repository
        .reference("refs/heads/main", start, true, "fixture")
        .expect("SETUP main");
    repository
        .reference("refs/heads/target", target, true, "fixture")
        .expect("SETUP target");
    repository
        .set_head("refs/heads/main")
        .expect("SETUP attached head");
    let tree = repository
        .find_commit(start)
        .expect("SETUP start")
        .tree()
        .expect("SETUP tree");
    let mut index = repository.index().expect("SETUP index");
    index.read_tree(&tree).expect("SETUP index tree");
    index.write().expect("SETUP index write");
    fs::write(fixture.cwd.join(".gitattributes"), attributes(form)).expect("SETUP attributes");
    let bytes = if operation == "stage" {
        if form == "encoding_failure" {
            vec![0x61]
        } else {
            work(form, TEXT)
        }
    } else {
        work(form, "before \u{e9}\n")
    };
    fs::write(fixture.cwd.join("tracked.txt"), bytes).expect("SETUP worktree");
    fs::write(fixture.cwd.join("protected.txt"), b"protected canonical\n")
        .expect("SETUP protected");
    fs::write(fixture.cwd.join("untracked.keep"), b"unrelated untracked\n")
        .expect("SETUP untracked");
    let mut config = repository.config().expect("SETUP config");
    if ["oneshot", "process", "required_failure"].contains(&form) {
        let delegate = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        let prefix = format!(
            "node \"{}\" driver \"{}\" \"{}\"",
            helper().to_string_lossy().replace('\\', "/"),
            delegate.to_string_lossy().replace('\\', "/"),
            fixture.cwd.to_string_lossy().replace('\\', "/"),
        );
        config
            .set_bool("filter.owned.required", true)
            .expect("SETUP required");
        if form == "process" {
            config
                .set_str("filter.owned.process", &format!("{prefix} process"))
                .expect("SETUP process");
        } else {
            for direction in ["clean", "smudge"] {
                let mode = if form == "required_failure" {
                    "fail"
                } else {
                    direction
                };
                config
                    .set_str(
                        &format!("filter.owned.{direction}"),
                        &format!("{prefix} {mode}"),
                    )
                    .expect("SETUP oneshot");
            }
        }
    }
    (start, target)
}

fn projection(fixture: &DisposableFixture, start: Oid, target: Oid) -> Value {
    let repository = Repository::open(&fixture.cwd).expect("STATE repository");
    let head = repository.head().expect("STATE head");
    let label = |oid: Oid| {
        if oid == start {
            "start".to_owned()
        } else if oid == target {
            "target".to_owned()
        } else {
            oid.to_string()
        }
    };
    let refs: BTreeMap<_, _> = repository
        .references()
        .expect("STATE refs")
        .map(|reference| {
            let reference = reference.expect("STATE reference");
            (
                reference.name().expect("STATE name").to_owned(),
                label(reference.target().expect("STATE ref target")),
            )
        })
        .collect();
    let index = repository.index().expect("STATE index");
    let entries: BTreeMap<_, _> = index.iter().map(|entry| {
        let bytes = repository.find_blob(entry.id).expect("STATE index blob");
        (String::from_utf8(entry.path.clone()).expect("STATE path"),
         json!({"hex": hex(bytes.content()), "mode": entry.mode, "stage": (entry.flags >> 12) & 3}))
    }).collect();
    json!({
        "head": label(head.target().expect("STATE head oid")),
        "attachment": if repository.head_detached().expect("STATE attached") { "detached" } else { head.name().expect("STATE head name") },
        "refs": refs,
        "index": entries,
        "trackedHex": match fs::read(fixture.cwd.join("tracked.txt")) {
            Ok(bytes) => Some(hex(&bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("STATE tracked: {error}"),
        },
    })
}

fn native(fixture: &DisposableFixture, operation: &str, target: Oid) -> Result<(), String> {
    let repository = GitRepository::discover(&fixture.cwd).expect("SETUP SDK repository");
    let result = match operation {
        "stage" => repository.stage_path("tracked.txt").map(|_| ()),
        "path" => repository.checkout_path(target, "tracked.txt"),
        "path_at" => repository.checkout_path_at(target, "tracked.txt"),
        "branch" => repository.checkout_branch("target"),
        "detached" => repository.checkout_detached(target),
        "reset" => repository.reset_hard(target),
        "merge_ff" => repository.merge_ff_only(target),
        "restore_head" => repository.restore_head(&target.to_string(), Some("refs/heads/main")),
        _ => panic!("unknown SDK operation"),
    };
    result.map_err(|error| error.to_string())
}

fn reference(fixture: &DisposableFixture, operation: &str, target: Oid, backend: &Path) -> Value {
    let mut command = Command::new("node");
    command
        .arg(helper())
        .arg("reference")
        .arg(backend)
        .arg(&fixture.cwd)
        .arg(operation)
        .arg(target.to_string())
        .current_dir(&fixture.cwd);
    let mut environment = BTreeMap::new();
    for name in ["HOME", "USERPROFILE", "LOCALAPPDATA"] {
        environment.insert(name, fixture.home.clone());
    }
    for name in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
        environment.insert(name, fixture.home.join("empty.gitconfig"));
    }
    command
        .envs(&environment)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH");
    let output = command.output().expect("SETUP reference launch");
    assert!(
        output.status.success(),
        "SETUP reference adapter: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("SETUP complete reference JSON")
}

fn characterize(operation: &str, form: &str) {
    let witness_bytes = include_str!("../fixtures/sdk-mutation-reference.json");
    assert_eq!(
        behavior_parity::sha256(witness_bytes.as_bytes()),
        "9cc4231ee20c4e54e01b564181fc2404ad3b30598cbb40c2a818904eb9496d7f",
        "SETUP frozen reference-only capture"
    );
    let witness: Value =
        serde_json::from_str(witness_bytes).expect("SETUP immutable reference witness");
    assert_eq!(
        witness["cases"].as_object().expect("SETUP cases").len(),
        OPERATIONS.len() * FORMS.len()
    );
    let oracle = verify_frozen_oracle().expect("SETUP frozen oracle");
    let seal = pinned_oracle_evidence(&oracle);
    let backend = oracle
        .entrypoint
        .parent()
        .expect("SETUP bundle")
        .join("chunk-5OFI3CXK.js");
    let mut observations = Vec::new();
    for runtime in ["reference", "native"] {
        let mut fixture = DisposableFixture::new(true);
        let initialization =
            soda_rs::workspace_init::initialize(&fixture.cwd, "2026-09-30T00:00:00.000Z")
                .expect("SETUP owned Soda workspace");
        assert_eq!(
            initialization.repo_path,
            fixture.cwd.to_string_lossy().as_ref(),
            "SETUP initialized repository path"
        );
        let (start, target) = seed(&fixture, form, operation);
        let before = fixture.snapshot_origin();
        let config = fs::read(fixture.cwd.join(".git").join("config")).expect("SETUP config bytes");
        let state_before = projection(&fixture, start, target);
        let now = Instant::now();
        let receipt = if runtime == "reference" {
            reference(&fixture, operation, target, &backend)
        } else {
            match native(&fixture, operation, target) {
                Ok(()) => json!({"status": 0}),
                Err(error) => json!({"status": 1, "stderr": error}),
            }
        };
        let elapsed = now.elapsed().as_millis();
        let after = fixture.snapshot_origin();
        let state = projection(&fixture, start, target);
        assert_eq!(after.profile, before.profile, "PROTECTION profile");
        assert_eq!(after.registry, before.registry, "PROTECTION registry");
        let metadata_before: BTreeMap<_, _> = before
            .worktree
            .iter()
            .filter(|(path, _)| path.starts_with(".sd/"))
            .collect();
        let metadata_after: BTreeMap<_, _> = after
            .worktree
            .iter()
            .filter(|(path, _)| path.starts_with(".sd/"))
            .collect();
        assert!(!metadata_before.is_empty(), "SETUP adopted Soda metadata");
        assert_eq!(metadata_after, metadata_before, "PROTECTION Soda metadata");
        let protected_before: BTreeMap<_, _> = before
            .worktree
            .iter()
            .filter(|(path, _)| path.as_str() != "tracked.txt")
            .collect();
        let protected_after: BTreeMap<_, _> = after
            .worktree
            .iter()
            .filter(|(path, _)| path.as_str() != "tracked.txt")
            .collect();
        assert_eq!(
            protected_after, protected_before,
            "PROTECTION all unrelated worktree paths"
        );
        assert_eq!(
            fs::read(fixture.cwd.join(".git").join("config")).expect("STATE config"),
            config,
            "PROTECTION config"
        );
        assert_eq!(
            state["index"]["protected.txt"], state_before["index"]["protected.txt"],
            "PROTECTION index"
        );
        assert_eq!(
            state["index"][".gitattributes"], state_before["index"][".gitattributes"],
            "PROTECTION attributes index"
        );
        let ok = receipt["status"] == 0;
        let conversion_diagnostic = receipt["stderr"].as_str().is_some_and(|text| {
            text.contains("owned required filter failed") || text.contains("failed to encode")
        });
        let driver_log = fixture.home.join("sdk-driver-events.jsonl");
        let driver_events: Vec<Value> = match fs::read_to_string(&driver_log) {
            Ok(text) => text
                .lines()
                .map(|line| serde_json::from_str(line).expect("DRIVER event"))
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("DRIVER log: {error}"),
        };
        let raw_index_preserved = after.index == before.index;
        let all_worktree_preserved = after.worktree == before.worktree;
        let starts: Vec<_> = driver_events
            .iter()
            .filter(|event| event["phase"] == "start")
            .collect();
        let exits: Vec<_> = driver_events
            .iter()
            .filter(|event| event["phase"] == "exit")
            .collect();
        assert_eq!(starts.len(), exits.len(), "DRIVER every start has an exit");
        let pids: Vec<_> = starts
            .iter()
            .map(|event| {
                sysinfo::Pid::from_u32(
                    u32::try_from(event["pid"].as_u64().expect("DRIVER pid"))
                        .expect("DRIVER pid range"),
                )
            })
            .collect();
        let mut processes = sysinfo::System::new();
        processes.refresh_processes(sysinfo::ProcessesToUpdate::Some(&pids), true);
        for (start, pid) in starts.iter().zip(&pids) {
            let exit = exits
                .iter()
                .find(|event| event["pid"] == start["pid"])
                .expect("DRIVER matching exit");
            assert_eq!(
                start["cwd"],
                fixture.cwd.to_string_lossy().as_ref(),
                "DRIVER owned cwd"
            );
            assert_eq!(
                exit["code"],
                if form == "required_failure" { 23 } else { 0 }
            );
            if processes.process(*pid).is_some() {
                panic!("DRIVER remains live: {pid}");
            }
        }
        let cleanup = fixture.cleanup();
        assert!(
            cleanup.is_ok(),
            "CLEANUP {runtime}/{operation}/{form}: {cleanup:?}"
        );
        if runtime == "reference" {
            let failure = ["required_failure", "encoding_failure"].contains(&form);
            if failure {
                let diagnostic = receipt["stderr"].as_str().expect("REFERENCE diagnostic");
                let expected = if form == "required_failure" {
                    "owned required filter failed"
                } else {
                    "failed to encode"
                };
                assert!(
                    diagnostic.contains(expected),
                    "REFERENCE_SETUP {operation}/{form}: {receipt}"
                );
            } else {
                assert!(ok, "REFERENCE_SETUP {operation}/{form}: {receipt}");
                let expected = if operation == "stage" {
                    TEXT.as_bytes().to_vec()
                } else {
                    work(form, TEXT)
                };
                let actual = if operation == "stage" {
                    &state["index"]["tracked.txt"]["hex"]
                } else {
                    &state["trackedHex"]
                };
                assert_eq!(
                    *actual,
                    hex(&expected),
                    "REFERENCE_SETUP conversion {operation}/{form}"
                );
            }
            if ["oneshot", "process", "required_failure"].contains(&form) {
                assert!(!starts.is_empty(), "DRIVER executed configured filter");
                assert_eq!(
                    receipt["children"]
                        .as_array()
                        .expect("DRIVER liveness")
                        .len(),
                    exits.len()
                );
            }
            let frozen = json!({
                "before": state_before,
                "state": state,
                "status": receipt["status"],
                "conversionDiagnostic": conversion_diagnostic,
                "rawIndexPreserved": raw_index_preserved,
                "allWorktreePreserved": all_worktree_preserved,
                "driverOperations": starts.iter().map(|event| event["operation"].clone()).collect::<Vec<_>>(),
            });
            assert_eq!(
                frozen,
                witness["cases"][format!("{operation}/{form}")],
                "REFERENCE_DRIFT {operation}/{form}"
            );
        }
        observations.push(json!({
            "runtime": runtime, "ok": ok, "state": state,
            "conversionDiagnostic": conversion_diagnostic,
            "before": state_before, "command": receipt,
            "initialization": initialization,
            "protected": true, "cleanup": "removed-owned-root",
            "rawIndexPreserved": raw_index_preserved,
            "allWorktreePreserved": all_worktree_preserved,
            "driverEvents": driver_events,
            "driversTerminated": true,
            "metadataFilesPreserved": metadata_before.len(),
            "elapsedMs": elapsed,
        }));
    }
    let matched = observations[0]["ok"] == observations[1]["ok"]
        && observations[0]["state"] == observations[1]["state"]
        && observations[0]["conversionDiagnostic"] == observations[1]["conversionDiagnostic"];
    assert_eq!(
        observations[0]["before"], observations[1]["before"],
        "SETUP paired inputs"
    );
    let case = format!("{operation}/{form}");
    println!(
        "SDK_MUTATION_ROW={}",
        json!({"case":case, "matched":matched, "observations":observations})
    );
    assert_eq!(
        pinned_oracle_evidence(&verify_frozen_oracle().expect("unchanged frozen oracle")),
        seal
    );
}

macro_rules! sdk_mutation_tests {
    ($(($name:ident, $operation:literal, $form:literal)),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                characterize($operation, $form);
            }
        )*
    };
}

sdk_mutation_tests! {
    (sdk_mutation_stage_plain, "stage", "plain"),
    (sdk_mutation_stage_crlf, "stage", "crlf"),
    (sdk_mutation_stage_utf16le, "stage", "utf16le"),
    (sdk_mutation_stage_utf16be, "stage", "utf16be"),
    (sdk_mutation_stage_utf16bom, "stage", "utf16bom"),
    (sdk_mutation_stage_oneshot, "stage", "oneshot"),
    (sdk_mutation_stage_process, "stage", "process"),
    (sdk_mutation_stage_required_failure, "stage", "required_failure"),
    (sdk_mutation_stage_encoding_failure, "stage", "encoding_failure"),
    (sdk_mutation_path_plain, "path", "plain"),
    (sdk_mutation_path_crlf, "path", "crlf"),
    (sdk_mutation_path_utf16le, "path", "utf16le"),
    (sdk_mutation_path_utf16be, "path", "utf16be"),
    (sdk_mutation_path_utf16bom, "path", "utf16bom"),
    (sdk_mutation_path_oneshot, "path", "oneshot"),
    (sdk_mutation_path_process, "path", "process"),
    (sdk_mutation_path_required_failure, "path", "required_failure"),
    (sdk_mutation_path_encoding_failure, "path", "encoding_failure"),
    (sdk_mutation_path_at_plain, "path_at", "plain"),
    (sdk_mutation_path_at_crlf, "path_at", "crlf"),
    (sdk_mutation_path_at_utf16le, "path_at", "utf16le"),
    (sdk_mutation_path_at_utf16be, "path_at", "utf16be"),
    (sdk_mutation_path_at_utf16bom, "path_at", "utf16bom"),
    (sdk_mutation_path_at_oneshot, "path_at", "oneshot"),
    (sdk_mutation_path_at_process, "path_at", "process"),
    (sdk_mutation_path_at_required_failure, "path_at", "required_failure"),
    (sdk_mutation_path_at_encoding_failure, "path_at", "encoding_failure"),
    (sdk_mutation_detached_plain, "detached", "plain"),
    (sdk_mutation_detached_crlf, "detached", "crlf"),
    (sdk_mutation_detached_utf16le, "detached", "utf16le"),
    (sdk_mutation_detached_utf16be, "detached", "utf16be"),
    (sdk_mutation_detached_utf16bom, "detached", "utf16bom"),
    (sdk_mutation_detached_oneshot, "detached", "oneshot"),
    (sdk_mutation_detached_process, "detached", "process"),
    (sdk_mutation_detached_required_failure, "detached", "required_failure"),
    (sdk_mutation_detached_encoding_failure, "detached", "encoding_failure"),
    (sdk_mutation_branch_plain, "branch", "plain"),
    (sdk_mutation_branch_crlf, "branch", "crlf"),
    (sdk_mutation_branch_utf16le, "branch", "utf16le"),
    (sdk_mutation_branch_utf16be, "branch", "utf16be"),
    (sdk_mutation_branch_utf16bom, "branch", "utf16bom"),
    (sdk_mutation_branch_oneshot, "branch", "oneshot"),
    (sdk_mutation_branch_process, "branch", "process"),
    (sdk_mutation_branch_required_failure, "branch", "required_failure"),
    (sdk_mutation_branch_encoding_failure, "branch", "encoding_failure"),
    (sdk_mutation_reset_plain, "reset", "plain"),
    (sdk_mutation_reset_crlf, "reset", "crlf"),
    (sdk_mutation_reset_utf16le, "reset", "utf16le"),
    (sdk_mutation_reset_utf16be, "reset", "utf16be"),
    (sdk_mutation_reset_utf16bom, "reset", "utf16bom"),
    (sdk_mutation_reset_oneshot, "reset", "oneshot"),
    (sdk_mutation_reset_process, "reset", "process"),
    (sdk_mutation_reset_required_failure, "reset", "required_failure"),
    (sdk_mutation_reset_encoding_failure, "reset", "encoding_failure"),
    (sdk_mutation_merge_ff_plain, "merge_ff", "plain"),
    (sdk_mutation_merge_ff_crlf, "merge_ff", "crlf"),
    (sdk_mutation_merge_ff_utf16le, "merge_ff", "utf16le"),
    (sdk_mutation_merge_ff_utf16be, "merge_ff", "utf16be"),
    (sdk_mutation_merge_ff_utf16bom, "merge_ff", "utf16bom"),
    (sdk_mutation_merge_ff_oneshot, "merge_ff", "oneshot"),
    (sdk_mutation_merge_ff_process, "merge_ff", "process"),
    (sdk_mutation_merge_ff_required_failure, "merge_ff", "required_failure"),
    (sdk_mutation_merge_ff_encoding_failure, "merge_ff", "encoding_failure"),
    (sdk_mutation_restore_head_plain, "restore_head", "plain"),
    (sdk_mutation_restore_head_crlf, "restore_head", "crlf"),
    (sdk_mutation_restore_head_utf16le, "restore_head", "utf16le"),
    (sdk_mutation_restore_head_utf16be, "restore_head", "utf16be"),
    (sdk_mutation_restore_head_utf16bom, "restore_head", "utf16bom"),
    (sdk_mutation_restore_head_oneshot, "restore_head", "oneshot"),
    (sdk_mutation_restore_head_process, "restore_head", "process"),
    (sdk_mutation_restore_head_required_failure, "restore_head", "required_failure"),
    (sdk_mutation_restore_head_encoding_failure, "restore_head", "encoding_failure"),
}
