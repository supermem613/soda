#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlRuntime, DisposableFixture,
    VerifiedOracle,
};
use git2::{ObjectType, Oid, Repository, Signature, Time};
use serde_json::{json, Value};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::Command;

const OLD: &[u8] = b"old \xc3\xa9\n";
const NEW: &[u8] = b"new \xc3\xa9\n";

fn snapshot(fixture: &DisposableFixture) -> Result<Value, Box<dyn Error>> {
    let repository = Repository::open(&fixture.cwd)?;
    let origin = fixture.snapshot_origin();
    let mut index = repository.index()?;
    index.read(true)?;
    let mut users = origin.worktree;
    users.retain(|path, _| !path.starts_with(".sd/journal/") && path != ".sd/meta.json");
    let mut metadata: Value =
        serde_json::from_slice(&fs::read(fixture.cwd.join(".sd").join("meta.json"))?)?;
    let last_used = metadata
        .as_object_mut()
        .ok_or("repository metadata must be an object")?
        .remove("lastUsed")
        .ok_or("repository metadata must record lastUsed")?;
    if !last_used.as_str().is_some_and(|value| !value.is_empty()) {
        return Err("lastUsed must be a nonempty timestamp".into());
    }
    Ok(json!({
        "head": origin.head, "refs": origin.refs,
        "index": index.iter().map(|entry| json!({
            "path": entry.path, "mode": entry.mode, "oid": entry.id.to_string(),
            "stage": (entry.flags >> 12) & 3,
        })).collect::<Vec<_>>(),
        "users": users, "metadata": metadata,
        "profile": origin.profile, "registry": origin.registry,
        "config": fs::read(repository.path().join("config"))?,
    }))
}

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "/"))
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle, case: &str) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let mut commands: Vec<CommandRecord> = Vec::new();
    let result = (|| -> Result<Value, Box<dyn Error>> {
        let encoded = case.starts_with("encoding");
        let preview = case.ends_with("preview");
        let assign = case.ends_with("assign");
        let clean = case.ends_with("clean") || assign;
        let failure = case == "oneshot-required-clean";
        let old_work: &[u8] = if encoded {
            b"o\0l\0d\0 \0\xe9\0\r\0\n\0"
        } else {
            b"WORK:old \xc3\xa9\n"
        };
        let new_work: &[u8] = if encoded {
            b"n\0e\0w\0 \0\xe9\0\r\0\n\0"
        } else {
            b"WORK:new \xc3\xa9\n"
        };
        let attributes: &[u8] = if encoded {
            b"tracked.txt text eol=crlf working-tree-encoding=UTF-16LE\n"
        } else {
            b"tracked.txt filter=owned\n"
        };
        let node_output = Command::new("node")
            .args(["-p", "process.execPath"])
            .output()?;
        if !node_output.status.success() {
            return Err("cannot resolve filter Node executable".into());
        }
        let node = String::from_utf8(node_output.stdout)?;
        let helper = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        let filter = format!("{} {}", quoted(Path::new(node.trim())), quoted(&helper));
        {
            let repository = Repository::open(&fixture.cwd)?;
            let mut config = repository.config()?;
            config.set_bool("core.autocrlf", false)?;
            if !encoded {
                config.set_bool("filter.owned.required", true)?;
                if case.starts_with("process") {
                    config.set_str("filter.owned.clean", "")?;
                    config.set_str("filter.owned.smudge", "")?;
                    config.set_str("filter.owned.process", &format!("{filter} process"))?;
                } else {
                    for direction in ["clean", "smudge"] {
                        config.set_str(
                            &format!("filter.owned.{direction}"),
                            &format!("{filter} {direction}"),
                        )?;
                    }
                }
            }
            let parent = repository.head()?.peel_to_commit()?;
            let parent_tree = parent.tree()?;
            let mut builder = repository.treebuilder(Some(&parent_tree))?;
            builder.insert("tracked.txt", repository.blob(OLD)?, 0o100644)?;
            builder.insert(".gitattributes", repository.blob(attributes)?, 0o100644)?;
            let tree = repository.find_tree(builder.write()?)?;
            let signature = Signature::new(
                "Marcus Markiewicz",
                "audit@example.invalid",
                &Time::new(1_700_000_060, 0),
            )?;
            repository.commit(
                Some("HEAD"),
                &signature,
                &signature,
                "owned remaining consumer forms",
                &tree,
                &[&parent],
            )?;
            let mut index = repository.index()?;
            index.read_tree(&tree)?;
            index.write()?;
        }
        fs::write(fixture.cwd.join(".gitattributes"), attributes)?;
        fs::write(fixture.cwd.join("tracked.txt"), old_work)?;
        let init = fixture.run_public_at(
            runtime,
            "remaining consumers init",
            &["init".to_owned()],
            &fixture.cwd,
            oracle,
        );
        let initialized = init.success;
        commands.push(init);
        if !initialized {
            return Err("remaining consumers init failed; see commands".into());
        }
        if assign {
            fs::write(fixture.cwd.join("tracked.txt"), new_work)?;
            for args in [
                &["assign", "-c", "default", "tracked.txt"][..],
                &["revert", "tracked.txt"][..],
            ] {
                let command = fixture.run_public_at(
                    runtime,
                    "establish assign workspace state",
                    &args
                        .iter()
                        .map(|value| (*value).to_owned())
                        .collect::<Vec<_>>(),
                    &fixture.cwd,
                    oracle,
                );
                let success = command.success;
                commands.push(command);
                if !success {
                    return Err("assign workspace setup failed; see commands".into());
                }
            }
            if fs::read(fixture.cwd.join("tracked.txt"))? != old_work {
                return Err("assign workspace setup must restore checkout form".into());
            }
        }
        if !clean {
            fs::write(fixture.cwd.join("tracked.txt"), new_work)?;
        }
        let fixture_root = fixture.cwd.parent().ok_or("owned fixture root")?;
        let trace = fixture_root.join("required-clean-trace.txt");
        if failure {
            let probe = fixture_root.join("required-clean-probe.mjs");
            fs::write(&trace, b"not invoked\n")?;
            fs::write(
                &probe,
                "import fs from 'node:fs';\n\
                 import { pathToFileURL } from 'node:url';\n\
                 fs.writeFileSync(process.argv[3], 'required clean invoked\\n');\n\
                 await import(pathToFileURL(process.argv[4]).href);\n",
            )?;
            Repository::open(&fixture.cwd)?.config()?.set_str(
                "filter.owned.clean",
                &format!(
                    "{} {} fail {} {}",
                    quoted(Path::new(node.trim())),
                    quoted(&probe),
                    quoted(&trace),
                    quoted(&helper),
                ),
            )?;
        }
        let before = snapshot(&fixture)?;
        let args: Vec<String> = if preview {
            ["materialize", "tracked.txt"].map(str::to_owned).to_vec()
        } else if assign {
            ["assign", "-c", "owned", "tracked.txt"]
                .map(str::to_owned)
                .to_vec()
        } else if clean {
            vec!["diff".to_owned()]
        } else {
            ["diff", "tracked.txt"].map(str::to_owned).to_vec()
        };
        let command = fixture.run_public_at(
            runtime,
            "remaining consumers observation",
            &args,
            &fixture.cwd,
            oracle,
        );
        let success = command.success;
        let diagnostic = format!("{}{}", command.stdout, command.stderr);
        let envelope: Value = if command.stdout.trim().is_empty() {
            if success || command.stderr.is_empty() {
                return Err("command produced no result or failure diagnostic".into());
            }
            json!({"stderr": command.stderr})
        } else {
            serde_json::from_str(&command.stdout)?
        };
        commands.push(command);
        let record = &envelope["data"][0];
        let content_matches = if preview {
            record["path"] == "tracked.txt"
                && record["cl"] == "default"
                && record["action"] == "edit"
                && record["binary"] == encoded
                && record["baseSize"] == old_work.len()
                && record["postSize"] == new_work.len()
                && record["base"]
                    == if encoded {
                        Value::Null
                    } else {
                        json!(std::str::from_utf8(old_work)?)
                    }
                && record["post"]
                    == if encoded {
                        Value::Null
                    } else {
                        json!(std::str::from_utf8(new_work)?)
                    }
                && record["baseSha"] == Oid::hash_object(ObjectType::Blob, OLD)?.to_string()
                && record["postSha"] == Oid::hash_object(ObjectType::Blob, NEW)?.to_string()
        } else if assign {
            diagnostic.contains("not opened")
        } else if failure {
            // Approved A1 keeps the frozen observation but requires a native error.
            if matches!(runtime, ControlRuntime::Oracle) {
                envelope["data"]
                    .as_array()
                    .ok_or("frozen diff data must be an array")?
                    .iter()
                    .map(|record| record["kind"].as_str())
                    .collect::<Vec<_>>()
                    == [Some("meta")]
            } else {
                diagnostic.contains("owned required filter failed")
            }
        } else {
            let files = envelope["data"]
                .as_array()
                .ok_or("diff data must be an array")?
                .iter()
                .filter(|record| record["kind"] == "file")
                .collect::<Vec<_>>();
            if clean {
                envelope["data"]
                    .as_array()
                    .ok_or("diff data must be an array")?
                    .iter()
                    .map(|record| record["kind"].as_str())
                    .collect::<Vec<_>>()
                    == [Some("meta")]
            } else if let [file] = files.as_slice() {
                let old_content = if encoded {
                    Value::Null
                } else {
                    json!(std::str::from_utf8(old_work)?)
                };
                let new_content = if encoded {
                    Value::Null
                } else {
                    json!(std::str::from_utf8(new_work)?)
                };
                file["path"] == "tracked.txt"
                    && file["action"] == "edit"
                    && file["type"] == if encoded { "binary" } else { "text" }
                    && file["oldContent"] == old_content
                    && file["newContent"] == new_content
                    && (encoded
                        || (file["diff"].as_str().is_some_and(|patch| {
                            patch.contains("-old \u{e9}") && patch.contains("+new \u{e9}")
                        }) && file["additions"] == 1
                            && file["deletions"] == 1))
            } else {
                false
            }
        };
        let after = snapshot(&fixture)?;
        let filter_invoked = !failure || fs::read(&trace)? == b"required clean invoked\n";
        let protected = before == after;
        let control_protected = ["head", "refs", "index", "profile", "registry", "config"]
            .iter()
            .all(|key| before[key] == after[key]);
        let expected_success = !assign && (!failure || matches!(runtime, ControlRuntime::Oracle));
        Ok(json!({
            "case": case, "envelope": envelope, "success": success,
            "contentMatches": content_matches, "protected": protected, "filterInvoked": filter_invoked,
            "controlProtected": control_protected, "before": before, "after": after,
            "expectedState": success == expected_success && content_matches && protected && filter_invoked,
        }))
    })();
    let cleanup = fixture.cleanup();
    let row = json!({
        "case": case,
        "runtime": match runtime { ControlRuntime::Oracle => "frozen", ControlRuntime::Native => "native" },
        "row": result.as_ref().ok(), "error": result.as_ref().err().map(ToString::to_string),
        "commands": commands, "cleanup": cleanup,
    });
    println!("REMAINING_CONSUMERS_ROW={row}");
    row
}

