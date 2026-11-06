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

fn snapshot(fixture: &DisposableFixture, readonly: bool) -> Result<Value, Box<dyn Error>> {
    let repository = Repository::open(&fixture.cwd)?;
    let origin = fixture.snapshot_origin();
    let mut index = repository.index()?;
    index.read(true)?;
    let mut users = origin.worktree;
    // Journals and lastUsed record command activity. Pending state and bindings stay protected.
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
    if !readonly {
        users.retain(|path, _| !path.starts_with(".sd/") && path != "tracked.txt");
    }
    Ok(json!({
        "head": origin.head, "refs": origin.refs,
        "index": index.iter().map(|entry| json!({
            "path": entry.path, "mode": entry.mode, "oid": entry.id.to_string(),
            "stage": (entry.flags >> 12) & 3,
        })).collect::<Vec<_>>(),
        "users": users, "metadata": if readonly { metadata } else { Value::Null },
        "profile": origin.profile, "registry": origin.registry,
        "config": fs::read(repository.path().join("config"))?,
    }))
}

fn run(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
    commands: &mut Vec<CommandRecord>,
    args: &[&str],
) -> bool {
    let args = args
        .iter()
        .map(|value| (*value).to_owned())
        .collect::<Vec<_>>();
    let command =
        fixture.run_public_at(runtime, "read and path forms", &args, &fixture.cwd, oracle);
    let success = command.success;
    commands.push(command);
    success
}

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "/"))
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle, case: &str) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let mut commands = Vec::new();
    let result = (|| -> Result<Value, Box<dyn Error>> {
        let encoded = case.starts_with("encoding");
        let materialize = case.contains("materialize") || case == "required-clean";
        let path_ref = case.ends_with("path-ref");
        let failure = case == "required-clean";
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
            let head = repository.commit(
                Some("HEAD"),
                &signature,
                &signature,
                "owned read and path forms",
                &tree,
                &[&parent],
            )?;
            if path_ref {
                repository.reference(
                    "refs/tags/tracked.txt",
                    head,
                    false,
                    "owned ambiguous operand",
                )?;
            }
            let mut index = repository.index()?;
            index.read_tree(&tree)?;
            index.write()?;
        }
        fs::write(fixture.cwd.join(".gitattributes"), attributes)?;
        fs::write(fixture.cwd.join("tracked.txt"), old_work)?;
        if !run(&fixture, runtime, oracle, &mut commands, &["init"]) {
            return Err("read forms init failed; see commands".into());
        }
        fs::write(fixture.cwd.join("tracked.txt"), new_work)?;
        if materialize
            && !run(
                &fixture,
                runtime,
                oracle,
                &mut commands,
                &["assign", "-c", "default", "tracked.txt"],
            )
        {
            return Err("materialize assign failed; see commands".into());
        }
        if case == "required-clean" {
            Repository::open(&fixture.cwd)?
                .config()?
                .set_str("filter.owned.clean", &format!("{filter} fail"))?;
        }
        let before = snapshot(&fixture, materialize)?;
        let command = if materialize { "materialize" } else { "revert" };
        let success = run(
            &fixture,
            runtime,
            oracle,
            &mut commands,
            &[command, "tracked.txt"],
        );
        let observed = commands.last().ok_or("read command result")?;
        let envelope: Value = if observed.stdout.trim().is_empty() {
            if success || observed.stderr.is_empty() {
                return Err("command produced no result or failure diagnostic".into());
            }
            json!({"stderr": observed.stderr})
        } else {
            serde_json::from_str(&observed.stdout)?
        };
        let diagnostic = format!("{}{}", observed.stdout, observed.stderr);
        let expected_final = if materialize || failure {
            new_work
        } else {
            old_work
        };
        let final_bytes = fs::read(fixture.cwd.join("tracked.txt"))?;
        let record = &envelope["data"][0];
        let old_sha = Oid::hash_object(ObjectType::Blob, OLD)?.to_string();
        let new_sha = Oid::hash_object(ObjectType::Blob, NEW)?.to_string();
        let expected_base = if encoded {
            Value::Null
        } else {
            json!(std::str::from_utf8(old_work)?)
        };
        let expected_post = if encoded {
            Value::Null
        } else {
            json!(std::str::from_utf8(new_work)?)
        };
        let content_matches = !materialize
            || failure
            || (record["path"] == "tracked.txt"
                && record["cl"] == "default"
                && record["action"] == "edit"
                && record["binary"] == encoded
                && record["baseSize"] == old_work.len()
                && record["postSize"] == new_work.len()
                && record["base"] == expected_base
                && record["post"] == expected_post
                && record["baseSha"] == old_sha
                && record["postSha"] == new_sha);
        let diagnostic_matches = if case == "required-clean" {
            diagnostic.contains("owned required filter failed")
        } else {
            true
        };
        let after = snapshot(&fixture, materialize)?;
        let protected = before == after;
        let control_protected = ["head", "refs", "index", "profile", "registry", "config"]
            .iter()
            .all(|key| before[key] == after[key]);
        Ok(json!({
            "case": case, "envelope": envelope, "final": final_bytes,
            "expectedFinal": expected_final, "expectedPostSha": new_sha,
            "contentMatches": content_matches, "diagnosticMatches": diagnostic_matches,
            "expectedState": success != failure && final_bytes == expected_final
                && content_matches && diagnostic_matches && protected,
            "protected": protected, "controlProtected": control_protected,
            "before": before, "after": after,
        }))
    })();
    let cleanup = fixture.cleanup();
    let row = json!({
        "case": case,
        "runtime": match runtime { ControlRuntime::Oracle => "frozen", ControlRuntime::Native => "native" },
        "row": result.as_ref().ok(), "error": result.as_ref().err().map(ToString::to_string),
        "commands": commands, "cleanup": cleanup,
    });
    println!("READ_FORMS_ROW={row}");
    row
}

#[test]
fn read_and_path_forms_match_frozen_clean_hash_and_discovery() {
    let oracle = verify_frozen_oracle().expect("G7_READ_SETUP: frozen oracle");
    let before = pinned_oracle_evidence(&oracle);
    let cases = [
        "oneshot-materialize",
        "process-materialize",
        "encoding-materialize",
        "oneshot-revert",
        "process-revert",
        "encoding-revert",
        "oneshot-path-ref",
        "process-path-ref",
        "encoding-path-ref",
        "required-clean",
    ];
    let frozen = cases.map(|case| measure(ControlRuntime::Oracle, &oracle, case));
    let native = cases.map(|case| measure(ControlRuntime::Native, &oracle, case));
    let after =
        pinned_oracle_evidence(&verify_frozen_oracle().expect("G7_READ_SETUP: retained oracle"));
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
        .filter(|row| row["row"]["expectedState"] != true)
        .collect::<Vec<_>>();
    println!(
        "G7_READ_FORMS_EVIDENCE={}",
        json!({
            "frozenRows": frozen.len(), "nativeRows": native.len(), "ownedFixtures": frozen.len() + native.len(),
            "oracleBefore": before, "oracleAfter": after, "setupErrors": setup_errors,
            "protectionErrors": protection_errors, "cleanupErrors": cleanup_errors, "mismatches": mismatches,
        })
    );
    assert!(
        setup_errors.is_empty()
            && protection_errors.is_empty()
            && cleanup_errors.is_empty()
            && before == after,
        "G7_READ_SETUP: qualification, protection, cleanup or oracle failure"
    );
    assert!(
        mismatches.is_empty(),
        "G7_READ_FORMS: native clean hash or path discovery differs"
    );
}
