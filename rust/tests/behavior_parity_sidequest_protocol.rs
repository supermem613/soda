#[path = "support/behavior_parity.rs"]
mod behavior_parity;

use behavior_parity::{
    json_contains_canonical_path, pinned_oracle_evidence, reported_child_path,
    verify_frozen_oracle, CommandRecord, ControlCommand, ControlRuntime, DisposableFixture,
    OriginSnapshot, VerifiedOracle,
};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn setup_controls(
    fixture: &DisposableFixture,
    runtime: ControlRuntime,
    oracle: &VerifiedOracle,
) -> (CommandRecord, CommandRecord) {
    let version = fixture.run(runtime, ControlCommand::Version, oracle);
    let init = fixture.run(runtime, ControlCommand::Init, oracle);
    (version, init)
}

#[test]
fn sidequest_sparse_cone_public_consumers_preserve_selection(
) -> Result<(), Box<dyn std::error::Error>> {
    let oracle = verify_frozen_oracle()?;
    for selected in ["src", "src/cli"] {
        let mut states = Vec::new();
        for runtime in [ControlRuntime::Oracle, ControlRuntime::Native] {
            let mut fixture = DisposableFixture::new(true);
            {
                let repository = git2::Repository::open(&fixture.cwd)?;
                fs::create_dir_all(fixture.cwd.join("src"))?;
                fs::create_dir_all(fixture.cwd.join("src").join("cli"))?;
                fs::create_dir_all(fixture.cwd.join("src").join("other"))?;
                fs::create_dir_all(fixture.cwd.join("docs"))?;
                fs::write(fixture.cwd.join("src").join("selected.txt"), b"selected\n")?;
                fs::write(
                    fixture.cwd.join("src").join("cli").join("selected.txt"),
                    b"nested\n",
                )?;
                fs::write(
                    fixture.cwd.join("src").join("other").join("hidden.txt"),
                    b"hidden\n",
                )?;
                fs::write(fixture.cwd.join("docs").join("guide.txt"), b"guide\n")?;
                let mut index = repository.index()?;
                index.add_path(Path::new("src/selected.txt"))?;
                index.add_path(Path::new("src/cli/selected.txt"))?;
                index.add_path(Path::new("src/other/hidden.txt"))?;
                index.add_path(Path::new("docs/guide.txt"))?;
                index.write()?;
                let tree = repository.find_tree(index.write_tree()?)?;
                let parent = repository.head()?.peel_to_commit()?;
                let signature = parent.author();
                repository.commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "sparse fixture",
                    &tree,
                    &[&parent],
                )?;
            }
            let init = fixture.run(runtime, ControlCommand::Init, &oracle);
            assert!(init.success, "{init:?}");
            let before = fixture.snapshot_origin();
            let root = fixture.home.join("owned-sparse-root");
            let start = fixture.run_public_at(
                runtime,
                "sparse-start",
                &[
                    "sidequest".into(),
                    "start".into(),
                    "sparse".into(),
                    "-r".into(),
                    root.to_string_lossy().into_owned(),
                    "-s".into(),
                    "off".into(),
                    "-z".into(),
                    selected.into(),
                ],
                &fixture.cwd,
                &oracle,
            );
            assert!(
                start.success,
                "SPARSE_NESTED_CONE_PUBLIC_START {selected}: {start:?}"
            );
            let child = reported_child_path(&start, &fixture.cwd, &root);
            let repository = git2::Repository::open(&child)?;
            let patterns = fs::read(repository.path().join("info").join("sparse-checkout"))?;
            assert_eq!(
                patterns,
                if selected == "src" {
                    b"/*\n!/*/\n/src/\n".as_slice()
                } else {
                    b"/*\n!/*/\n/src/\n!/src/*/\n/src/cli/\n".as_slice()
                }
            );
            assert_eq!(fs::read(child.join("tracked.txt"))?, b"second\n");
            assert_eq!(
                fs::read(child.join("src").join("selected.txt"))?,
                b"selected\n"
            );
            assert_eq!(
                fs::read(child.join("src").join("cli").join("selected.txt"))?,
                b"nested\n"
            );
            let index = repository.index()?;
            let entries = [
                "tracked.txt",
                "src/selected.txt",
                "src/cli/selected.txt",
                "src/other/hidden.txt",
                "docs/guide.txt",
            ]
            .map(|path| {
                index
                    .get_path(Path::new(path), 0)
                    .expect("sparse index entry")
            });
            for (entry, expected) in
                entries
                    .iter()
                    .zip([0, 0, 0, if selected == "src" { 0 } else { 0x4000 }, 0x4000])
            {
                assert_eq!(entry.flags_extended & 0x4000, expected);
            }
            let identity: Vec<_> = entries
                .iter()
                .map(|entry| {
                    (
                        entry.path.clone(),
                        entry.id,
                        entry.mode,
                        entry.flags_extended,
                    )
                })
                .collect();
            let index_bytes = fs::read(repository.path().join("index"))?;
            drop(index);
            fs::write(
                child.join("src").join("cli").join("selected.txt"),
                b"selected local\n",
            )?;
            let printed = fixture.run_public_at(
                runtime,
                "sparse-print",
                &["print".into(), "src/cli/selected.txt".into()],
                &child,
                &oracle,
            );
            assert!(printed.success, "{printed:?}");
            let envelope: Value = serde_json::from_str(&printed.stdout)?;
            assert_eq!(
                envelope["data"],
                serde_json::json!([{"path":"src/cli/selected.txt","content":"nested\n"}])
            );
            assert_eq!(fs::read(repository.path().join("index"))?, index_bytes);
            assert_eq!(
                fs::read(child.join("src").join("cli").join("selected.txt"))?,
                b"selected local\n"
            );
            fs::remove_file(child.join("src").join("selected.txt"))?;
            {
                let opened = fixture.run_public_at(
                    runtime,
                    "sparse-opened-characterization",
                    &["opened".into()],
                    &child,
                    &oracle,
                );
                assert!(opened.success, "{opened:?}");
                let envelope: Value = serde_json::from_str(&opened.stdout)?;
                let changes = envelope["data"]["changelists"]
                    .as_array()
                    .ok_or("opened changelists")?;
                let mut files = Vec::new();
                for change in changes {
                    for file in change["files"].as_array().ok_or("opened files")? {
                        files.push((
                            file["path"].as_str().ok_or("opened path")?,
                            file["action"].as_str().ok_or("opened action")?,
                        ));
                    }
                }
                files.sort_unstable();
                let mut expected = vec![
                    ("src/cli/selected.txt", "edit"),
                    ("src/selected.txt", "delete"),
                ];
                if matches!(runtime, ControlRuntime::Oracle) {
                    // Retain the frozen writer's defect, not its false-delete policy.
                    expected.push(("docs/guide.txt", "delete"));
                    if selected == "src/cli" {
                        expected.push(("src/other/hidden.txt", "delete"));
                    }
                    expected.sort_unstable();
                }
                assert_eq!(files, expected, "sparse opened must preserve real changes");
                println!("SPARSE_OPENED_CHARACTERIZATION runtime={runtime:?} selected={selected} data={envelope}");
                assert_eq!(fs::read(repository.path().join("index"))?, index_bytes);
                if matches!(runtime, ControlRuntime::Native) {
                    let status = fixture.run_public_at(
                        runtime,
                        "sparse-status",
                        &["status".into()],
                        &child,
                        &oracle,
                    );
                    assert!(status.success, "{status:?}");
                    let envelope: Value = serde_json::from_str(&status.stdout)?;
                    let actual = envelope["data"]["files"]
                        .as_array()
                        .ok_or("status files")?
                        .iter()
                        .map(|file| {
                            Ok((
                                file["path"].as_str().ok_or("status path")?,
                                file["action"].as_str().ok_or("status action")?,
                            ))
                        })
                        .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?;
                    assert_eq!(actual, expected);
                    assert_eq!(fs::read(repository.path().join("index"))?, index_bytes);
                }
            }
            assert!(unchanged_origin(&before, &fixture.snapshot_origin()));
            assert!(json_contains_canonical_path(
                &read_registry(&fixture),
                &child
            ));
            states.push((patterns, identity));
            drop(repository);
            fixture.cleanup()?;
            println!("SPARSE_SIDEQUEST_CLEANUP=removed-owned-root");
        }
        assert_eq!(states[1], states[0]);
    }
    Ok(())
}

