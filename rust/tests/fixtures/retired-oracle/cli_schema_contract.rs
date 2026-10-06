pub mod support;

use support::differential::{invoke_rust, invoke_typescript, normalized_schema};

#[test]
fn schema_catalog_matches_typescript() {
    for args in [
        vec!["schema"],
        vec!["schema", "-s"],
        vec!["schema", "status"],
        vec!["schema", "shelf", "restore"],
    ] {
        let expected = invoke_typescript(&args);
        let actual = invoke_rust(&args);

        assert_eq!(actual.status, expected.status, "exit code for {args:?}");
        assert_eq!(
            normalized_schema(&actual.stdout),
            normalized_schema(&expected.stdout),
            "schema stdout for {args:?}"
        );
        assert_eq!(actual.stderr, expected.stderr, "stderr for {args:?}");
    }
}