fn remaining_consumer_gate_mismatches(frozen: &Value, native: &Value) -> Vec<String> {
    let Some(frozen_row) = frozen.get("row") else {
        return vec!["missing frozen row".to_owned()];
    };
    let Some(native_row) = native.get("row") else {
        return vec!["missing native row".to_owned()];
    };
    [
        "controlProtected",
        "filterInvoked",
        "expectedState",
        "success",
        "contentMatches",
    ]
    .iter()
    .filter_map(|field| {
        (frozen_row[*field] != native_row[*field]).then(|| {
            format!(
                "{field}: frozen={}, native={}",
                frozen_row[*field], native_row[*field]
            )
        })
    })
    .collect()
}

#[test]
fn remaining_consumer_gate_rejects_wrong_content_and_status() {
    let frozen = json!({
        "row": {
            "controlProtected": true,
            "filterInvoked": true,
            "expectedState": true,
            "success": true,
            "contentMatches": true,
        }
    });
    let wrong_content = json!({
        "row": {
            "controlProtected": true,
            "filterInvoked": true,
            "expectedState": true,
            "success": true,
            "contentMatches": false,
        }
    });
    let wrong_status = json!({
        "row": {
            "controlProtected": true,
            "filterInvoked": true,
            "expectedState": true,
            "success": false,
            "contentMatches": true,
        }
    });
    assert_eq!(
        remaining_consumer_gate_mismatches(&frozen, &wrong_content),
        vec!["contentMatches: frozen=true, native=false"]
    );
    assert_eq!(
        remaining_consumer_gate_mismatches(&frozen, &wrong_status),
        vec!["success: frozen=true, native=false"]
    );
}