fn setup_succeeded(version: &CommandRecord, init: &CommandRecord, expected: &str) -> bool {
    version.success && version.stdout.contains(expected) && init.success
}

fn unchanged_origin(before: &OriginSnapshot, after: &OriginSnapshot) -> bool {
    let seed_worktree = |snapshot: &OriginSnapshot| {
        snapshot
            .worktree
            .iter()
            .filter(|(path, _)| !path.starts_with(".sd/"))
            .map(|(path, state)| (path.clone(), state.clone()))
            .collect::<Vec<_>>()
    };
    before.head == after.head
        && before.refs.get("refs/heads/main") == after.refs.get("refs/heads/main")
        && before.refs.contains_key("refs/heads/main")
        && before.index == after.index
        && before
            .worktree
            .get("tracked.txt")
            .and_then(|state| state.bytes())
            == Some(&b"second\n"[..])
        && seed_worktree(before) == seed_worktree(after)
}

fn read_registry(fixture: &DisposableFixture) -> Value {
    let bytes = fs::read(fixture.registry_path()).expect("read disposable sidequest registry");
    serde_json::from_slice(&bytes).expect("parse disposable sidequest registry")
}

fn child_registry_proof(
    record: &CommandRecord,
    fixture: &DisposableFixture,
    sidequests_root: &Path,
    expected_child: &Path,
) -> bool {
    let child = reported_child_path(record, &fixture.cwd, sidequests_root);
    let expected_child = fs::canonicalize(expected_child).expect("canonicalize expected child");
    let registry = read_registry(fixture);
    json_contains_canonical_path(&registry, &fixture.cwd)
        && json_contains_canonical_path(&registry, &child)
        && child == expected_child
}

