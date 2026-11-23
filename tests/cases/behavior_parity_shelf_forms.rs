use crate::behavior_parity;
use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, CommandRecord, ControlRuntime, DisposableFixture,
    VerifiedOracle,
};
use git2::{Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::dpk::read_archive;
use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::Command;

const OLD: &[u8] = b"old \xc3\xa9\n";
const FILTER_OLD: &[u8] = b"WORK:old \xc3\xa9\n";
const FILTER_NEW: &[u8] = b"WORK:new \xc3\xa9\n";
const ENCODED_OLD: &[u8] = b"o\0l\0d\0 \0\xe9\0\r\0\n\0";
const ENCODED_NEW: &[u8] = b"n\0e\0w\0 \0\xe9\0\r\0\n\0";

fn bytes(path: &Path) -> Result<Option<Vec<u8>>, std::io::Error> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn snapshot(fixture: &DisposableFixture, target: &str) -> Result<Value, Box<dyn Error>> {
    let repository = Repository::open(&fixture.cwd)?;
    let origin = fixture.snapshot_origin();
    let mut index = repository.index()?;
    index.read(true)?;
    let mut users = origin.worktree;
    users.retain(|path, _| !path.starts_with(".sd/") && path != target);
    Ok(json!({
        "head": origin.head, "refs": origin.refs,
        "index": index.iter().map(|entry| json!({
            "path": entry.path, "mode": entry.mode, "oid": entry.id.to_string(),
            "stage": (entry.flags >> 12) & 3,
        })).collect::<Vec<_>>(),
        "users": users, "profile": origin.profile, "registry": origin.registry,
        "config": fs::read(repository.path().join("config"))?,
    }))
}

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "/"))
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
    let command = fixture.run_public_at(runtime, "shelf forms", &args, &fixture.cwd, oracle);
    let success = command.success;
    commands.push(command);
    success
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle, case: &str) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let mut commands = Vec::new();
    let result = (|| -> Result<Value, Box<dyn Error>> {
        let encoded = case.starts_with("encoding");
        let added = case.ends_with("-add");
        let deleted = case == "dirty-delete-force";
        let refused = case.starts_with("dirty-") || case == "required-failure";
        let old_work = if encoded { ENCODED_OLD } else { FILTER_OLD };
        let new_work = if encoded { ENCODED_NEW } else { FILTER_NEW };
        let target = if added { "added.txt" } else { "tracked.txt" };
        let attributes: &[u8] = if encoded {
            b"*.txt text eol=crlf working-tree-encoding=UTF-16LE\n"
        } else {
            b"*.txt filter=owned\n"
        };
        let helper = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        let node_output = Command::new("node")
            .args(["-p", "process.execPath"])
            .output()?;
        if !node_output.status.success() {
            return Err("cannot resolve owned filter Node executable".into());
        }
        let node = String::from_utf8(node_output.stdout)?;
        let filter_command = format!("{} {}", quoted(Path::new(node.trim())), quoted(&helper));
        {
            let repository = Repository::open(&fixture.cwd)?;
            let mut config = repository.config()?;
            config.set_bool("core.autocrlf", false)?;
            if !encoded {
                config.set_bool("filter.owned.required", true)?;
                if case.starts_with("process") {
                    config.set_str("filter.owned.clean", "")?;
                    config.set_str("filter.owned.smudge", "")?;
                    config.set_str("filter.owned.process", &format!("{filter_command} process"))?;
                } else {
                    for direction in ["clean", "smudge"] {
                        config.set_str(
                            &format!("filter.owned.{direction}"),
                            &format!("{filter_command} {direction}"),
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
                &Time::new(1_700_000_050, 0),
            )?;
            repository.commit(
                Some("HEAD"),
                &signature,
                &signature,
                "owned shelf forms",
                &tree,
                &[&parent],
            )?;
            let mut index = repository.index()?;
            index.read_tree(&tree)?;
            index.write()?;
        }
        fs::write(fixture.cwd.join(".gitattributes"), attributes)?;
        fs::write(fixture.cwd.join("tracked.txt"), old_work)?;
        if !run(&fixture, runtime, oracle, &mut commands, &["init"]) {
            return Err("shelf init setup failed; see commands".into());
        }
        let before = snapshot(&fixture, target)?;
        if deleted {
            fs::remove_file(fixture.cwd.join(target))?;
            if !run(
                &fixture,
                runtime,
                oracle,
                &mut commands,
                &["assign", "-c", "default", target],
            ) {
                return Err("shelf delete setup failed; see commands".into());
            }
        } else {
            fs::write(fixture.cwd.join(target), new_work)?;
            if !run(
                &fixture,
                runtime,
                oracle,
                &mut commands,
                &["assign", "-c", "default", target],
            ) {
                return Err("shelf assign setup failed; see commands".into());
            }
        }
        if !run(
            &fixture,
            runtime,
            oracle,
            &mut commands,
            &["shelf", "save", "default"],
        ) {
            return Err("shelf save setup failed; see commands".into());
        }
        let saved_result: Value =
            serde_json::from_str(&commands.last().ok_or("save result")?.stdout)?;
        let id = saved_result["data"][0]["id"].as_str().ok_or("shelf id")?;
        let package = fixture
            .cwd
            .join(".sd")
            .join("shelves")
            .join(format!("{id}.dpk"));
        let archive_bytes = fs::read(&package)?;
        let archive = read_archive(&package)?;
        let facets = archive
            .manifest
            .records
            .iter()
            .map(|record| {
                json!({
                    "action": record.action.as_str(), "path": record.depot_path,
                    "orig": record.orig, "changed": record.changed,
                })
            })
            .collect::<Vec<_>>();
        let expected_facets = json!([{
            "action": if added { "add" } else if deleted { "delete" } else { "edit" },
            "path": format!("//depot/{target}"),
            "orig": if added { None } else { Some(OLD) },
            "changed": if deleted { None } else { Some(new_work) },
        }]);
        let saved_form = bytes(&fixture.cwd.join(target))?;
        let saved_expected = if added { None } else { Some(old_work.to_vec()) };
        if saved_form != saved_expected || json!(facets) != expected_facets {
            return Err(format!(
                "shelf save byte-domain setup failed: saved={saved_form:?}, facets={facets:?}"
            )
            .into());
        }
        if case.starts_with("dirty-") {
            fs::write(fixture.cwd.join(target), b"WORK:local edit\n")?;
        } else if case == "required-failure" {
            Repository::open(&fixture.cwd)?
                .config()?
                .set_str("filter.owned.smudge", &format!("{filter_command} fail"))?;
        }
        let restore_before = snapshot(&fixture, target)?;
        let target_before = bytes(&fixture.cwd.join(target))?;
        let mut args = vec!["shelf", "restore", id];
        if case.starts_with("dirty-") {
            args.push("-f");
        }
        let success = run(&fixture, runtime, oracle, &mut commands, &args);
        let command = commands.last().ok_or("restore result")?;
        let restore_result: Value = if command.stdout.trim().is_empty() {
            if success || command.stderr.is_empty() {
                return Err("restore produced no result or failure diagnostic".into());
            }
            json!({"stderr": command.stderr})
        } else {
            serde_json::from_str(&command.stdout)?
        };
        let final_form = bytes(&fixture.cwd.join(target))?;
        let after = snapshot(&fixture, target)?;
        let expected_final = if refused {
            target_before
        } else {
            Some(new_work.to_vec())
        };
        let archive_after = bytes(&package)?;
        let retained = if refused {
            archive_after == Some(archive_bytes)
        } else {
            restore_result["data"]
                == json!([{
                    "action": if added { "add" } else { "edit" },
                    "cl": "default", "id": id, "inferred": false, "path": target,
                }])
        };
        let diagnostic = case != "required-failure"
            || format!("{}{}", command.stdout, command.stderr)
                .contains("owned required filter failed");
        Ok(json!({
            "case": case, "facets": facets, "expectedFacets": expected_facets,
            "saved": saved_form, "savedExpected": saved_expected,
            "restore": restore_result, "final": final_form, "expectedFinal": expected_final,
            "expectedState": success != refused && final_form == expected_final && retained
                && diagnostic,
            "protected": restore_before == after && before["head"] == after["head"]
                && before["refs"] == after["refs"] && before["index"] == after["index"],
            "restoreBefore": restore_before, "after": after, "retained": retained,
        }))
    })();
    let cleanup = fixture.cleanup();
    let row = json!({
        "case": case,
        "runtime": match runtime { ControlRuntime::Oracle => "frozen", ControlRuntime::Native => "native" },
        "row": result.as_ref().ok(), "error": result.as_ref().err().map(ToString::to_string),
        "commands": commands, "cleanup": cleanup,
    });
    println!("SHELF_FORMS_ROW={row}");
    row
}

fn shelf_form_case(case: &str, runtime: ControlRuntime) {
    let oracle = verify_frozen_oracle().expect("G7_SHELF_SETUP: frozen oracle");
    let before = pinned_oracle_evidence(&oracle);
    let row = measure(runtime, &oracle, case);
    let after =
        pinned_oracle_evidence(&verify_frozen_oracle().expect("G7_SHELF_SETUP: retained oracle"));
    println!(
        "G7_SHELF_FORM_EVIDENCE={}",
        json!({
            "case": case, "runtime": row["runtime"], "ownedFixtures": 1,
            "oracleBefore": before, "oracleAfter": after, "row": row,
        })
    );
    assert!(
        row["error"] == Value::Null
            && row["row"]["protected"] == true
            && row["cleanup"] == json!({"Ok": null})
            && before == after,
        "G7_SHELF_SETUP: qualification, protection, cleanup or oracle failure: {row}"
    );
    assert!(
        row["row"]["expectedState"] == true,
        "G7_SHELF_FORMS: expected shelf bytes or safety differ: {row}"
    );
}

macro_rules! shelf_form_tests {
    ($(($name:ident, $case:literal, $runtime:expr)),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                shelf_form_case($case, $runtime);
            }
        )*
    };
}

