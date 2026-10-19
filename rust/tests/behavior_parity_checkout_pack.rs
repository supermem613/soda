#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlRuntime, DisposableFixture,
    VerifiedOracle,
};
use git2::{Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::dpk::{encode_archive, read_archive, DpkAction, DpkFileType, DpkManifest, DpkRecord};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

const ATTRIBUTES: &str = "*.txt text eol=crlf\n*.bin text eol=crlf\n";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn public(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    args: &[String],
) -> CommandRecord {
    let (executable, argv) = match runtime {
        ControlRuntime::Oracle => (
            "node".to_owned(),
            std::iter::once(oracle.entrypoint.to_string_lossy().into_owned())
                .chain(args.iter().cloned())
                .collect::<Vec<_>>(),
        ),
        ControlRuntime::Native => (env!("CARGO_BIN_EXE_sd").to_owned(), args.to_vec()),
    };
    let mut environment = BTreeMap::new();
    for name in ["HOME", "USERPROFILE", "LOCALAPPDATA"] {
        environment.insert(name.to_owned(), fixture.home.to_string_lossy().into_owned());
    }
    for name in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
        environment.insert(
            name.to_owned(),
            fixture
                .home
                .join("empty.gitconfig")
                .to_string_lossy()
                .into_owned(),
        );
    }
    environment.insert("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned());
    environment.insert("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned());
    let mut command = Command::new(&executable);
    command.args(&argv).current_dir(&fixture.cwd);
    for (name, value) in &environment {
        command.env(name, value);
    }
    for name in [
        "NODE_OPTIONS",
        "NODE_PATH",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        command.env_remove(name);
        environment.insert(name.to_owned(), "<removed>".to_owned());
    }
    let output = command.output().expect("G7_PACK_SETUP: invoke owned CLI");
    CommandRecord {
        runtime: match runtime {
            ControlRuntime::Oracle => "oracle",
            ControlRuntime::Native => "native",
        },
        command: "checkout pack byte-domain control",
        executable,
        args: argv,
        cwd: fixture.cwd.to_string_lossy().into_owned(),
        environment_overrides: environment,
        exit_code: output.status.code(),
        success: output.status.success(),
        stdout: String::from_utf8(output.stdout).expect("G7_PACK_SETUP: UTF8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("G7_PACK_SETUP: UTF8 stderr"),
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn seed(
    repository: &Repository,
    path: &str,
    bytes: &[u8],
    seconds: i64,
    attributes: &str,
) -> git2::Oid {
    let parent = repository
        .head()
        .expect("seed HEAD")
        .peel_to_commit()
        .expect("seed parent");
    let parent_tree = parent.tree().expect("seed parent tree");
    let mut builder = repository
        .treebuilder(Some(&parent_tree))
        .expect("seed builder");
    let blob = repository.blob(bytes).expect("seed canonical blob");
    let attributes = repository
        .blob(attributes.as_bytes())
        .expect("seed attributes");
    builder.insert(path, blob, 0o100644).expect("seed path");
    builder
        .insert(".gitattributes", attributes, 0o100644)
        .expect("seed attributes path");
    let tree_id = builder.write().expect("seed tree");
    let tree = repository.find_tree(tree_id).expect("seed written tree");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(seconds, 0),
    )
    .expect("seed signature");
    let commit = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "owned checkout pack",
            &tree,
            &[&parent],
        )
        .expect("seed commit");
    let mut index = repository.index().expect("seed index");
    index.read_tree(&tree).expect("seed index tree");
    index.write().expect("seed index write");
    commit
}

fn logical_index(repository: &Repository) -> Value {
    let mut index = repository.index().expect("read index");
    index.read(true).expect("reload actual index");
    json!(index
        .iter()
        .map(|entry| {
            json!({
                "path": String::from_utf8(entry.path).expect("UTF8 fixture path"),
                "mode": entry.mode, "oid": entry.id.to_string(), "stage": (entry.flags >> 12) & 3,
            })
        })
        .collect::<Vec<_>>())
}

fn archive(path: &Path) -> Value {
    match read_archive(path) {
        Ok(archive) => json!({
            "ok": true,
            "records": archive.manifest.records.iter().map(|record| json!({
                "action": record.action.as_str(), "type": record.file_type.as_str(),
                "depot": record.depot_path,
                "orig": record.orig.as_deref().map(hex),
                "changed": record.changed.as_deref().map(hex),
            })).collect::<Vec<_>>(),
        }),
        Err(error) => json!({"ok": false, "error": error.to_string()}),
    }
}

fn owned_bytes(path: &Path) -> Option<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("G7_PACK_SETUP: read {}: {error}", path.display()),
    }
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle, case: &str) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let binary = case.ends_with("binary");
    let path = if binary { "tracked.bin" } else { "tracked.txt" };
    let old: &[u8] = if binary { b"old\0\n" } else { b"old\n" };
    let new: &[u8] = if binary { b"new\0\n" } else { b"new\n" };
    let old_work: &[u8] = if binary { b"old\0\r\n" } else { b"old\r\n" };
    let new_work: &[u8] = if binary { b"new\0\r\n" } else { b"new\r\n" };
    let repository = Repository::open(&fixture.cwd).expect("G7_PACK_SETUP: owned repository");
    seed(&repository, path, old, 1_700_000_030, ATTRIBUTES);
    fs::write(fixture.cwd.join(".gitattributes"), ATTRIBUTES).expect("write owned attributes");
    fs::write(fixture.cwd.join(path), old_work).expect("write owned initial form");
    let mut commands = vec![public(&fixture, runtime, oracle, &strings(&["init"]))];
    let root = fixture.home.parent().expect("owned fixture root");
    let package = root.join("checkout-domain.dpk");
    let added = case.contains("add");
    let target = if added { "added.txt" } else { path };
    let historical = case == "historical-text";
    let applying = case == "apply-text";
    let shelving = case.starts_with("shelf-");
    let mut operand = "default".to_owned();
    if historical {
        operand = seed(&repository, path, new, 1_700_000_031, ATTRIBUTES).to_string();
        fs::write(fixture.cwd.join(path), new_work).expect("write owned historical worktree");
    } else if applying {
        let record = DpkRecord::new(
            0,
            DpkAction::Edit,
            DpkFileType::Text,
            format!("//depot/{path}"),
            1,
            format!("//depot/{path}"),
            Some(old.to_vec()),
            Some(new.to_vec()),
            None,
        );
        let manifest = DpkManifest::new(
            "owned",
            "marcusm",
            "owned",
            1_700_000_032,
            Vec::new(),
            vec![record],
        );
        fs::write(
            &package,
            encode_archive(&manifest).expect("encode controlled apply package"),
        )
        .expect("write controlled apply package");
    } else {
        fs::write(fixture.cwd.join(target), new_work).expect("write owned changed form");
        commands.push(public(
            &fixture,
            runtime,
            oracle,
            &strings(&["assign", "-c", "default", target]),
        ));
    }
    let init_ok = commands.iter().all(|command| command.success);
    let before = fixture.snapshot_origin();
    let index_before = logical_index(&repository);
    let config_before = fs::read(repository.path().join("config")).expect("read owned config");
    let mut evidence = Value::Null;
    let mut saved_form = Value::Null;
    if shelving {
        commands.push(public(
            &fixture,
            runtime,
            oracle,
            &strings(&["shelf", "save", "default"]),
        ));
        if commands.last().expect("save result").success {
            let envelope: Value =
                serde_json::from_str(&commands.last().expect("save result").stdout)
                    .expect("G7_PACK_SETUP: shelf JSON");
            if let Some(id) = envelope["data"][0]["id"].as_str() {
                let saved = fixture
                    .cwd
                    .join(".sd")
                    .join("shelves")
                    .join(format!("{id}.dpk"));
                evidence = archive(&saved);
                saved_form = json!({
                    "target": owned_bytes(&fixture.cwd.join(target)).as_deref().map(hex),
                    "tracked": hex(&fs::read(fixture.cwd.join(path)).expect("saved tracked form")),
                });
                commands.push(public(
                    &fixture,
                    runtime,
                    oracle,
                    &strings(&["shelf", "restore", id]),
                ));
            }
        }
    } else if applying {
        evidence = archive(&package);
        commands.push(public(
            &fixture,
            runtime,
            oracle,
            &["apply".to_owned(), package.to_string_lossy().into_owned()],
        ));
    } else {
        commands.push(public(
            &fixture,
            runtime,
            oracle,
            &[
                "pack".to_owned(),
                operand,
                "-o".to_owned(),
                package.to_string_lossy().into_owned(),
            ],
        ));
        if commands.last().expect("pack result").success {
            evidence = archive(&package);
        }
    }
    let after = fixture.snapshot_origin();
    let index_after = logical_index(&repository);
    let final_bytes = owned_bytes(&fixture.cwd.join(target));
    let canonical_changed = historical || applying;
    let expected_changed = if canonical_changed { new } else { new_work };
    let expected_original = if added { None } else { Some(hex(old)) };
    let expected_records = json!([{
        "action": if added { "add" } else { "edit" },
        "type": if binary { "binary" } else { "text" },
        "depot": format!("//depot/{target}"),
        "orig": expected_original,
        "changed": hex(expected_changed),
    }]);
    let expected_final = if shelving { expected_changed } else { new_work };
    let saved_exact = !shelving
        || (saved_form["tracked"] == hex(old_work)
            && saved_form["target"]
                == if added {
                    Value::Null
                } else {
                    json!(hex(old_work))
                });
    let mut before_users = before.worktree.clone();
    let mut after_users = after.worktree.clone();
    for files in [&mut before_users, &mut after_users] {
        files.retain(|file, _| !file.starts_with(".sd/") && file != target);
    }
    let protected = before.head == after.head
        && before.refs == after.refs
        && index_before == index_after
        && before.profile == after.profile
        && before.registry == after.registry
        && before_users == after_users
        && fs::read(repository.path().join("config")).expect("retained config") == config_before;
    let expected_state = commands.iter().all(|command| command.success)
        && evidence["ok"] == true
        && evidence["records"] == expected_records
        && final_bytes.as_deref() == Some(expected_final)
        && saved_exact;
    let row = json!({
        "case": case, "runtime": commands[0].runtime, "initOk": init_ok,
        "expectedState": expected_state, "protected": protected,
        "commands": commands, "before": before, "after": after,
        "indexBefore": index_before, "indexAfter": index_after,
        "archive": evidence, "expectedRecords": expected_records,
        "savedForm": saved_form, "savedExact": saved_exact,
        "actualFinal": final_bytes.as_deref().map(hex), "expectedFinal": hex(expected_final),
        "canonicalOld": hex(old), "canonicalNew": hex(new),
        "worktreeOld": hex(old_work), "worktreeNew": hex(new_work),
    });
    drop(repository);
    let cleanup = fixture.cleanup();
    let result = json!({"row": row, "cleanup": cleanup});
    println!("CHECKOUT_PACK_ROW={result}");
    result
}

