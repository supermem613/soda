pub mod support;

use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use support::differential::{DifferentialFixture, Invocation};

const CASE_MANIFEST: &str = include_str!("fixtures/runtime_state_cases.json");

#[derive(Debug, Deserialize)]
struct CaseManifest {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    scenarios: Vec<Scenario>,
}

#[derive(Debug, Deserialize)]
struct Scenario {
    id: String,
    #[serde(rename = "sourceTests")]
    source_tests: Vec<String>,
    facets: Vec<String>,
}

fn assert_success(invocation: &Invocation, label: &str) {
    assert_eq!(
        invocation.status, 0,
        "{label} failed\nstdout:\n{}\nstderr:\n{}",
        invocation.stdout, invocation.stderr
    );
}

fn validate_manifest(manifest: &CaseManifest) -> BTreeSet<String> {
    assert_eq!(
        manifest.schema_version, 1,
        "runtime fixture manifest schema"
    );
    assert_eq!(
        manifest.scenarios.len(),
        4,
        "runtime fixture scenario count"
    );

    let expected_ids = BTreeSet::from([
        "rust-starts-typescript-continues".to_owned(),
        "rust-writes-typescript-reads".to_owned(),
        "typescript-starts-rust-continues".to_owned(),
        "typescript-writes-rust-reads".to_owned(),
    ]);
    let mut ids = BTreeSet::new();
    for scenario in &manifest.scenarios {
        assert!(
            ids.insert(scenario.id.clone()),
            "manifest scenario id must be unique: {}",
            scenario.id
        );
        assert!(
            !scenario.source_tests.is_empty(),
            "scenario source tests are required"
        );
        for source_test in &scenario.source_tests {
            assert!(
                source_test.starts_with("test/component/")
                    || source_test.starts_with("test/contracts/"),
                "source test must be under test/component or test/contracts: {source_test}"
            );
            assert!(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .expect("Rust crate has a repository parent")
                    .join(source_test)
                    .is_file(),
                "manifest source test must exist: {source_test}"
            );
        }

        let facets = scenario.facets.iter().cloned().collect::<BTreeSet<_>>();
        for required in [
            "envelope",
            "repository-state",
            "workspace-state",
            scenario.id.as_str(),
        ] {
            assert!(
                facets.contains(required),
                "scenario {} misses facet {required}",
                scenario.id
            );
        }
    }
    assert_eq!(ids, expected_ids, "manifest executable scenario ids");
    ids
}

fn invoke_runtime(fixture: &DifferentialFixture, typescript: bool, args: &[&str]) -> Invocation {
    if typescript {
        fixture.invoke_typescript(args)
    } else {
        fixture.invoke_rust(args)
    }
}