#[test]
fn remaining_consumers_match_frozen_filter_forms() {
    let oracle = verify_frozen_oracle().expect("G7_CONSUMER_SETUP: frozen oracle");
    let before = pinned_oracle_evidence(&oracle);
    let cases = [
        "oneshot-preview",
        "process-preview",
        "encoding-preview",
        "oneshot-assign",
        "process-assign",
        "encoding-assign",
        "oneshot-diff-clean",
        "process-diff-clean",
        "encoding-diff-clean",
        "oneshot-diff-edit",
        "process-diff-edit",
        "encoding-diff-edit",
        "oneshot-required-clean",
    ];
    let frozen = cases.map(|case| measure(ControlRuntime::Oracle, &oracle, case));
    let native = cases.map(|case| measure(ControlRuntime::Native, &oracle, case));
    let after = pinned_oracle_evidence(
        &verify_frozen_oracle().expect("G7_CONSUMER_SETUP: retained oracle"),
    );
    let setup_errors = frozen
        .iter()
        .filter(|row| row["error"] != Value::Null || row["row"]["expectedState"] != true)
        .chain(native.iter().filter(|row| row["error"] != Value::Null))
        .collect::<Vec<_>>();
    let protection_errors = frozen
        .iter()
        .chain(&native)
        .filter(|row| row["row"]["controlProtected"] != true)
        .collect::<Vec<_>>();
    let cleanup_errors = frozen
        .iter()
        .chain(&native)
        .filter(|row| row["cleanup"] != json!({"Ok": null}))
        .collect::<Vec<_>>();
    let mismatches = native
        .iter()
        .enumerate()
        .filter_map(|(index, native_row)| {
            let case = native_row["case"].as_str().unwrap_or_default();
            let fields = remaining_consumer_gate_mismatches(&frozen[index], native_row)
                .into_iter()
                .filter(|field| {
                    if case.ends_with("-assign")
                        && (field.starts_with("success:")
                            || field.starts_with("contentMatches:")
                            || field.starts_with("expectedState:"))
                    {
                        return false;
                    }
                    if case == "oneshot-required-clean" && field.starts_with("success:") {
                        return false;
                    }
                    if case.ends_with("-preview") && field.starts_with("expectedState:") {
                        return false;
                    }
                    true
                })
                .collect::<Vec<_>>();
            (!fields.is_empty()).then(|| {
                json!({
                    "case": native_row["case"],
                    "fields": fields,
                })
            })
        })
        .collect::<Vec<_>>();
    println!(
        "G7_REMAINING_CONSUMERS_EVIDENCE={}",
        json!({
            "frozenRows": frozen.len(), "nativeRows": native.len(),
            "ownedFixtures": frozen.len() + native.len(),
            "oracleBefore": before, "oracleAfter": after, "setupErrors": setup_errors,
            "protectionErrors": protection_errors, "cleanupErrors": cleanup_errors,
            "mismatches": mismatches,
        })
    );
    assert!(
        setup_errors.is_empty()
            && protection_errors.is_empty()
            && cleanup_errors.is_empty()
            && before == after,
        "G7_CONSUMER_SETUP: qualification, protection, cleanup or oracle failure"
    );
    assert!(
        mismatches.is_empty(),
        "G7_REMAINING_CONSUMERS: native preview, assign admission or diff differs"
    );
}
