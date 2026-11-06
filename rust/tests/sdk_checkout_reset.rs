#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

pub mod fixtures {
    use super::behavior_parity::{
        self, verify_frozen_oracle, ControlCommand, ControlRuntime, DisposableFixture,
    };
    use git2::{Oid, Repository, Signature, Time};
    use serde_json::{json, Value};
    use soda_rs::git_engine::GitRepository;
    use soda_rs::{checkout_form::CheckoutFormError, git_engine::GitRepositoryError};
    use std::{collections::BTreeMap, fs, path::Path, process::Command};

    const TEXT: &str = "hello \u{e9}\n";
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

    fn work(form: &str, text: &str) -> Vec<u8> {
        match form {
            "crlf" => text.replace('\n', "\r\n").into_bytes(),
            "utf16le" | "utf16be" | "utf16bom" | "encoding_failure" => {
                let mut bytes = if form == "utf16bom" {
                    vec![0xfe, 0xff]
                } else {
                    Vec::new()
                };
                for unit in text.encode_utf16() {
                    bytes.extend(if form == "utf16le" || form == "encoding_failure" {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    });
                }
                bytes
            }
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

    fn seed(fixture: &DisposableFixture, form: &str) -> (Oid, Oid) {
        let repository = Repository::open(&fixture.cwd).unwrap();
        let mut parent = repository.head().unwrap().target().unwrap();
        let mut commits = Vec::new();
        let target_bytes = if form == "encoding_failure" {
            b"\xff".as_slice()
        } else {
            TEXT.as_bytes()
        };
        for (bytes, time) in [
            (b"before \xc3\xa9\n".as_slice(), 1_700_000_010),
            (target_bytes, 1_700_000_011),
        ] {
            let parent_commit = repository.find_commit(parent).unwrap();
            let tree = parent_commit.tree().unwrap();
            let mut builder = repository.treebuilder(Some(&tree)).unwrap();
            for (path, bytes) in [
                ("tracked.txt", bytes),
                (".gitattributes", attributes(form).as_bytes()),
                ("protected.txt", b"protected canonical\n".as_slice()),
            ] {
                builder
                    .insert(path, repository.blob(bytes).unwrap(), 0o100644)
                    .unwrap();
            }
            let tree = repository.find_tree(builder.write().unwrap()).unwrap();
            let signature = Signature::new(
                "Marcus Markiewicz",
                "audit@example.invalid",
                &Time::new(time, 0),
            )
            .unwrap();
            parent = repository
                .commit(
                    None,
                    &signature,
                    &signature,
                    "SDK fixture",
                    &tree,
                    &[&parent_commit],
                )
                .unwrap();
            commits.push(parent);
        }
        let (start, target) = (commits[0], commits[1]);
        for (name, oid) in [("main", start), ("target", target)] {
            repository
                .reference(&format!("refs/heads/{name}"), oid, true, "fixture")
                .unwrap();
        }
        repository.set_head("refs/heads/main").unwrap();
        let mut index = repository.index().unwrap();
        index
            .read_tree(&repository.find_commit(start).unwrap().tree().unwrap())
            .unwrap();
        index.write().unwrap();
        fs::write(fixture.cwd.join(".gitattributes"), attributes(form)).unwrap();
        fs::write(
            fixture.cwd.join("tracked.txt"),
            work(form, "before \u{e9}\n"),
        )
        .unwrap();
        fs::write(fixture.cwd.join("protected.txt"), b"protected canonical\n").unwrap();
        fs::write(fixture.cwd.join("untracked.keep"), b"unrelated untracked\n").unwrap();
        if ["oneshot", "process", "required_failure"].contains(&form) {
            let support = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("support");
            let prefix = format!(
                "node \"{}\" driver \"{}\" \"{}\"",
                support
                    .join("sdk_mutation_reference.mjs")
                    .to_string_lossy()
                    .replace('\\', "/"),
                support
                    .join("checkout_filter_fixture.mjs")
                    .to_string_lossy()
                    .replace('\\', "/"),
                fixture.cwd.to_string_lossy().replace('\\', "/")
            );
            let mut config = repository.config().unwrap();
            config.set_bool("filter.owned.required", true).unwrap();
            if form == "process" {
                config
                    .set_str("filter.owned.process", &format!("{prefix} process"))
                    .unwrap();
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
                        .unwrap();
                }
            }
        }
        (start, target)
    }

    fn projection(fixture: &DisposableFixture, start: Oid, target: Oid) -> Value {
        let repository = Repository::open(&fixture.cwd).unwrap();
        let head = repository.head().unwrap();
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
            .unwrap()
            .map(|reference| {
                let reference = reference.unwrap();
                (
                    reference.name().unwrap().to_owned(),
                    label(reference.target().unwrap()),
                )
            })
            .collect();
        let index = repository.index().unwrap();
        let entries: BTreeMap<_,_> = index.iter().map(|entry| {
            let bytes = repository.find_blob(entry.id).unwrap();
            (String::from_utf8(entry.path.clone()).unwrap(), json!({"hex":hex(bytes.content()),"mode":entry.mode,"stage":(entry.flags >> 12) & 3}))
        }).collect();
        json!({
            "head":label(head.target().unwrap()),
            "attachment":if repository.head_detached().unwrap() { "detached" } else { head.name().unwrap() },
            "refs":refs,"index":entries,
            "trackedHex":match fs::read(fixture.cwd.join("tracked.txt")) {
                Ok(bytes)=>Some(hex(&bytes)),
                Err(error) if error.kind()==std::io::ErrorKind::NotFound=>None,
                Err(error)=>panic!("STATE tracked: {error}"),
            },
        })
    }

    fn reference(
        fixture: &DisposableFixture,
        operation: &str,
        target: Oid,
        backend: &Path,
    ) -> Value {
        let output = Command::new("node")
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests")
                    .join("support")
                    .join("sdk_mutation_reference.mjs"),
            )
            .arg("reference")
            .arg(backend)
            .arg(&fixture.cwd)
            .arg(operation)
            .arg(target.to_string())
            .current_dir(&fixture.cwd)
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env("LOCALAPPDATA", &fixture.home)
            .env("GIT_CONFIG_GLOBAL", fixture.home.join("empty.gitconfig"))
            .env("GIT_CONFIG_SYSTEM", fixture.home.join("empty.gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH")
            .output()
            .expect("REFERENCE launch");
        assert!(
            output.status.success(),
            "REFERENCE adapter: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("REFERENCE complete JSON")
    }

    const NONSTAGE: &[&str] = &[
        "path",
        "path_at",
        "detached",
        "branch",
        "reset",
        "merge_ff",
        "restore_head",
    ];

    fn child(operation: &str) {
        let cwd = std::env::current_dir().expect("CHILD cwd");
        let binding_path = cwd.join(".git").join("sdk-checkout-dispatch.json");
        let binding: Value = serde_json::from_slice(
            &fs::read(&binding_path).expect("CHILD dispatch binding is required"),
        )
        .expect("CHILD dispatch binding JSON");
        let pid = sysinfo::Pid::from_u32(std::process::id());
        let mut processes = sysinfo::System::new();
        processes.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        let parent = processes
            .process(pid)
            .and_then(sysinfo::Process::parent)
            .expect("CHILD dispatch binding parent");
        assert_eq!(
            binding["parentPid"],
            parent.as_u32(),
            "CHILD dispatch binding parent identity"
        );
        assert_eq!(
            binding["cwd"],
            fs::canonicalize(&cwd).unwrap().to_string_lossy().as_ref(),
            "CHILD dispatch binding owned path"
        );
        assert_eq!(
            binding["operation"], operation,
            "CHILD dispatch binding operation"
        );
        assert_eq!(
            binding["executable"],
            fs::canonicalize(std::env::current_exe().unwrap())
                .unwrap()
                .to_string_lossy()
                .as_ref(),
            "CHILD dispatch binding executable"
        );
        fs::remove_file(binding_path).expect("CHILD consume one-use dispatch binding");
        let repository = Repository::open(&cwd).expect("CHILD owned repository");
        let target = repository
            .find_reference("refs/heads/target")
            .unwrap()
            .target()
            .unwrap();
        let sdk = GitRepository::discover(&cwd).expect("CHILD SDK");
        let result = match operation {
            "path" => sdk.checkout_path(target, "tracked.txt"),
            "path_at" => sdk.checkout_path_at(target, "tracked.txt"),
            "branch" => sdk.checkout_branch("target"),
            "detached" => sdk.checkout_detached(target),
            "reset" => sdk.reset_hard(target),
            "merge_ff" => sdk.merge_ff_only(target),
            "restore_head" => sdk.restore_head(&target.to_string(), Some("refs/heads/main")),
            _ => panic!("CHILD unknown operation"),
        };
        let receipt = match result {
            Ok(()) => json!({"status":0,"error":null,"conversionError":false}),
            Err(error) => json!({
                "status":1,
                "error":error.to_string(),
                "conversionError":matches!(error, GitRepositoryError::CheckoutForm(
                    CheckoutFormError::FilterFailed { .. }
                    | CheckoutFormError::MalformedWorkingTreeEncoding { .. }
                )),
            }),
        };
        println!("SDK_CHECKOUT_CHILD={receipt}");
    }

    macro_rules! child_test {
        ($name:ident, $operation:literal) => {
            #[test]
            #[ignore = "Owned child process for the focused SDK checkout contract"]
            fn $name() {
                child($operation);
            }
        };
    }
    child_test!(child_path, "path");
    child_test!(child_path_at, "path_at");
    child_test!(child_detached, "detached");
    child_test!(child_branch, "branch");
    child_test!(child_reset, "reset");
    child_test!(child_merge_ff, "merge_ff");
    child_test!(child_restore_head, "restore_head");

    fn run_native(fixture: &DisposableFixture, operation: &str) -> Value {
        let binding = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(fixture.cwd.join(".git").join("sdk-checkout-dispatch.json"))
            .expect("CHILD create owned dispatch binding");
        serde_json::to_writer(
            binding,
            &json!({
                "parentPid":std::process::id(),
                "cwd":fs::canonicalize(&fixture.cwd).unwrap().to_string_lossy(),
                "operation":operation,
                "executable":fs::canonicalize(std::env::current_exe().unwrap()).unwrap().to_string_lossy(),
            }),
        )
        .expect("CHILD write owned dispatch binding");
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("fixtures::child_{operation}"),
                "--ignored",
                "--nocapture",
            ])
            .current_dir(&fixture.cwd)
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env("LOCALAPPDATA", &fixture.home)
            .env("GIT_CONFIG_GLOBAL", fixture.home.join("empty.gitconfig"))
            .env("GIT_CONFIG_SYSTEM", fixture.home.join("empty.gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("CHILD launch");
        assert!(
            output.status.success(),
            "CHILD harness failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).expect("CHILD UTF8");
        let line = stdout
            .lines()
            .find_map(|line| line.strip_prefix("SDK_CHECKOUT_CHILD="))
            .expect("CHILD complete receipt");
        let mut receipt: Value = serde_json::from_str(line).unwrap();
        receipt["stderr"] = String::from_utf8(output.stderr)
            .expect("CHILD stderr UTF8")
            .into();
        receipt
    }

    #[test]
    fn sdk_checkout_child_dispatch_is_owned() {
        let oracle = verify_frozen_oracle().expect("SETUP oracle");
        let mut fixture = DisposableFixture::new(true);
        assert!(
            fixture
                .run(ControlRuntime::Native, ControlCommand::Init, &oracle)
                .success
        );
        seed(&fixture, "plain");
        let before = fixture.snapshot_origin();
        let mut receipts = Vec::new();
        for operation in NONSTAGE {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!("fixtures::child_{operation}"),
                    "--ignored",
                    "--nocapture",
                ])
                .current_dir(&fixture.cwd)
                .output()
                .expect("CHILD unbound launch");
            receipts.push((
                output.status.code(),
                String::from_utf8(output.stderr).unwrap(),
            ));
        }
        let after = fixture.snapshot_origin();
        fixture.cleanup().expect("CLEANUP unbound child fixture");
        for (status, stderr) in receipts {
            assert_eq!(status, Some(101), "CHILD_BOUNDARY_REFUSAL");
            assert!(
                stderr.contains("CHILD dispatch binding"),
                "CHILD_BOUNDARY_DIAGNOSTIC"
            );
        }
        assert_eq!(after, before, "CHILD_BOUNDARY_PRESERVATION");
        println!("SDK_CHECKOUT_CHILD_BOUNDARY=7-refusals-state-preserved-owned-root-removed");
    }

    fn driver_receipt(fixture: &DisposableFixture) -> Vec<Value> {
        let events: Vec<Value> =
            match fs::read_to_string(fixture.home.join("sdk-driver-events.jsonl")) {
                Ok(text) => text
                    .lines()
                    .map(|line| serde_json::from_str(line).expect("DRIVER JSON"))
                    .collect(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(error) => panic!("DRIVER log: {error}"),
            };
        let starts: Vec<_> = events
            .iter()
            .filter(|event| event["phase"] == "start")
            .collect();
        let exits: Vec<_> = events
            .iter()
            .filter(|event| event["phase"] == "exit")
            .collect();
        assert_eq!(starts.len(), exits.len(), "DRIVER all exits");
        let pids: Vec<_> = starts
            .iter()
            .map(|event| {
                sysinfo::Pid::from_u32(u32::try_from(event["pid"].as_u64().unwrap()).unwrap())
            })
            .collect();
        let mut processes = sysinfo::System::new();
        processes.refresh_processes(sysinfo::ProcessesToUpdate::Some(&pids), true);
        for (event, pid) in starts.iter().zip(pids) {
            let exit = exits
                .iter()
                .find(|exit| exit["pid"] == event["pid"])
                .unwrap();
            assert_eq!(event["cwd"], fixture.cwd.to_string_lossy().as_ref());
            assert_eq!(
                exit["code"],
                if event["operation"] == "fail" { 23 } else { 0 }
            );
            assert!(processes.process(pid).is_none(), "DRIVER live {pid}");
        }
        events
    }

    fn change_target_attributes(fixture: &DisposableFixture, target: Oid, text: &str) -> Oid {
        let repository = Repository::open(&fixture.cwd).unwrap();
        let old = repository.find_commit(target).unwrap();
        let old_tree = old.tree().unwrap();
        let mut builder = repository.treebuilder(Some(&old_tree)).unwrap();
        builder
            .insert(
                ".gitattributes",
                repository.blob(text.as_bytes()).unwrap(),
                0o100644,
            )
            .unwrap();
        let tree = repository.find_tree(builder.write().unwrap()).unwrap();
        let signature = old.author();
        let parents: Vec<_> = old.parents().collect();
        let parent_refs: Vec<_> = parents.iter().collect();
        let replacement = repository
            .commit(
                None,
                &signature,
                &signature,
                "attribute selection",
                &tree,
                &parent_refs,
            )
            .unwrap();
        repository
            .reference(
                "refs/heads/target",
                replacement,
                true,
                "attribute selection",
            )
            .unwrap();
        replacement
    }

    fn ordered_commit(
        repository: &Repository,
        source: Oid,
        parent: Option<Oid>,
        content: &[u8],
    ) -> Oid {
        let old = repository.find_commit(source).unwrap();
        let old_tree = old.tree().unwrap();
        let mut builder = repository.treebuilder(Some(&old_tree)).unwrap();
        for name in ["aa.txt", "zz.txt"] {
            builder
                .insert(name, repository.blob(content).unwrap(), 0o100644)
                .unwrap();
        }
        let tree = repository.find_tree(builder.write().unwrap()).unwrap();
        let signature = old.author();
        let parents = match parent {
            Some(parent) => vec![repository.find_commit(parent).unwrap()],
            None => old.parents().collect(),
        };
        let parent_refs: Vec<_> = parents.iter().collect();
        repository
            .commit(
                None,
                &signature,
                &signature,
                "ordered checkout",
                &tree,
                &parent_refs,
            )
            .unwrap()
    }

    fn assert_reference_qualification(section: &str, key: &str, row: &Value) {
        let bytes = include_bytes!("fixtures/sdk-checkout-reference.json");
        assert_eq!(
            behavior_parity::sha256(bytes),
            "4400f2b6b81b08f8f9da08d7e124beffa10b0ab3f4e9e1f3f97dac42b6ba26c9",
            "SETUP reference-only attribute/order capture"
        );
        let expected: Value = serde_json::from_slice(bytes).unwrap();
        let stderr = row["receipt"]["stderr"].as_str().unwrap();
        let diagnostic = if stderr.contains("owned required filter failed") {
            "required-smudge"
        } else if stderr.contains("Your local changes") {
            "local-changes"
        } else {
            "success"
        };
        let mut actual = json!({
            "before":row["before"], "state":row["state"], "status":row["receipt"]["status"],
            "diagnostic":diagnostic, "rawIndexPreserved":row["rawIndexPreserved"],
            "allWorktreePreserved":row["allWorktreePreserved"],
            "driverOperations":row["driverEvents"].as_array().unwrap().iter()
                .filter(|event|event["phase"]=="start").map(|event|event["operation"].clone()).collect::<Vec<_>>(),
        });
        if section == "ordered" {
            actual["aaHex"] = row["aaHex"].clone();
            actual["zzHex"] = row["zzHex"].clone();
        }
        assert_eq!(
            actual, expected[section][key],
            "REFERENCE_DRIFT {section}/{key}"
        );
    }

    #[test]
    fn sdk_checkout_reference_failure_order() {
        let oracle = verify_frozen_oracle().expect("SETUP oracle");
        let backend = oracle
            .entrypoint
            .parent()
            .unwrap()
            .join("chunk-5OFI3CXK.js");
        for operation in NONSTAGE {
            let mut fixture = DisposableFixture::new(true);
            assert!(
                fixture
                    .run(ControlRuntime::Native, ControlCommand::Init, &oracle)
                    .success
            );
            let (start, target) = seed(&fixture, "required_failure");
            let repository = Repository::open(&fixture.cwd).unwrap();
            let start = ordered_commit(&repository, start, None, b"old\n");
            let target = ordered_commit(&repository, target, Some(start), b"new\n");
            for (name, oid) in [("main", start), ("target", target)] {
                repository
                    .reference(&format!("refs/heads/{name}"), oid, true, "ordered checkout")
                    .unwrap();
            }
            let mut index = repository.index().unwrap();
            index
                .read_tree(&repository.find_commit(start).unwrap().tree().unwrap())
                .unwrap();
            index.write().unwrap();
            for name in ["aa.txt", "zz.txt"] {
                fs::write(fixture.cwd.join(name), b"old\n").unwrap();
            }
            let mut config = repository.config().unwrap();
            let smudge = config.get_string("filter.owned.smudge").unwrap();
            assert!(smudge.ends_with(" fail"));
            config
                .set_str(
                    "filter.owned.clean",
                    &format!("{} clean", smudge.strip_suffix(" fail").unwrap()),
                )
                .unwrap();
            drop(config);
            drop(index);
            drop(repository);
            let before = fixture.snapshot_origin();
            let state_before = projection(&fixture, start, target);
            let config = fs::read(fixture.cwd.join(".git").join("config")).unwrap();
            let receipt = reference(&fixture, operation, target, &backend);
            assert_eq!(receipt["status"], 128, "REFERENCE required-smudge failure");
            assert!(receipt["stderr"]
                .as_str()
                .unwrap()
                .contains("owned required filter failed"));
            let state = projection(&fixture, start, target);
            let after = fixture.snapshot_origin();
            assert_eq!(after.profile, before.profile);
            assert_eq!(after.registry, before.registry);
            assert_eq!(
                fs::read(fixture.cwd.join(".git").join("config")).unwrap(),
                config
            );
            for (name, value) in &before.worktree {
                if !["aa.txt", "tracked.txt", "zz.txt"].contains(&name.as_str()) {
                    assert_eq!(
                        after.worktree.get(name),
                        Some(value),
                        "PROTECTION ordered {name}"
                    );
                }
            }
            let aa = fs::read(fixture.cwd.join("aa.txt")).unwrap();
            let zz = fs::read(fixture.cwd.join("zz.txt")).unwrap();
            let events = driver_receipt(&fixture);
            fixture.cleanup().expect("CLEANUP ordered fixture");
            let row = json!({
                    "operation":operation,"before":state_before,"state":state,"receipt":receipt,
                    "aaHex":hex(&aa),"zzHex":hex(&zz),"rawIndexPreserved":after.index==before.index,
                    "allWorktreePreserved":after.worktree==before.worktree,
                    "driverEvents":events,"protected":true,"driversTerminated":true,
                    "cleanup":"removed-owned-root"
            });
            assert_reference_qualification("ordered", operation, &row);
            println!("SDK_CHECKOUT_ORDER={row}");
        }
    }

    #[test]
    fn sdk_checkout_reference_attribute_selection() {
        let oracle = verify_frozen_oracle().expect("SETUP oracle");
        let backend = oracle
            .entrypoint
            .parent()
            .unwrap()
            .join("chunk-5OFI3CXK.js");
        for operation in NONSTAGE {
            for selection in ["target-change", "worktree-change", "index-fallback"] {
                let mut fixture = DisposableFixture::new(true);
                assert!(
                    fixture
                        .run(ControlRuntime::Native, ControlCommand::Init, &oracle)
                        .success
                );
                let (start, target) = seed(&fixture, "utf16be");
                let target = change_target_attributes(&fixture, target, attributes("utf16le"));
                match selection {
                    "worktree-change" => {
                        fs::write(fixture.cwd.join(".gitattributes"), attributes("crlf")).unwrap();
                    }
                    "index-fallback" => {
                        fs::remove_file(fixture.cwd.join(".gitattributes")).unwrap();
                    }
                    "target-change" => {}
                    _ => unreachable!(),
                }
                let before = fixture.snapshot_origin();
                let state_before = projection(&fixture, start, target);
                let config = fs::read(fixture.cwd.join(".git").join("config")).unwrap();
                let receipt = reference(&fixture, operation, target, &backend);
                let state = projection(&fixture, start, target);
                let after = fixture.snapshot_origin();
                assert_eq!(
                    after.profile, before.profile,
                    "PROTECTION attribute profile"
                );
                assert_eq!(
                    after.registry, before.registry,
                    "PROTECTION attribute registry"
                );
                assert_eq!(
                    fs::read(fixture.cwd.join(".git").join("config")).unwrap(),
                    config
                );
                for (path, value) in &before.worktree {
                    if path != "tracked.txt" && path != ".gitattributes" {
                        assert_eq!(after.worktree.get(path), Some(value), "PROTECTION {path}");
                    }
                }
                let events = driver_receipt(&fixture);
                fixture.cleanup().expect("CLEANUP attribute fixture");
                let row = json!({"operation":operation,"selection":selection,"before":state_before,
                        "state":state,"receipt":receipt,"driverEvents":events,"protected":true,
                        "rawIndexPreserved":after.index == before.index,
                        "allWorktreePreserved":after.worktree == before.worktree,
                        "cleanup":"removed-owned-root"});
                assert_reference_qualification(
                    "attributes",
                    &format!("{operation}/{selection}"),
                    &row,
                );
                println!("SDK_CHECKOUT_ATTRIBUTES={row}");
            }
        }
    }

    #[test]
    #[ignore = "Qualified checkout/reset parity RED. Integration design is not yet accepted."]
    fn sdk_checkout_immutable_contract() {
        let witness_bytes = include_bytes!("fixtures/sdk-mutation-reference.json");
        assert_eq!(
            behavior_parity::sha256(witness_bytes),
            "9cc4231ee20c4e54e01b564181fc2404ad3b30598cbb40c2a818904eb9496d7f"
        );
        let witness: Value = serde_json::from_slice(witness_bytes).unwrap();
        let oracle = verify_frozen_oracle().expect("SETUP oracle");
        let mut gaps = Vec::new();
        for operation in NONSTAGE {
            for form in FORMS {
                let mut fixture = DisposableFixture::new(true);
                let initialized =
                    fixture.run(ControlRuntime::Native, ControlCommand::Init, &oracle);
                assert!(initialized.success, "SETUP init {initialized:?}");
                let (start, target) = seed(&fixture, form);
                let before = fixture.snapshot_origin();
                let state_before = projection(&fixture, start, target);
                let config_path = fixture.cwd.join(".git").join("config");
                let config = fs::read(&config_path).unwrap();
                let receipt = run_native(&fixture, operation);
                let after = fixture.snapshot_origin();
                let state = projection(&fixture, start, target);
                assert_eq!(after.profile, before.profile, "PROTECTION profile");
                assert_eq!(after.registry, before.registry, "PROTECTION registry");
                assert_eq!(fs::read(config_path).unwrap(), config, "PROTECTION config");
                let protected = |snapshot: &behavior_parity::OriginSnapshot| {
                    snapshot
                        .worktree
                        .iter()
                        .filter(|(path, _)| path.as_str() != "tracked.txt")
                        .map(|(path, value)| (path.clone(), value.clone()))
                        .collect::<BTreeMap<_, _>>()
                };
                assert_eq!(
                    protected(&after),
                    protected(&before),
                    "PROTECTION worktree/Soda"
                );
                let events = driver_receipt(&fixture);
                let diagnostic = receipt["conversionError"] == true
                    || receipt["stderr"]
                        .as_str()
                        .unwrap()
                        .contains("failed to encode");
                let actual = json!({
                    "before":state_before, "state":state, "status":receipt["status"],
                    "conversionDiagnostic":diagnostic,
                    "rawIndexPreserved":after.index == before.index,
                    "allWorktreePreserved":after.worktree == before.worktree,
                });
                let case = format!("{operation}/{form}");
                let mut expected = witness["cases"][&case].clone();
                expected.as_object_mut().unwrap().remove("driverOperations");
                expected["status"] = if expected["status"] == 0 { 0 } else { 1 }.into();
                let matched = actual == expected;
                fixture.cleanup().expect("CLEANUP owned root");
                println!(
                    "SDK_CHECKOUT_ROW={}",
                    json!({"case":case,"matched":matched,"actual":actual,"receipt":receipt,
                        "driverEvents":events,"driversTerminated":true,"protected":true,
                        "cleanup":"removed-owned-root"})
                );
                if !matched {
                    gaps.push(case);
                }
            }
        }
        assert!(gaps.is_empty(), "G7_SDK_CHECKOUT_RESET_PARITY: {gaps:?}");
    }
}