#[test]
fn ident_submit_print_and_cross_written_historical_pack() {
    let oracle = verify_frozen_oracle().unwrap();
    let old = b"$Id$\nold \xc3\xa9\n";
    let new = b"$Id$\nnew \xc3\xa9\n";
    for producer in [ControlRuntime::Native, ControlRuntime::Oracle] {
        for encoded in [false, true] {
            let attributes = if encoded {
                "tracked.txt ident text eol=crlf working-tree-encoding=UTF-16LE\n"
            } else {
                "tracked.txt ident text eol=crlf\n"
            };
            let mut source = DisposableFixture::new(true);
            let repository = Repository::open(&source.cwd).unwrap();
            seed(&repository, "tracked.txt", old, 1_700_000_030, attributes);
            drop(repository);
            fs::write(source.cwd.join(".gitattributes"), attributes).unwrap();
            fs::write(source.cwd.join("tracked.txt"), old).unwrap();
            let initialized = public(&source, producer, &oracle, &strings(&["init"]));
            assert!(initialized.success, "IDENT init: {initialized:?}");
            let work = |canonical: &[u8], expand: bool| {
                let oid = git2::Oid::hash_object(git2::ObjectType::Blob, canonical).unwrap();
                let text = String::from_utf8(canonical.to_vec()).unwrap();
                let text = if expand {
                    text.replace("$Id$", &format!("$Id: {oid} $"))
                } else {
                    text
                };
                let text = text.replace('\n', "\r\n");
                if encoded {
                    text.encode_utf16()
                        .flat_map(u16::to_le_bytes)
                        .collect::<Vec<_>>()
                } else {
                    text.into_bytes()
                }
            };
            fs::write(source.cwd.join("tracked.txt"), work(new, true)).unwrap();
            let submit = public(
                &source,
                producer,
                &oracle,
                &strings(&["submit", "-d", "ident consumer"]),
            );
            assert!(submit.success, "IDENT submit: {submit:?}");
            let repository = Repository::open(&source.cwd).unwrap();
            let commit = repository.head().unwrap().peel_to_commit().unwrap();
            let tree = commit.tree().unwrap();
            let blob = tree.get_path(Path::new("tracked.txt")).unwrap().id();
            assert_eq!(repository.find_blob(blob).unwrap().content(), new);
            let printed = public(
                &source,
                producer,
                &oracle,
                &strings(&["print", "tracked.txt"]),
            );
            assert!(printed.success, "IDENT print: {printed:?}");
            let printed_data: Value = serde_json::from_str(&printed.stdout).unwrap();
            assert_eq!(
                printed_data["data"][0]["content"],
                std::str::from_utf8(new).unwrap()
            );
            let package = source.home.parent().unwrap().join("ident.dpk");
            let packed = public(
                &source,
                producer,
                &oracle,
                &[
                    "pack".to_owned(),
                    commit.id().to_string(),
                    "-o".to_owned(),
                    package.to_string_lossy().into_owned(),
                ],
            );
            assert!(packed.success, "IDENT historical pack: {packed:?}");
            let packed_archive = read_archive(&package).unwrap();
            let record = packed_archive
                .manifest
                .records
                .iter()
                .find(|record| record.depot_path == "//depot/tracked.txt")
                .unwrap();
            assert_eq!(record.orig.as_deref(), Some(old.as_slice()));
            assert_eq!(record.changed.as_deref(), Some(new.as_slice()));
            let consumer = match producer {
                ControlRuntime::Oracle => ControlRuntime::Native,
                ControlRuntime::Native => ControlRuntime::Oracle,
            };
            let mut recipient = DisposableFixture::new(true);
            let recipient_repository = Repository::open(&recipient.cwd).unwrap();
            seed(
                &recipient_repository,
                "tracked.txt",
                old,
                1_700_000_030,
                attributes,
            );
            fs::write(recipient.cwd.join(".gitattributes"), attributes).unwrap();
            fs::write(recipient.cwd.join("tracked.txt"), work(old, true)).unwrap();
            let initialized = public(&recipient, consumer, &oracle, &strings(&["init"]));
            assert!(initialized.success, "IDENT recipient init: {initialized:?}");
            let before = recipient.snapshot_origin();
            let index_before = logical_index(&recipient_repository);
            let applied = public(
                &recipient,
                consumer,
                &oracle,
                &[
                    "apply".to_owned(),
                    package.to_string_lossy().into_owned(),
                    "-c".to_owned(),
                    "imported".to_owned(),
                ],
            );
            let actual = fs::read(recipient.cwd.join("tracked.txt")).unwrap();
            let after = recipient.snapshot_origin();
            let index_after = logical_index(&recipient_repository);
            drop(recipient_repository);
            recipient.cleanup().unwrap();
            drop(tree);
            drop(commit);
            drop(repository);
            source.cleanup().unwrap();
            assert!(applied.success, "IDENT cross-written apply: {applied:?}");
            assert_eq!(
                actual,
                work(new, matches!(consumer, ControlRuntime::Oracle)),
                "IDENT source-specific recipient bytes"
            );
            assert_eq!(after.head, before.head);
            assert_eq!(after.refs, before.refs);
            assert_eq!(index_after, index_before);
            println!("IDENT_PUBLIC={producer:?}; encoded={encoded}; two-owned-roots-removed");
        }
    }
}

