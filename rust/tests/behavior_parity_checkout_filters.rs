#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, DisposableFixture,
};
use git2::{Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::git_engine::GitRepository;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn helper() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("support")
        .join("checkout_filter_fixture.mjs")
}

fn utf16(bytes: &str, big_endian: bool, bom: bool) -> Vec<u8> {
    let mut result = match (bom, big_endian) {
        (true, true) => vec![0xfe, 0xff],
        (true, false) => vec![0xff, 0xfe],
        _ => Vec::new(),
    };
    for unit in bytes.encode_utf16() {
        result.extend(if big_endian {
            unit.to_be_bytes()
        } else {
            unit.to_le_bytes()
        });
    }
    result
}

#[test]
fn checkout_forms_match_frozen_filter_and_encoding_contracts() {
    let oracle = verify_frozen_oracle().expect("frozen oracle");
    let oracle_seal = pinned_oracle_evidence(&oracle);
    let cases = [
        ("eol", "tracked.txt text eol=crlf\n", false, false),
        (
            "utf16le",
            "tracked.txt text eol=lf working-tree-encoding=UTF-16LE\n",
            false,
            false,
        ),
        (
            "utf16be",
            "tracked.txt text eol=lf working-tree-encoding=UTF-16BE\n",
            false,
            false,
        ),
        (
            "utf16bom",
            "tracked.txt text eol=lf working-tree-encoding=UTF-16\n",
            false,
            false,
        ),
        ("driver", "tracked.txt filter=owned\n", true, false),
        ("failure", "tracked.txt filter=owned\n", true, true),
        ("process", "tracked.txt filter=owned\n", true, false),
    ];
    let mut mismatches = Vec::new();
    for (name, attributes, filtered, fail) in cases {
        let mut fixture = DisposableFixture::new(true);
        let repository = Repository::open(&fixture.cwd).expect("owned repository");
        let bytes = b"hello \xc3\xa9\n";
        let work = match name {
            "utf16le" => utf16("hello \u{e9}\n", false, false),
            "utf16be" => utf16("hello \u{e9}\n", true, false),
            "utf16bom" => utf16("hello \u{e9}\n", true, true),
            "eol" => b"hello \xc3\xa9\r\n".to_vec(),
            _ => [b"WORK:".as_slice(), bytes].concat(),
        };
        let blob = repository.blob(bytes).expect("canonical blob");
        let attributes_blob = repository
            .blob(attributes.as_bytes())
            .expect("attributes blob");
        let parent = repository
            .head()
            .expect("HEAD")
            .peel_to_commit()
            .expect("commit");
        let parent_tree = parent.tree().expect("tree");
        let mut builder = repository.treebuilder(Some(&parent_tree)).expect("builder");
        builder.insert("tracked.txt", blob, 0o100644).expect("file");
        builder
            .insert(".gitattributes", attributes_blob, 0o100644)
            .expect("attributes");
        let tree_id = builder.write().expect("tree ID");
        let tree = repository.find_tree(tree_id).expect("new tree");
        let signature = Signature::new(
            "Marcus Markiewicz",
            "audit@example.invalid",
            &Time::new(1_700_000_002, 0),
        )
        .expect("signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "owned checkout form",
                &tree,
                &[&parent],
            )
            .expect("seed commit");
        let mut index = repository.index().expect("index");
        index.read_tree(&tree).expect("seed index");
        index.write().expect("write index");
        fs::write(fixture.cwd.join(".gitattributes"), attributes).expect("attributes");
        fs::write(fixture.cwd.join("tracked.txt"), &work).expect("worktree form");
        if filtered {
            let helper = helper().to_string_lossy().replace('\\', "/");
            let mut config = repository.config().expect("config");
            config
                .set_bool("filter.owned.required", true)
                .expect("required filter");
            if name == "process" {
                config
                    .set_str(
                        "filter.owned.process",
                        &format!("node \"{helper}\" process"),
                    )
                    .expect("process filter");
            } else {
                for direction in ["clean", "smudge"] {
                    let mode = if fail { "fail" } else { direction };
                    config
                        .set_str(
                            &format!("filter.owned.{direction}"),
                            &format!("node \"{helper}\" {mode}"),
                        )
                        .expect("filter command");
                }
            }
        }
        let before = fixture.snapshot_origin();
        let config_before = fs::read(repository.path().join("config")).expect("source config");
        let args = vec![
            helper().to_string_lossy().into_owned(),
            "reference".to_owned(),
            oracle
                .entrypoint
                .parent()
                .expect("bundle")
                .join("chunk-EV4QPXXP.js")
                .to_string_lossy()
                .into_owned(),
            fixture.cwd.to_string_lossy().into_owned(),
            "tracked.txt".to_owned(),
            blob.to_string(),
            hex(&work),
        ];
        let mut environment_overrides = BTreeMap::new();
        for variable in ["HOME", "USERPROFILE", "LOCALAPPDATA"] {
            environment_overrides.insert(
                variable.to_owned(),
                fixture.home.to_string_lossy().into_owned(),
            );
        }
        for variable in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
            environment_overrides.insert(
                variable.to_owned(),
                fixture
                    .home
                    .join("empty.gitconfig")
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        environment_overrides.insert("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned());
        environment_overrides.insert("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned());
        let mut command = Command::new("node");
        command
            .args(&args)
            .current_dir(&fixture.cwd)
            .envs(&environment_overrides);
        for variable in ["NODE_OPTIONS", "NODE_PATH"] {
            command.env_remove(variable);
            environment_overrides.insert(variable.to_owned(), "<removed>".to_owned());
        }
        let output = command.output().expect("owned frozen form invocation");
        let record = CommandRecord {
            runtime: "oracle",
            command: "owned worktreeForm/blobForm API",
            executable: "node".to_owned(),
            args,
            cwd: fixture.cwd.to_string_lossy().into_owned(),
            environment_overrides,
            exit_code: output.status.code(),
            success: output.status.success(),
            stdout: String::from_utf8(output.stdout).expect("complete UTF-8 form record"),
            stderr: String::from_utf8(output.stderr).expect("complete UTF-8 form errors"),
        };
        assert!(record.success, "FILTER_SETUP: {}", record.stderr);
        let reference: Value = serde_json::from_str(&record.stdout).expect("frozen form record");
        for direction in ["clean", "smudge"] {
            assert_eq!(
                reference[direction]["ok"], !fail,
                "FILTER_SETUP: {name}/{direction}: {reference}"
            );
            if !fail {
                let expected = if direction == "clean" {
                    bytes.as_slice()
                } else {
                    work.as_slice()
                };
                assert_eq!(
                    reference[direction]["hex"],
                    hex(expected),
                    "FILTER_SETUP: exact bytes"
                );
            }
        }
        let native = GitRepository::discover(&fixture.cwd).expect("native repository");
        let smudge = native
            .read_head_worktree_form("tracked.txt")
            .map(|value| value.expect("tracked file"));
        let clean = native.clean_worktree_form("tracked.txt", &work);
        let native_record = json!({
            "smudge": match smudge { Ok(bytes) => json!({"ok": true, "hex": hex(&bytes)}), Err(error) => json!({"ok": false, "error": error.to_string()}) },
            "clean": match clean { Ok(bytes) => json!({"ok": true, "hex": hex(&bytes)}), Err(error) => json!({"ok": false, "error": error.to_string()}) },
        });
        let matched = ["clean", "smudge"].iter().all(|direction| {
            if fail {
                native_record[direction]["error"]
                    .as_str()
                    .is_some_and(|error| error.contains("owned required filter failed"))
            } else {
                native_record[direction] == reference[direction]
            }
        });
        assert_eq!(
            fixture.snapshot_origin(),
            before,
            "FILTER_SETUP: protected source"
        );
        assert_eq!(
            fs::read(repository.path().join("config")).expect("retained config"),
            config_before
        );
        drop(native);
        drop(index);
        drop(tree);
        drop(builder);
        drop(parent_tree);
        drop(parent);
        drop(repository);
        let cleanup = fixture.cleanup();
        println!(
            "CHECKOUT_FILTER_EVIDENCE={}",
            json!({"case": name, "command": record, "reference": reference, "native": native_record, "matched": matched, "protected": true, "cleanup": cleanup})
        );
        assert!(cleanup.is_ok(), "FILTER_SETUP: cleanup");
        if !matched {
            mismatches.push(name);
        }
    }
    assert_eq!(
        pinned_oracle_evidence(&verify_frozen_oracle().expect("unchanged oracle")),
        oracle_seal
    );
    assert!(mismatches.is_empty(), "G7_CHECKOUT_FILTERS: {mismatches:?}");
}
