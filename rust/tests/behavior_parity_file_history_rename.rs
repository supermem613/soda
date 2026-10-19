// Reuse the sealed fixture and preservation helpers without changing their proof.
include!("behavior_parity_file_history_graph.rs");

fn measure_edited_rename(runtime: ControlRuntime, oracle: &VerifiedOracle) -> Vec<Value> {
    let mut fixture = DisposableFixture::new(true);
    let repo = Repository::open(&fixture.cwd).expect("owned repository");
    let second = repo.head().expect("HEAD").peel_to_commit().expect("parent");
    let mut names = BTreeMap::from([
        (second.id().to_string(), "seed-second".to_owned()),
        (
            second.parent_id(0).expect("root").to_string(),
            "seed-root".to_owned(),
        ),
    ]);
    fs::write(
        fixture.cwd.join("old.txt"),
        b"old heading\nstable one\nstable two\nstable three\nstable four\nstable five\n",
    )
    .expect("original file");
    let introduced = commit(&repo, "introduce", &mut names, &[second.id()], true);
    fs::rename(fixture.cwd.join("old.txt"), fixture.cwd.join("new.txt")).expect("owned rename");
    fs::write(
        fixture.cwd.join("new.txt"),
        b"new heading\nstable one\nstable two\nstable three\nstable four\nstable five\n",
    )
    .expect("renamed selected-line edit");
    commit(&repo, "rename-edit", &mut names, &[introduced], true);
    let mut walk = repo.revwalk().expect("history measurement");
    walk.push_head().expect("history tip");
    let measured = walk
        .inspect(|oid| {
            oid.as_ref().expect("history object");
        })
        .count();
    assert_eq!(measured, names.len(), "G_SETUP: complete labels");
    assert!(
        fixture.run(runtime, ControlCommand::Init, oracle).success,
        "G_SETUP: init"
    );
    let prime = fixture.run_public_at(
        runtime,
        "reword",
        &[
            "reword".to_owned(),
            "-c".to_owned(),
            "default".to_owned(),
            "-d".to_owned(),
            "Edited rename controls".to_owned(),
        ],
        &fixture.cwd,
        oracle,
    );
    assert!(prime.success, "G_SETUP: journal: {prime:?}");
    let mut records = Vec::new();
    for (label, options) in [
        ("ordinary", vec!["new.txt"]),
        ("line", vec!["-l", "1,1", "new.txt"]),
        ("full", vec!["-l", "1,6", "new.txt"]),
    ] {
        let mut args = vec!["filelog".to_owned()];
        args.extend(options.into_iter().map(str::to_owned));
        let before = fixture.snapshot_origin();
        let result = fixture.run_public_at(runtime, "filelog", &args, &fixture.cwd, oracle);
        let after = fixture.snapshot_origin();
        let (diagnostics, preserved, journal) = protected(&before, &after, &result);
        let output: Value = serde_json::from_str(&result.stdout).expect("terminal JSON");
        assert_eq!(output["command"], "filelog");
        assert_eq!(output["schemaVersion"], 2);
        let mut payload = if result.success {
            output["data"].clone()
        } else {
            output["error"].clone()
        };
        normalize(&mut payload, &names);
        let evidence = json!({
            "runtime": format!("{runtime:?}"), "scenario": label,
            "result": result, "payload": payload, "before": before, "after": after,
            "journal": journal, "diagnostics": diagnostics, "preserved": preserved,
            "commits": names, "measuredCommits": measured,
        });
        println!("FILE_HISTORY_RENAME_EVIDENCE={evidence}");
        records.push(evidence);
    }
    let cleanup = fixture.cleanup();
    println!(
        "FILE_HISTORY_RENAME_CLEANUP={}",
        json!({"runtime": format!("{runtime:?}"), "cleanup": cleanup})
    );
    assert_eq!(cleanup, Ok(()), "G_SETUP: explicit cleanup");
    records
}

#[test]
#[ignore = "paired immutable-reference/native edited rename patch contracts"]
fn edited_rename_matches_public_queries() {
    let oracle = verify_frozen_oracle().expect("immutable reference");
    println!(
        "FILE_HISTORY_RENAME_ORACLE={}",
        pinned_oracle_evidence(&oracle)
    );
    let reference = measure_edited_rename(ControlRuntime::Oracle, &oracle);
    let native = measure_edited_rename(ControlRuntime::Native, &oracle);
    let mut failures = Vec::new();
    for (expected, actual) in reference.iter().zip(&native) {
        assert_eq!(expected["scenario"], actual["scenario"]);
        assert_eq!(expected["result"]["success"], true, "G_SETUP: {expected}");
        for row in [expected, actual] {
            assert_eq!(row["diagnostics"], true, "G_DIAGNOSTIC: {row}");
            assert_eq!(row["preserved"], true, "G_PRESERVATION: {row}");
        }
        if actual["result"]["success"] != expected["result"]["success"]
            || actual["payload"] != expected["payload"]
        {
            failures.push(json!({
                "scenario": expected["scenario"],
                "expected": expected["payload"], "actual": actual["payload"],
            }));
        }
    }
    assert!(
        failures.is_empty(),
        "G_FILE_HISTORY_RENAME: {}",
        serde_json::to_string_pretty(&failures).expect("failures")
    );
}