fn execute_scenario(id: &str) -> Value {
    let fixture = DifferentialFixture::new();
    let writer_is_typescript = id.starts_with("typescript-");
    let restart_handoff = id.contains("-starts-");
    assert!(
        matches!(
            id,
            "typescript-writes-rust-reads"
                | "rust-writes-typescript-reads"
                | "typescript-starts-rust-continues"
                | "rust-starts-typescript-continues"
        ),
        "unknown runtime scenario: {id}"
    );

    let init = invoke_runtime(&fixture, writer_is_typescript, &["init"]);
    assert_success(&init, &format!("{id} init"));

    fixture.write_worktree_file("tracked.txt", b"changed\n");

    let change = invoke_runtime(&fixture, writer_is_typescript, &["change", "parity"]);
    assert_success(&change, &format!("{id} change"));

    let assign = invoke_runtime(
        &fixture,
        writer_is_typescript,
        &["assign", "-c", "parity", "tracked.txt"],
    );
    assert_success(&assign, &format!("{id} assign"));

    if restart_handoff {
        fixture.write_worktree_file("continued.txt", b"continued\n");
        let continuer_is_typescript = !writer_is_typescript;
        let continue_change = invoke_runtime(
            &fixture,
            continuer_is_typescript,
            &["change", "continuation"],
        );
        assert_success(&continue_change, &format!("{id} continuation change"));
        let continue_assign = invoke_runtime(
            &fixture,
            continuer_is_typescript,
            &["assign", "-c", "continuation", "continued.txt"],
        );
        assert_success(&continue_assign, &format!("{id} continuation assign"));
    }

    let typescript_status = fixture.invoke_typescript(&["status"]);
    assert_success(&typescript_status, &format!("{id} TypeScript status"));
    let rust_status = fixture.invoke_rust(&["status"]);
    assert_success(&rust_status, &format!("{id} Rust status"));
    assert_eq!(
        fixture.normalized_fixture_stream(&typescript_status.stdout),
        fixture.normalized_fixture_stream(&rust_status.stdout),
        "{id} status envelope parity"
    );

    let typescript_opened = fixture.invoke_typescript(&["opened"]);
    assert_success(&typescript_opened, &format!("{id} TypeScript opened"));
    let rust_opened = fixture.invoke_rust(&["opened"]);
    assert_success(&rust_opened, &format!("{id} Rust opened"));
    assert_eq!(
        fixture.normalized_fixture_stream(&typescript_opened.stdout),
        fixture.normalized_fixture_stream(&rust_opened.stdout),
        "{id} opened envelope parity"
    );

    fixture.logical_snapshot(
        &typescript_status,
        &rust_status,
        &typescript_opened,
        &rust_opened,
    )
}

#[test]
fn manifest_backed_runtime_state_is_cross_reader_compatible() {
    let manifest: CaseManifest =
        serde_json::from_str(CASE_MANIFEST).expect("runtime fixture manifest must be JSON");
    let ids = validate_manifest(&manifest);
    let mut execution_counts = BTreeMap::new();
    let mut snapshots = BTreeMap::new();

    for scenario in &manifest.scenarios {
        let count = execution_counts.entry(scenario.id.clone()).or_insert(0);
        *count += 1;
        let snapshot = execute_scenario(&scenario.id);
        snapshots.insert(scenario.id.clone(), snapshot);
    }

    for id in ids {
        assert_eq!(
            execution_counts.get(&id),
            Some(&1),
            "manifest scenario must execute exactly once: {id}"
        );
    }

    assert_eq!(
        snapshots.get("typescript-writes-rust-reads"),
        snapshots.get("rust-writes-typescript-reads"),
        "equivalent TypeScript and Rust mutations must have equal normalized logical state"
    );
    assert_eq!(
        snapshots.get("typescript-starts-rust-continues"),
        snapshots.get("rust-starts-typescript-continues"),
        "restart handoff mutations must have equal normalized logical state"
    );
}

#[test]
fn invalid_commands_fail_before_durable_state_mutation() {
    let mut failures = Vec::new();
    for typescript in [true, false] {
        let fixture = DifferentialFixture::new();
        let runtime = if typescript { "TypeScript" } else { "Rust" };
        let init = invoke_runtime(&fixture, typescript, &["init"]);
        assert_success(&init, &format!("{runtime} failure fixture init"));

        let before = fixture.durable_state_snapshot();
        let invalid = invoke_runtime(&fixture, typescript, &["assign"]);
        assert_ne!(invalid.status, 0, "{runtime} invalid assign must fail");
        let after = fixture.durable_state_snapshot();
        assert_eq!(
            after, before,
            "{runtime} invalid assign must fail before durable mutation"
        );
        failures.push(serde_json::json!({
            "status": invalid.status,
            "stdout": fixture.normalized_fixture_stream(&invalid.stdout),
            "stderr": fixture.normalized_fixture_stream(&invalid.stderr),
        }));
    }

    assert_eq!(
        failures[0], failures[1],
        "TypeScript and Rust failure envelopes must match"
    );
}
