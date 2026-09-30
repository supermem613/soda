use serde_json::Value;
pub mod support;

use support::differential::assert_exact_contract;

#[test]
fn every_command_help_screen_matches_typescript() {
    let catalog: Value = serde_json::from_str(include_str!("../src/schema_catalog.json"))
        .expect("parse schema catalog");
    let commands = catalog["commands"]
        .as_array()
        .expect("schema commands must be an array");

    for command in commands {
        let mut args = command["path"]
            .as_array()
            .expect("command path must be an array")
            .iter()
            .map(|part| {
                part.as_str()
                    .expect("path part must be a string")
                    .to_owned()
            })
            .collect::<Vec<_>>();
        args.push("-h".to_owned());
        assert_exact_contract(&args);
    }
}