shelf_form_tests! {
    (shelf_oneshot_edit_frozen, "oneshot-edit", ControlRuntime::Oracle),
    (shelf_oneshot_edit_native, "oneshot-edit", ControlRuntime::Native),
    (shelf_oneshot_add_frozen, "oneshot-add", ControlRuntime::Oracle),
    (shelf_oneshot_add_native, "oneshot-add", ControlRuntime::Native),
    (shelf_process_edit_frozen, "process-edit", ControlRuntime::Oracle),
    (shelf_process_edit_native, "process-edit", ControlRuntime::Native),
    (shelf_process_add_frozen, "process-add", ControlRuntime::Oracle),
    (shelf_process_add_native, "process-add", ControlRuntime::Native),
    (shelf_encoding_edit_frozen, "encoding-edit", ControlRuntime::Oracle),
    (shelf_encoding_edit_native, "encoding-edit", ControlRuntime::Native),
    (shelf_encoding_add_frozen, "encoding-add", ControlRuntime::Oracle),
    (shelf_encoding_add_native, "encoding-add", ControlRuntime::Native),
    (shelf_dirty_edit_force_frozen, "dirty-edit-force", ControlRuntime::Oracle),
    (shelf_dirty_edit_force_native, "dirty-edit-force", ControlRuntime::Native),
    (shelf_dirty_delete_force_frozen, "dirty-delete-force", ControlRuntime::Oracle),
    (shelf_dirty_delete_force_native, "dirty-delete-force", ControlRuntime::Native),
    (shelf_required_failure_frozen, "required-failure", ControlRuntime::Oracle),
    (shelf_required_failure_native, "required-failure", ControlRuntime::Native),
}
