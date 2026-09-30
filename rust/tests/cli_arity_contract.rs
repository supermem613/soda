pub mod support;

use support::differential::assert_contract;

#[test]
fn commander_arity_errors_match_typescript_before_command_execution() {
    for args in [
        vec!["abort", "extra"],
        vec!["continue", "extra"],
        vec!["assign"],
        vec!["chunk"],
        vec!["doctor", "bogus"],
        vec!["dev", "bogus"],
        vec!["hooks", "bogus"],
        vec!["review", "bogus"],
        vec!["sidequest", "bogus"],
        vec!["status", "extra"],
    ] {
        assert_contract(&args);
    }
}
