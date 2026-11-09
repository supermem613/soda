#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, ControlRuntime, DisposableFixture, VerifiedOracle,
};
use git2::{Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::dpk::{write_archive, DpkAction, DpkFileType, DpkManifest, DpkRecord};
use std::error::Error;
use std::fs;

const OLD: &[u8] = b"old\n";
const NEW: &[u8] = b"new\n";
const OLD_WORK: &[u8] = b"old\r\n";
const NEW_WORK: &[u8] = b"new\r\n";
const USER_WORK: &[u8] = b"user\r\n";
const ATTRIBUTES: &[u8] = b"*.txt text eol=crlf\n";

fn index_snapshot(index: &git2::Index) -> Value {
    json!(index
        .iter()
        .map(|entry| json!({
            "path": entry.path, "mode": entry.mode, "oid": entry.id.to_string(),
            "stage": (entry.flags >> 12) & 3,
        }))
        .collect::<Vec<_>>())
}

fn snapshot(fixture: &DisposableFixture) -> Result<Value, Box<dyn Error>> {
    let repository = Repository::open(&fixture.cwd)?;
    let origin = fixture.snapshot_origin();
    let mut index = repository.index()?;
    index.read(true)?;
    let mut users = origin.worktree;
    users.retain(|path, _| !path.starts_with(".sd/") && path != "tracked.txt");
    Ok(json!({
        "head": origin.head, "refs": origin.refs,
        "index": index_snapshot(&index),
        "users": users, "profile": origin.profile, "registry": origin.registry,
        "config": fs::read(repository.path().join("config"))?,
    }))
}

fn record(seq: u32, path: &str, original: &[u8]) -> DpkRecord {
    DpkRecord::new(
        seq,
        DpkAction::Edit,
        DpkFileType::Text,
        format!("//depot/{path}"),
        1,
        format!("//depot/{path}"),
        Some(original.to_vec()),
        Some(NEW.to_vec()),
        None,
    )
}

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle, case: &str) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let mut commands = Vec::new();
    let result = (|| -> Result<Value, Box<dyn Error>> {
        let filtering = case == "conversion-failure";
        let attributes = if filtering {
            b"*.txt text eol=crlf\ntracked.txt filter=owned\n".as_slice()
        } else {
            ATTRIBUTES
        };
        {
            let repository = Repository::open(&fixture.cwd)?;
            let parent = repository.head()?.peel_to_commit()?;
            let parent_tree = parent.tree()?;
            let mut builder = repository.treebuilder(Some(&parent_tree))?;
            for (path, bytes) in [
                ("tracked.txt", OLD),
                ("other.txt", OLD),
                (".gitattributes", attributes),
            ] {
                builder.insert(path, repository.blob(bytes)?, 0o100644)?;
            }
            let tree = repository.find_tree(builder.write()?)?;
            let signature = Signature::new(
                "Marcus Markiewicz",
                "audit@example.invalid",
                &Time::new(1_700_000_041, 0),
            )?;
            repository.commit(
                Some("HEAD"),
                &signature,
                &signature,
                "owned apply safety control",
                &tree,
                &[&parent],
            )?;
            let mut index = repository.index()?;
            index.read_tree(&tree)?;
            index.write()?;
        }
        fs::write(fixture.cwd.join(".gitattributes"), attributes)?;
        for path in ["tracked.txt", "other.txt"] {
            fs::write(fixture.cwd.join(path), OLD_WORK)?;
        }
        let init = fixture.run_public_at(
            runtime,
            "apply safety setup",
            &["init".to_owned()],
            &fixture.cwd,
            oracle,
        );
        let success = init.success;
        commands.push(init);
        if !success {
            return Err("apply fixture init failed; see commands".into());
        }
        if case.contains("dirty") {
            fs::write(fixture.cwd.join("tracked.txt"), USER_WORK)?;
        }
        if case.starts_with("staged") {
            let repository = Repository::open(&fixture.cwd)?;
            fs::write(fixture.cwd.join("tracked.txt"), b"staged\n")?;
            let mut index = repository.index()?;
            index.add_path(std::path::Path::new("tracked.txt"))?;
            index.write()?;
            fs::write(fixture.cwd.join("tracked.txt"), b"staged\r\n")?;
        }
        if filtering {
            let script = fixture.home.join("owned-filter.cjs");
            fs::write(
                &script,
                "if(process.argv[2]==='smudge'){process.stderr.write('owned smudge refusal');process.exitCode=1;}else{process.stdin.pipe(process.stdout);}\n",
            )?;
            let repository = Repository::open(&fixture.cwd)?;
            let mut config = repository.config()?;
            config.set_str(
                "filter.owned.clean",
                &format!("node \"{}\" clean", script.display()),
            )?;
            config.set_str(
                "filter.owned.smudge",
                &format!("node \"{}\" smudge", script.display()),
            )?;
            config.set_bool("filter.owned.required", true)?;
        }
        let package = fixture
            .home
            .parent()
            .ok_or("owned home has no parent")?
            .join("apply-forms.dpk");
        let original = if case.starts_with("mismatch") {
            b"other base\n".as_slice()
        } else {
            OLD
        };
        let records = if case.starts_with("delete-") {
            vec![DpkRecord::new(
                0,
                DpkAction::Delete,
                DpkFileType::Text,
                "//depot/tracked.txt",
                1,
                "//depot/tracked.txt",
                Some(OLD.to_vec()),
                None,
                None,
            )]
        } else if filtering {
            vec![record(0, "other.txt", OLD), record(1, "tracked.txt", OLD)]
        } else {
            vec![record(0, "tracked.txt", original)]
        };
        write_archive(
            &package,
            &DpkManifest::new(
                "owned",
                "marcusm",
                "owned",
                1_700_000_042,
                Vec::new(),
                records,
            ),
        )?;
        let before = snapshot(&fixture)?;
        let staging_recovery =
            matches!(runtime, ControlRuntime::Native) && case.starts_with("staged");
        let mut expected_after = before.clone();
        let original_index = if staging_recovery {
            let repository = Repository::open(&fixture.cwd)?;
            let mut baseline = git2::Index::new()?;
            baseline.read_tree(&repository.head()?.peel_to_tree()?)?;
            expected_after["index"] = index_snapshot(&baseline);
            Some(fs::read(repository.path().join("index"))?)
        } else {
            None
        };
        let tracked_before = fs::read(fixture.cwd.join("tracked.txt"))?;
        let mut args = vec![
            "apply".to_owned(),
            package.to_string_lossy().into_owned(),
            "-c".to_owned(),
            "applied".to_owned(),
        ];
        if filtering || case.ends_with("-force") {
            args.push("-f".to_owned());
        }
        let applied = fixture.run_public_at(runtime, "apply forms", &args, &fixture.cwd, oracle);
        let envelope: Value = serde_json::from_str(&applied.stdout)?;
        let should_succeed = case == "mismatch-force";
        let diagnostic = format!("{}{}", applied.stdout, applied.stderr);
        let refusal = if filtering {
            diagnostic.contains("owned smudge refusal")
        } else if staging_recovery {
            applied.stdout.contains("already opened in a changelist")
        } else {
            [
                "already opened",
                "base revision mismatch",
                "staged",
                "local changes",
            ]
            .iter()
            .any(|message| applied.stdout.contains(message))
        };
        let expected_bytes = if should_succeed {
            NEW_WORK
        } else {
            tracked_before.as_slice()
        };
        let final_bytes = match fs::read(fixture.cwd.join("tracked.txt")) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let expected_state = envelope["command"] == "apply"
            && envelope["ok"] == should_succeed
            && applied.success == should_succeed
            && (should_succeed || refusal)
            && final_bytes.as_deref() == Some(expected_bytes);
        commands.push(applied);
        let after = snapshot(&fixture)?;
        let index_backup = if let Some(original_index) = original_index {
            let repository = Repository::open(&fixture.cwd)?;
            let mut recovered = false;
            for entry in fs::read_dir(repository.path())? {
                let path = entry?.path();
                if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.starts_with("index.doctor-") && name.ends_with(".backup")
                    })
                    && fs::read(path)? == original_index
                {
                    recovered = true;
                }
            }
            recovered
        } else {
            true
        };
        Ok(json!({
            "protected": expected_after == after && index_backup,
            "before": before, "after": after, "expectedAfter": expected_after,
            "indexBackup": index_backup,
            "expectedState": expected_state, "expectedSuccess": should_succeed,
            "actualBytes": final_bytes, "expectedBytes": expected_bytes,
        }))
    })();
    let cleanup = fixture.cleanup();
    let row = json!({
        "runtime": match runtime {
            ControlRuntime::Oracle => "frozen",
            ControlRuntime::Native => "native",
        },
        "case": case, "row": result.as_ref().ok(),
        "error": result.as_ref().err().map(ToString::to_string),
        "commands": commands, "cleanup": cleanup,
    });
    println!("APPLY_FORMS_ROW={row}");
    row
}

