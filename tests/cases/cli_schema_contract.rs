use crate::support;
use std::process::Command;

#[test]
fn schema_catalog_matches_frozen_reference() {
    support::cli_contract::assert_group("schema");
}

#[test]
fn vdiff_schema_makes_bare_launch_canonical_without_removing_deep_links() {
    let output = Command::new(env!("CARGO_BIN_EXE_sd"))
        .arg("schema")
        .output()
        .expect("run sd schema");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let schema: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse sd schema");
    let vdiff = schema["commands"]
        .as_array()
        .expect("schema commands")
        .iter()
        .find(|command| command["path"] == serde_json::json!(["vdiff"]))
        .expect("vdiff schema");

    assert_eq!(
        vdiff["examples"][0], "vdiff",
        "bare vdiff must lead the interactive examples"
    );
    assert!(
        vdiff["examples"]
            .as_array()
            .expect("vdiff examples")
            .contains(&serde_json::json!("diff | sd vdiff -i")),
        "pipeline example must render with one sd prefix"
    );
    let description = vdiff["description"].as_str().expect("vdiff description");
    assert!(
        description.contains("canonical interactive entry"),
        "vdiff description must name bare invocation as canonical: {description}"
    );
    let metadata_flag = vdiff["input"]["flags"]
        .as_array()
        .expect("vdiff flags")
        .iter()
        .find(|flag| flag["name"] == "-w")
        .expect("-w flag");
    assert!(
        metadata_flag["summary"]
            .as_str()
            .expect("-w summary")
            .contains("metadata"),
        "-w must describe its no-window metadata behavior"
    );
    assert!(
        description.contains("lazily")
            && description.contains("history")
            && description.contains("deep links"),
        "vdiff description must document lazy history and supported deep links: {description}"
    );
    let examples = vdiff["labeledExamples"]
        .as_array()
        .expect("vdiff labeled examples");
    assert!(
        examples
            .iter()
            .any(|example| example["command"] == "vdiff ..."),
        "explicit history deep link must remain supported"
    );
    assert!(
        examples
            .iter()
            .any(|example| example["command"] == "vdiff ."),
        "current-stream deep link must remain supported"
    );
}
