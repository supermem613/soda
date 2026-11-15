pub mod support;

use support::differential::assert_contract;

#[test]
fn global_help_and_usage_match_typescript() {
    for args in [
        Vec::<&str>::new(),
        vec!["-h"],
        vec!["--help"],
        vec!["help"],
        vec!["help", "status"],
        vec!["help", "not-a-command"],
        vec!["status", "-h"],
        vec!["status", "--help"],
        vec!["schema", "--nope"],
        vec!["-ztag", "status"],
        vec!["-z", "-V"],
        vec!["-Z", "-V"],
        vec!["not-a-command"],
    ] {
        assert_contract(&args);
    }
}