#[test]
fn apply_matches_frozen_byte_and_safety_contracts() {
    let oracle = verify_frozen_oracle().expect("G7_APPLY_SETUP: frozen oracle");
    let before = pinned_oracle_evidence(&oracle);
    let mut frozen = Vec::new();
    let mut native = Vec::new();
    for case in [
        "dirty",
        "dirty-force",
        "delete-dirty",
        "delete-dirty-force",
        "staged",
        "staged-force",
        "mismatch",
        "mismatch-force",
        "conversion-failure",
    ] {
        frozen.push(measure(ControlRuntime::Oracle, &oracle, case));
        native.push(measure(ControlRuntime::Native, &oracle, case));
    }
    let after =
        pinned_oracle_evidence(&verify_frozen_oracle().expect("G7_APPLY_SETUP: retained oracle"));
    let setup_errors = frozen
        .iter()
        .filter(|row| row["error"] != Value::Null || row["row"]["expectedState"] != true)
        .chain(native.iter().filter(|row| row["error"] != Value::Null))
        .collect::<Vec<_>>();
    let cleanup_errors = frozen
        .iter()
        .chain(&native)
        .filter(|row| row["cleanup"] != json!({"Ok": null}))
        .collect::<Vec<_>>();
    let mismatches = native
        .iter()
        .enumerate()
        .filter(|(index, native_row)| {
            let frozen_row = &frozen[*index]["row"];
            let native_row = &native_row["row"];
            [
                "protected",
                "indexBackup",
                "expectedState",
                "actualBytes",
                "expectedBytes",
                "expectedSuccess",
            ]
            .iter()
            .any(|field| frozen_row[*field] != native_row[*field])
        })
        .map(|(_, row)| row)
        .collect::<Vec<_>>();
    let protection_errors = frozen
        .iter()
        .filter(|row| row["row"]["protected"] != true)
        .collect::<Vec<_>>();
    println!(
        "G7_APPLY_FORMS_EVIDENCE={}",
        json!({
            "frozenRows": frozen.len(), "nativeRows": native.len(),
            "setupErrors": setup_errors, "protectionErrors": protection_errors,
            "cleanupErrors": cleanup_errors, "mismatches": mismatches,
            "oracleBefore": before, "oracleAfter": after,
        })
    );
    assert!(
        setup_errors.is_empty()
            && protection_errors.is_empty()
            && cleanup_errors.is_empty()
            && before == after,
        "G7_APPLY_SETUP: qualification, protection, cleanup or oracle failure"
    );
    assert!(
        mismatches.is_empty(),
        "G7_APPLY_FORMS: byte conversion or refusal differs from frozen"
    );
}