fn root_option(relative: bool) -> PathBuf {
    if !relative {
        return PathBuf::from("owned-root");
    }
    #[cfg(windows)]
    {
        PathBuf::from(r"..\owned-root")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("..").join("owned-root")
    }
}

struct RootCaseOutcome {
    evidence: Value,
    oracle_valid: bool,
    candidate_setup_valid: bool,
    candidate_started: bool,
    candidate_unknown_root: bool,
    candidate_matches: bool,
    candidate_summary: String,
}

fn collect_root_case(oracle: &VerifiedOracle, relative: bool) -> RootCaseOutcome {
    let mut reference = DisposableFixture::new(true);
    let mut candidate = DisposableFixture::new(true);
    let reference_root = reference
        .home
        .parent()
        .expect("reference fixture parent")
        .join("owned-root");
    let candidate_root = candidate
        .home
        .parent()
        .expect("candidate fixture parent")
        .join("owned-root");
    let configured_root = root_option(relative);
    reference.sidequest_root = Some(if relative {
        configured_root.clone()
    } else {
        reference_root.clone()
    });
    candidate.sidequest_root = Some(if relative {
        configured_root.clone()
    } else {
        candidate_root.clone()
    });

    let (reference_version, reference_init) =
        setup_controls(&reference, ControlRuntime::Oracle, oracle);
    let reference_setup_valid = setup_succeeded(&reference_version, &reference_init, "0.50.4");
    let reference_before = reference.snapshot_origin();
    let reference_start = reference_setup_valid.then(|| {
        reference.run(
            ControlRuntime::Oracle,
            ControlCommand::SidequestStart,
            oracle,
        )
    });
    let reference_after = reference.snapshot_origin();
    let reference_child_valid = reference_start.as_ref().is_some_and(|start| {
        start.success
            && child_registry_proof(
                start,
                &reference,
                &reference_root,
                &reference_root.join("baseline-control"),
            )
    });
    let reference_origin_valid = unchanged_origin(&reference_before, &reference_after);

    let (candidate_version, candidate_init) =
        setup_controls(&candidate, ControlRuntime::Native, oracle);
    let candidate_setup_valid = setup_succeeded(&candidate_version, &candidate_init, "0.50.8");
    let candidate_before = candidate.snapshot_origin();
    let candidate_start = (candidate_setup_valid
        && reference_start.as_ref().is_some_and(|start| start.success))
    .then(|| {
        candidate.run(
            ControlRuntime::Native,
            ControlCommand::SidequestStart,
            oracle,
        )
    });
    let candidate_after = candidate.snapshot_origin();
    let candidate_origin_valid = unchanged_origin(&candidate_before, &candidate_after);
    let candidate_child_valid = candidate_start.as_ref().is_some_and(|start| {
        start.success
            && child_registry_proof(
                start,
                &candidate,
                &candidate_root,
                &candidate_root.join("baseline-control"),
            )
    });
    let candidate_unknown_root = candidate_start.as_ref().is_some_and(|start| {
        if start.success {
            return false;
        }
        let diagnostic = format!("{} {}", start.stdout, start.stderr).to_ascii_lowercase();
        diagnostic.contains("-r")
            && (diagnostic.contains("unknown")
                || diagnostic.contains("unrecognized")
                || diagnostic.contains("unexpected argument")
                || diagnostic.contains("unexpected option"))
    });
    let candidate_summary = candidate_start.as_ref().map_or_else(
        || "candidate start was not run after setup/reference controls".to_owned(),
        |start| {
            format!(
                "success={}, args={:?}, stdout={}, stderr={}",
                start.success, start.args, start.stdout, start.stderr
            )
        },
    );

    let reference_cleanup = reference.cleanup();
    let candidate_cleanup = candidate.cleanup();
    let reference_cleanup_ok = reference_cleanup.is_ok();
    let reference_cleanup_error = reference_cleanup.as_ref().err().cloned();
    let candidate_cleanup_ok = candidate_cleanup.is_ok();
    let candidate_cleanup_error = candidate_cleanup.as_ref().err().cloned();
    let evidence = serde_json::json!({
        "form": if relative { "cwd-relative" } else { "absolute" },
        "configuredRoot": configured_root.to_string_lossy(),
        "referenceRoot": reference_root.to_string_lossy(),
        "candidateRoot": candidate_root.to_string_lossy(),
        "referenceVersion": reference_version,
        "referenceInit": reference_init,
        "referenceStart": reference_start,
        "referenceBefore": reference_before,
        "referenceAfter": reference_after,
        "referenceSetupValid": reference_setup_valid,
        "referenceChildRegistryValid": reference_child_valid,
        "referenceOriginUnchanged": reference_origin_valid,
        "candidateVersion": candidate_version,
        "candidateInit": candidate_init,
        "candidateStart": candidate_start,
        "candidateBefore": candidate_before,
        "candidateAfter": candidate_after,
        "candidateSetupValid": candidate_setup_valid,
        "candidateChildRegistryValid": candidate_child_valid,
        "candidateOriginUnchanged": candidate_origin_valid,
        "candidateUnknownRootDiagnostic": candidate_unknown_root,
        "referenceCleanup": {
            "success": reference_cleanup_ok,
            "error": reference_cleanup_error,
        },
        "candidateCleanup": {
            "success": candidate_cleanup_ok,
            "error": candidate_cleanup_error,
        },
    });
    let candidate_started = candidate_start.as_ref().is_some_and(|start| start.success);
    RootCaseOutcome {
        evidence,
        oracle_valid: reference_setup_valid
            && reference_start.as_ref().is_some_and(|start| start.success)
            && reference_child_valid
            && reference_origin_valid
            && reference_cleanup_ok,
        candidate_setup_valid: candidate_setup_valid && candidate_cleanup_ok,
        candidate_started,
        candidate_unknown_root,
        candidate_matches: candidate_started && candidate_child_valid && candidate_origin_valid,
        candidate_summary,
    }
}

