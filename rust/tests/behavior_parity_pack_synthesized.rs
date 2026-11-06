#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    pinned_oracle_evidence, verify_frozen_oracle, ControlRuntime, DisposableFixture, VerifiedOracle,
};
use git2::{Repository, Signature, Time};
use serde_json::{json, Value};
use soda_rs::dpk::read_archive;
use std::error::Error;
use std::fs;

const OLD: &[u8] = b"a\nb\nc\nd\n";
const EDITED: &[u8] = b"A\r\nb\r\nc\r\nD\r\n";
const SELECTED: &[u8] = b"A\nb\nc\nd\n";
const ATTRIBUTES: &[u8] = b"tracked.txt text eol=crlf\n";

fn snapshot(fixture: &DisposableFixture) -> Result<Value, Box<dyn Error>> {
    let repository = Repository::open(&fixture.cwd)?;
    let origin = fixture.snapshot_origin();
    let mut index = repository.index()?;
    index.read(true)?;
    let mut users = origin.worktree;
    users.retain(|path, _| !path.starts_with(".sd/"));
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

fn measure(runtime: ControlRuntime, oracle: &VerifiedOracle) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let mut commands = Vec::new();
    let result = (|| -> Result<Value, Box<dyn Error>> {
        {
            let repository = Repository::open(&fixture.cwd)?;
            let parent = repository.head()?.peel_to_commit()?;
            let parent_tree = parent.tree()?;
            let mut builder = repository.treebuilder(Some(&parent_tree))?;
            builder.insert("tracked.txt", repository.blob(OLD)?, 0o100644)?;
            builder.insert(".gitattributes", repository.blob(ATTRIBUTES)?, 0o100644)?;
            let tree = repository.find_tree(builder.write()?)?;
            let signature = Signature::new(
                "Marcus Markiewicz",
                "audit@example.invalid",
                &Time::new(1_700_000_040, 0),
            )?;
            repository.commit(
                Some("HEAD"),
                &signature,
                &signature,
                "owned synthesized pack control",
                &tree,
                &[&parent],
            )?;
            let mut index = repository.index()?;
            index.read_tree(&tree)?;
            index.write()?;
        }
        fs::write(fixture.cwd.join(".gitattributes"), ATTRIBUTES)?;
        fs::write(fixture.cwd.join("tracked.txt"), b"a\r\nb\r\nc\r\nd\r\n")?;
        for args in [
            vec!["init"],
            vec!["assign", "-c", "default", "tracked.txt"],
            vec!["change", "selected"],
            vec!["chunk", "-c", "selected", "tracked.txt:1-1"],
        ] {
            if args[0] == "assign" {
                fs::write(fixture.cwd.join("tracked.txt"), EDITED)?;
            }
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let command = fixture.run_public_at(
                runtime,
                "synthesized pack setup",
                &args,
                &fixture.cwd,
                oracle,
            );
            let success = command.success;
            commands.push(command);
            if !success {
                return Err("synthesized pack setup command failed; see commands".into());
            }
        }
        let before = snapshot(&fixture)?;
        let package = fixture
            .home
            .parent()
            .ok_or("owned home has no parent")?
            .join("synthesized.dpk");
        let command = fixture.run_public_at(
            runtime,
            "synthesized pack",
            &[
                "pack".to_owned(),
                "selected".to_owned(),
                "-o".to_owned(),
                package.to_string_lossy().into_owned(),
            ],
            &fixture.cwd,
            oracle,
        );
        let success = command.success;
        commands.push(command);
        if !success {
            return Err("synthesized pack command failed; see commands".into());
        }
        let archive = read_archive(&package)?;
        let after = snapshot(&fixture)?;
        let actual = archive
            .manifest
            .records
            .iter()
            .map(|record| {
                json!({
                    "action": record.action.as_str(), "type": record.file_type.as_str(),
                    "path": record.depot_path, "orig": record.orig, "changed": record.changed,
                })
            })
            .collect::<Vec<_>>();
        let expected = json!([{
            "action": "edit", "type": "text", "path": "//depot/tracked.txt",
            "orig": OLD, "changed": SELECTED,
        }]);
        Ok(json!({
            "actual": actual, "expected": expected, "matches": json!(actual) == expected,
            "protected": before == after, "before": before, "after": after,
            "editedWorktree": fs::read(fixture.cwd.join("tracked.txt"))? == EDITED,
        }))
    })();
    let cleanup = fixture.cleanup();
    let row = json!({
        "runtime": match runtime {
            ControlRuntime::Oracle => "frozen",
            ControlRuntime::Native => "native",
        },
        "row": result.as_ref().ok(), "error": result.as_ref().err().map(ToString::to_string),
        "commands": commands, "cleanup": cleanup,
    });
    println!("PACK_SYNTHESIZED_ROW={row}");
    row
}

#[test]
fn selected_text_pack_matches_frozen_canonical_facets() {
    let oracle = verify_frozen_oracle().expect("G7_PACK_SYNTH_SETUP: frozen oracle");
    let before = pinned_oracle_evidence(&oracle);
    let rows = [
        measure(ControlRuntime::Oracle, &oracle),
        measure(ControlRuntime::Native, &oracle),
    ];
    let after = pinned_oracle_evidence(
        &verify_frozen_oracle().expect("G7_PACK_SYNTH_SETUP: retained oracle"),
    );
    println!(
        "G7_PACK_SYNTHESIZED_EVIDENCE={}",
        json!({"rows": rows, "oracleBefore": before, "oracleAfter": after})
    );
    assert_eq!(before, after, "G7_PACK_SYNTH_SETUP: oracle changed");
    for row in rows {
        assert_eq!(row["error"], Value::Null, "G7_PACK_SYNTH_SETUP");
        assert_eq!(row["cleanup"], json!({"Ok": null}), "G7_PACK_SYNTH_SETUP");
        assert_eq!(row["row"]["protected"], true, "G7_PACK_SYNTH_SETUP");
        assert_eq!(row["row"]["editedWorktree"], true, "G7_PACK_SYNTH_SETUP");
        assert_eq!(row["row"]["matches"], true, "G7_PACK_SYNTH_FORMS");
    }
}