#[test]
fn encoded_text_delete_matches_frozen_apply() {
    let oracle = verify_frozen_oracle().unwrap();
    let attributes = "tracked.txt text working-tree-encoding=UTF-16LE\n";
    for runtime in [ControlRuntime::Native, ControlRuntime::Oracle] {
        let mut fixture = DisposableFixture::new(true);
        let repository = Repository::open(&fixture.cwd).unwrap();
        seed(
            &repository,
            "tracked.txt",
            b"old\n",
            1_700_000_030,
            attributes,
        );
        fs::write(fixture.cwd.join(".gitattributes"), attributes).unwrap();
        fs::write(fixture.cwd.join("tracked.txt"), b"o\0l\0d\0\n\0").unwrap();
        let initialized = public(&fixture, runtime, &oracle, &strings(&["init"]));
        assert!(initialized.success, "encoded delete init: {initialized:?}");
        let manifest = DpkManifest::new(
            "encoded-delete",
            "marcusm",
            "owned",
            1_700_000_031,
            Vec::new(),
            vec![DpkRecord::new(
                0,
                DpkAction::Delete,
                DpkFileType::Text,
                "//depot/tracked.txt",
                1,
                "//depot/tracked.txt",
                Some(b"old\n".to_vec()),
                None,
                None,
            )],
        );
        let package = fixture.home.parent().unwrap().join("delete.dpk");
        fs::write(&package, encode_archive(&manifest).unwrap()).unwrap();
        let before = fixture.snapshot_origin();
        let index_before = logical_index(&repository);
        let applied = public(
            &fixture,
            runtime,
            &oracle,
            &[
                "apply".to_owned(),
                package.to_string_lossy().into_owned(),
                "-c".to_owned(),
                "imported".to_owned(),
            ],
        );
        let after = fixture.snapshot_origin();
        let index_after = logical_index(&repository);
        let pending: Value = serde_json::from_slice(
            &fs::read(fixture.cwd.join(".sd/worktrees/main/pending.json")).unwrap(),
        )
        .unwrap();
        drop(repository);
        fixture.cleanup().unwrap();
        assert!(applied.success, "encoded delete apply: {applied:?}");
        assert_eq!(
            pending["changelists"]["imported"]["files"][0]["action"],
            "delete"
        );
        assert_eq!(after.head, before.head);
        assert_eq!(after.refs, before.refs);
        assert_eq!(index_after, index_before);
        let mut expected = before.worktree;
        expected.remove("tracked.txt");
        expected.retain(|path, _| !path.starts_with(".sd/"));
        let mut actual = after.worktree;
        actual.retain(|path, _| !path.starts_with(".sd/"));
        assert_eq!(actual, expected);
    }
}