#[test]
#[ignore = "explicit frozen live-oracle parity"]
fn sidequest_start_root_override_matches_reference() {
    let oracle = verify_frozen_oracle().expect("verify frozen oracle before G14");
    let seal_before = pinned_oracle_evidence(&oracle);
    let absolute = collect_root_case(&oracle, false);
    let relative = collect_root_case(&oracle, true);
    let seal_after = verify_frozen_oracle().expect("verify frozen oracle after G14");
    println!(
        "SIDEQUEST_PROTOCOL_EVIDENCE {}",
        serde_json::json!({
            "test": "sidequest_start_root_override_matches_reference",
            "oracleSealBefore": seal_before,
            "oracleSealAfter": pinned_oracle_evidence(&seal_after),
            "cases": [absolute.evidence, relative.evidence],
        })
    );

    for outcome in [&absolute, &relative] {
        assert!(
            outcome.oracle_valid,
            "G14 reference/setup/isolation evidence invalid: {}",
            outcome.evidence
        );
        assert!(
            outcome.candidate_setup_valid,
            "G14 native version/init/cleanup evidence invalid: {}",
            outcome.evidence
        );
        if !outcome.candidate_started {
            assert!(
                outcome.candidate_unknown_root,
                "native root-option failure was not an unknown -r diagnostic: {}",
                outcome.candidate_summary
            );
        }
        assert!(
            outcome.candidate_matches,
            "SIDEQUEST_BEHAVIOR_G14_ROOT_OVERRIDE contains unknown start option -r; candidate did not match the successful immutable-reference root override: {}",
            outcome.candidate_summary
        );
    }
}

