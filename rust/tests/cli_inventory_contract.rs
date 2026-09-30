pub mod support;

use support::differential::{assert_contract, invoke_rust, invoke_typescript};

fn assert_supported_help(command: &str) {
    let args = [command, "-h"];
    let expected = invoke_typescript(&args);
    let actual = invoke_rust(&args);
    let usage = format!("Usage: sd {command}");

    assert_eq!(
        expected.status, 0,
        "TypeScript help exit code for {command}"
    );
    assert_eq!(
        actual.status, expected.status,
        "Rust help exit code for {command}"
    );
    assert!(
        expected.stdout.is_empty(),
        "TypeScript stdout for {command}"
    );
    assert!(actual.stdout.is_empty(), "Rust stdout for {command}");
    assert!(
        expected.stderr.contains(&usage),
        "TypeScript help for {command}"
    );
    assert!(actual.stderr.contains(&usage), "Rust help for {command}");
}

#[test]
fn public_command_inventory_matches_typescript() {
    for command in ["abort", "continue"] {
        assert_supported_help(command);
    }
    for args in [vec!["reopen"], vec!["reopen", "-h"]] {
        assert_contract(&args);
    }
}
