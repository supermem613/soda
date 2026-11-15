use serde_json::json;
use soda_rs::review_sessions::build_review_session_structure;

mod review_sessions {
    use super::*;

    #[test]
    fn javascript_number_rounds_large_radix_counts() {
        let structure = build_review_session_structure(
            "large-radix",
            &[json!({
                "kind": "file",
                "path": "large.bin",
                "additions": "0x604f1a86f5bbc2229337be32cc8b99b",
            })],
            Some("2026-09-28T16:05:01.980Z".to_owned()),
        )
        .expect("large radix review structure should build");

        assert_eq!(structure.files[0].additions, Some(8.001038567653154e36));
    }

    #[test]
    fn javascript_number_accepts_ecmascript_bom_counts() {
        let structure = build_review_session_structure(
            "bom-decimal",
            &[json!({
                "kind": "file",
                "path": "bom.txt",
                "additions": "\u{feff}1",
            })],
            Some("2026-09-28T16:05:01.980Z".to_owned()),
        )
        .expect("BOM-wrapped decimal review structure should build");

        assert_eq!(structure.files[0].additions, Some(1.0));
    }

    #[test]
    fn javascript_ecmascript_whitespace_rejects_nel() {
        let structure = build_review_session_structure(
            "nel-decimal",
            &[json!({
                "kind": "file",
                "path": "nel.txt",
                "additions": "\u{0085}1",
            })],
            Some("2026-09-28T16:05:01.980Z".to_owned()),
        )
        .expect("NEL-wrapped decimal review structure should build");

        assert_eq!(structure.files[0].additions, None);
    }

    #[test]
    fn radix_number_matches_node_boundaries_and_rejects_overflow() {
        let count = |value: &str| {
            let structure = build_review_session_structure(
                "radix-boundaries",
                &[json!({
                    "kind": "file",
                    "path": "count.bin",
                    "additions": value,
                })],
                Some("2026-09-28T16:05:01.980Z".to_owned()),
            )
            .expect("radix review structure should build");
            structure.files[0].additions
        };

        for (value, bits) in [
            ("0x40000000000002", 0x4350000000000000),
            ("0x40000000000003", 0x4350000000000001),
            ("0x80000000000004", 0x4360000000000000),
            ("0x8000000000000c", 0x4360000000000002),
            ("0x100000000000008", 0x4370000000000000),
            ("0x100000000000018", 0x4370000000000002),
            ("0o1000000000000000002", 0x4350000000000000),
            ("0o2000000000000000004", 0x4360000000000000),
        ] {
            assert_eq!(count(value), Some(f64::from_bits(bits)));
        }

        assert_eq!(count(&format!("0x{}", "0".repeat(10_000))), Some(0.0));
        for value in [
            format!("0x2{}", "0".repeat(256)),
            format!("0x1{}", "0".repeat(512)),
            format!("0x{}{}", "fffffffffffffc", "0".repeat(242)),
        ] {
            assert_eq!(count(&value), None);
        }
        assert_eq!(count(&format!("0x2{}g", "0".repeat(256))), None);
    }

    #[test]
    fn radix_number_rounds_halfway_cases_to_even() {
        let lower_half = build_review_session_structure(
            "halfway-lower",
            &[json!({
                "kind": "file",
                "path": "lower.bin",
                "additions": "0x20000000000001",
            })],
            Some("2026-09-28T16:05:01.980Z".to_owned()),
        )
        .expect("lower halfway review structure should build");
        assert_eq!(lower_half.files[0].additions, Some(9007199254740992.0));

        let upper_half = build_review_session_structure(
            "halfway-upper",
            &[json!({
                "kind": "file",
                "path": "upper.bin",
                "additions": "0x20000000000003",
            })],
            Some("2026-09-28T16:05:01.980Z".to_owned()),
        )
        .expect("upper halfway review structure should build");
        assert_eq!(upper_half.files[0].additions, Some(9007199254740996.0));
    }
}