fn default_sidequests_root(fixture: &DisposableFixture) -> PathBuf {
    fixture.home.join(".sd").join("sidequests")
}

fn data_record(stdout: &str) -> Result<Value, String> {
    let envelope: Value =
        serde_json::from_str(stdout).map_err(|error| format!("invalid JSON envelope: {error}"))?;
    let data = envelope
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "JSON envelope has no data array".to_owned())?;
    if data.len() != 1 {
        return Err(format!(
            "expected exactly one data record, got {}",
            data.len()
        ));
    }
    Ok(data[0].clone())
}

fn normalize_owned_child_paths(value: &mut Value, cwd: &Path, expected_child: &Path) {
    match value {
        Value::String(raw) => {
            let path = PathBuf::from(raw.as_str());
            let candidate = if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            };
            if fs::canonicalize(candidate).is_ok_and(|canonical| canonical == expected_child) {
                *raw = "<owned-child>".to_owned();
            }
        }
        Value::Array(values) => {
            for value in values {
                normalize_owned_child_paths(value, cwd, expected_child);
            }
        }
        Value::Object(values) => {
            for value in values.values_mut() {
                normalize_owned_child_paths(value, cwd, expected_child);
            }
        }
        _ => {}
    }
}

fn canonical_record_keys(record: &Value) -> bool {
    let expected = [
        "name",
        "path",
        "stream",
        "originStream",
        "owner",
        "base",
        "status",
        "bootstrapStatus",
        "bootstrapReason",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<BTreeSet<_>>();
    record
        .as_object()
        .map(|object| object.keys().cloned().collect::<BTreeSet<_>>() == expected)
        .unwrap_or(false)
}

fn profile_isolation(reference: &DisposableFixture, candidate: &DisposableFixture) -> bool {
    let reference_home = fs::canonicalize(&reference.home);
    let candidate_home = fs::canonicalize(&candidate.home);
    let reference_profile = fs::canonicalize(reference.profile_path());
    let candidate_profile = fs::canonicalize(candidate.profile_path());
    match (
        reference_home,
        candidate_home,
        reference_profile,
        candidate_profile,
    ) {
        (Ok(reference_home), Ok(candidate_home), Ok(reference_profile), Ok(candidate_profile)) => {
            reference_home != candidate_home
                && reference_profile != candidate_profile
                && reference_profile.starts_with(reference_home)
                && candidate_profile.starts_with(candidate_home)
                && reference_profile.is_file()
                && candidate_profile.is_file()
        }
        _ => false,
    }
}

#[test]
#[ignore = "explicit frozen live-oracle parity"]
fn sidequest_start_json_matches_reference() {
    let oracle = verify_frozen_oracle().expect("verify frozen oracle before G15");
    let seal_before = pinned_oracle_evidence(&oracle);
    let mut reference = DisposableFixture::new(true);
    let mut candidate = DisposableFixture::new(true);

    let (reference_version, reference_init) =
        setup_controls(&reference, ControlRuntime::Oracle, &oracle);
    let reference_setup_valid = setup_succeeded(&reference_version, &reference_init, "0.50.4");
    let reference_before = reference.snapshot_origin();
    let reference_start = reference_setup_valid.then(|| {
        reference.run(
            ControlRuntime::Oracle,
            ControlCommand::SidequestStart,
            &oracle,
        )
    });
    let reference_after = reference.snapshot_origin();
    let reference_data = reference_start
        .as_ref()
        .filter(|start| start.success)
        .map(|start| data_record(&start.stdout));
    let reference_root = default_sidequests_root(&reference);
    let reference_child = reference_start
        .as_ref()
        .filter(|start| start.success)
        .map(|start| reported_child_path(start, &reference.cwd, &reference_root));
    let reference_child_valid = reference_start
        .as_ref()
        .filter(|start| start.success)
        .zip(reference_child.as_ref())
        .is_some_and(|(_start, child)| {
            let expected = fs::canonicalize(reference_root.join("baseline-control"))
                .expect("canonicalize reference default child");
            let registry = read_registry(&reference);
            child.as_path() == expected.as_path()
                && json_contains_canonical_path(&registry, &reference.cwd)
                && json_contains_canonical_path(&registry, child)
        });

    let (candidate_version, candidate_init) =
        setup_controls(&candidate, ControlRuntime::Native, &oracle);
    let candidate_setup_valid = setup_succeeded(&candidate_version, &candidate_init, "0.50.8");
    let candidate_before = candidate.snapshot_origin();
    let candidate_start = (candidate_setup_valid
        && reference_start.as_ref().is_some_and(|start| start.success))
    .then(|| {
        candidate.run(
            ControlRuntime::Native,
            ControlCommand::SidequestStart,
            &oracle,
        )
    });
    let candidate_after = candidate.snapshot_origin();
    let candidate_data = candidate_start
        .as_ref()
        .filter(|start| start.success)
        .map(|start| data_record(&start.stdout));
    let candidate_root = default_sidequests_root(&candidate);
    let candidate_child = candidate_start
        .as_ref()
        .filter(|start| start.success)
        .map(|start| reported_child_path(start, &candidate.cwd, &candidate_root));
    let candidate_child_valid = candidate_start
        .as_ref()
        .filter(|start| start.success)
        .zip(candidate_child.as_ref())
        .is_some_and(|(_start, child)| {
            let expected = fs::canonicalize(candidate_root.join("baseline-control"))
                .expect("canonicalize candidate default child");
            let registry = read_registry(&candidate);
            child.as_path() == expected.as_path()
                && json_contains_canonical_path(&registry, &candidate.cwd)
                && json_contains_canonical_path(&registry, child)
        });
    let profiles_isolated = profile_isolation(&reference, &candidate);
    let reference_origin_unchanged = unchanged_origin(&reference_before, &reference_after);
    let candidate_origin_unchanged = unchanged_origin(&candidate_before, &candidate_after);

    let mut normalized_reference = reference_data
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .cloned();
    let mut normalized_candidate = candidate_data
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .cloned();
    if reference_child_valid && profiles_isolated {
        if let (Some(record), Some(child)) =
            (normalized_reference.as_mut(), reference_child.as_ref())
        {
            normalize_owned_child_paths(record, &reference.cwd, child);
        }
    }
    if candidate_child_valid && profiles_isolated {
        if let (Some(record), Some(child)) =
            (normalized_candidate.as_mut(), candidate_child.as_ref())
        {
            normalize_owned_child_paths(record, &candidate.cwd, child);
        }
    }

    let reference_base = normalized_reference
        .as_ref()
        .and_then(|record| record.get("base"))
        .and_then(Value::as_str);
    let candidate_base = normalized_candidate
        .as_ref()
        .and_then(|record| record.get("base").or_else(|| record.get("baseSha")))
        .and_then(Value::as_str);
    let base_oid_matches = reference_base.is_some() && reference_base == candidate_base;
    let reference_keys_valid = normalized_reference
        .as_ref()
        .is_some_and(canonical_record_keys);

    let reference_cleanup = reference.cleanup();
    let candidate_cleanup = candidate.cleanup();
    let reference_cleanup_ok = reference_cleanup.is_ok();
    let reference_cleanup_error = reference_cleanup.as_ref().err().cloned();
    let candidate_cleanup_ok = candidate_cleanup.is_ok();
    let candidate_cleanup_error = candidate_cleanup.as_ref().err().cloned();
    let seal_after = verify_frozen_oracle().expect("verify frozen oracle after G15");
    println!(
        "SIDEQUEST_PROTOCOL_EVIDENCE {}",
        serde_json::json!({
            "test": "sidequest_start_json_matches_reference",
            "oracleSealBefore": seal_before,
            "oracleSealAfter": pinned_oracle_evidence(&seal_after),
            "referenceVersion": reference_version,
            "referenceInit": reference_init,
            "referenceStart": reference_start,
            "referenceData": reference_data,
            "referenceNormalizedData": normalized_reference,
            "referenceBefore": reference_before,
            "referenceAfter": reference_after,
            "referenceChild": reference_child,
            "referenceChildRegistryValid": reference_child_valid,
            "referenceOriginUnchanged": reference_origin_unchanged,
            "candidateVersion": candidate_version,
            "candidateInit": candidate_init,
            "candidateStart": candidate_start,
            "candidateData": candidate_data,
            "candidateNormalizedData": normalized_candidate,
            "candidateBefore": candidate_before,
            "candidateAfter": candidate_after,
            "candidateChild": candidate_child,
            "candidateChildRegistryValid": candidate_child_valid,
            "candidateOriginUnchanged": candidate_origin_unchanged,
            "profilesIsolated": profiles_isolated,
            "referenceKeysValid": reference_keys_valid,
            "baseOidMatches": base_oid_matches,
            "recordsEqual": normalized_reference == normalized_candidate,
            "referenceCleanup": {
                "success": reference_cleanup_ok,
                "error": reference_cleanup_error,
            },
            "candidateCleanup": {
                "success": candidate_cleanup_ok,
                "error": candidate_cleanup_error,
            },
        })
    );

    assert!(
        reference_setup_valid
            && reference_start.as_ref().is_some_and(|start| start.success)
            && reference_cleanup_ok,
        "G15 immutable-reference version/init/start or cleanup failed: referenceStart={:?}",
        reference_start
    );
    assert!(
        candidate_setup_valid
            && candidate_start.as_ref().is_some_and(|start| start.success)
            && candidate_cleanup_ok,
        "G15 native version/init/start or cleanup failed: candidateStart={:?}",
        candidate_start
    );
    assert!(profiles_isolated, "G15 disposable profile isolation failed");
    assert!(
        reference_origin_unchanged && candidate_origin_unchanged,
        "G15 seed origin main/index/worktree changed"
    );
    assert!(
        reference_child_valid && candidate_child_valid,
        "G15 reported child or owned origin/child registry proof failed"
    );
    assert!(
        reference_data.as_ref().is_some_and(|result| result.is_ok())
            && candidate_data.as_ref().is_some_and(|result| result.is_ok()),
        "G15 start envelope must contain exactly one data record: reference={reference_data:?}; candidate={candidate_data:?}"
    );
    assert!(
        reference_keys_valid,
        "G15 immutable reference record keys differ from the canonical contract"
    );
    assert!(
        base_oid_matches,
        "G15 deterministic seed base OIDs differ: reference={reference_base:?}; candidate={candidate_base:?}"
    );
    assert!(
        normalized_reference == normalized_candidate,
        "SIDEQUEST_BEHAVIOR_G15_START_JSON shows native record differs from successful immutable-reference record; reference={normalized_reference:?}; native={normalized_candidate:?}"
    );
}