#[test]
fn checkout_pack_matches_frozen_byte_domains() {
    let oracle = verify_frozen_oracle().expect("G7_PACK_SETUP: frozen oracle");
    let before = pinned_oracle_evidence(&oracle);
    let cases = [
        "pending-add-text",
        "pending-edit-text",
        "pending-edit-binary",
        "historical-text",
        "apply-text",
        "shelf-add-text",
        "shelf-edit-text",
        "shelf-edit-binary",
    ];
    let mut frozen = Vec::new();
    let mut native = Vec::new();
    for case in cases {
        frozen.push(measure(ControlRuntime::Oracle, &oracle, case));
        native.push(measure(ControlRuntime::Native, &oracle, case));
    }
    let after =
        pinned_oracle_evidence(&verify_frozen_oracle().expect("G7_PACK_SETUP: retained oracle"));
    let setup_errors = frozen
        .iter()
        .filter(|value| value["row"]["initOk"] != true || value["row"]["expectedState"] != true)
        .chain(native.iter().filter(|value| value["row"]["initOk"] != true))
        .collect::<Vec<_>>();
    let protection_errors = frozen
        .iter()
        .chain(&native)
        .filter(|value| value["row"]["protected"] != true)
        .collect::<Vec<_>>();
    let cleanup_errors = frozen
        .iter()
        .chain(&native)
        .filter(|value| value["cleanup"] != json!({"Ok": null}))
        .collect::<Vec<_>>();
    let mismatches = native
        .iter()
        .filter(|value| value["row"]["expectedState"] != true)
        .collect::<Vec<_>>();
    println!(
        "G7_PACK_FORMS_EVIDENCE={}",
        json!({
            "frozenRows": frozen.len(), "nativeRows": native.len(),
            "ownedFixtures": frozen.len() + native.len(), "oracleBefore": before, "oracleAfter": after,
            "setupErrors": setup_errors, "protectionErrors": protection_errors,
            "cleanupErrors": cleanup_errors, "mismatches": mismatches,
        })
    );
    assert!(
        setup_errors.is_empty()
            && protection_errors.is_empty()
            && cleanup_errors.is_empty()
            && before == after,
        "G7_PACK_SETUP: qualification, protection, cleanup or oracle failure"
    );
    assert!(
        mismatches.is_empty(),
        "G7_PACK_FORMS: native facets or restored bytes differ from frozen"
    );
}
