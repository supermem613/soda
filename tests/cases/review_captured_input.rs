use std::collections::BTreeSet;
use std::fs;
use std::io::Cursor;

use serde_json::json;

use soda_rs::review_captured_input::{
    read_review_diff_file, read_review_diff_json, read_review_stdin, ReviewCapturedInputError,
};
use soda_rs::review_source::{
    assert_history_depth_alias_only, assert_review_source_selector, is_review_history_alias,
    resolve_review_history_depth, resolve_review_source, ResolvedReviewSource, ReviewSourceError,
    ReviewSourceKind, ReviewSourceOptions, ReviewSourceState,
};

#[test]
fn captured_input_projects_valid_envelopes_without_normalizing_records() {
    let records = read_review_diff_json(
        r#"{"ok":true,"command":"diff","data":[{"path":"a.txt","kind":"modify"},["raw","row"]]}"#,
        "fixture",
    )
    .expect("valid diff envelope should parse");

    assert_eq!(
        records.len(),
        2,
        "captured input should preserve both JSON data rows"
    );
    assert_eq!(records[0], json!({"path": "a.txt", "kind": "modify"}));
    assert_eq!(records[1], json!(["raw", "row"]));
}

#[test]
fn captured_input_decodes_invalid_utf8_lossily_from_file_and_stdin() {
    let path = std::env::temp_dir().join(format!(
        "soda-review-captured-input-{}.json",
        uuid::Uuid::new_v4()
    ));
    fs::write(
        &path,
        b"{\"ok\":true,\"command\":\"diff\",\"data\":[{\"label\":\"caf\xffe\"}]}",
    )
    .expect("captured input fixture should be writable");

    let records = read_review_diff_file(&path).expect("captured file should decode");
    assert_eq!(
        records.len(),
        1,
        "lossy file decoding should retain the JSON row"
    );
    assert_eq!(records[0]["label"], json!("caf\u{fffd}e"));

    let decoded = read_review_stdin(Cursor::new(b"caf\xff".to_vec())).expect("stdin should decode");
    assert_eq!(decoded, "caf\u{fffd}");

    fs::remove_file(path).expect("captured input fixture should be removable");
}

#[test]
fn captured_input_reports_parse_and_wrong_envelope_diagnostics() {
    let parse_error =
        read_review_diff_json("{", "stdin").expect_err("malformed JSON should be rejected");
    assert!(matches!(
        parse_error,
        ReviewCapturedInputError::Parse(message) if message.contains("stdin")
    ));

    let envelope_error =
        read_review_diff_json(r#"{"ok":false,"command":"diff","data":[]}"#, "capture.json")
            .expect_err("wrong diff envelope should be rejected");
    assert!(matches!(
        envelope_error,
        ReviewCapturedInputError::InvalidEnvelope {
            message,
            hint: Some(hint),
        } if message.contains("capture.json") && hint.contains("sd diff")
    ));
}

#[test]
fn captured_input_reports_file_read_errors() {
    let path = std::env::temp_dir().join(format!(
        "soda-review-captured-input-missing-{}",
        uuid::Uuid::new_v4()
    ));
    let error = read_review_diff_file(&path).expect_err("missing captured file should fail");
    assert!(matches!(
        error,
        ReviewCapturedInputError::Read(message) if !message.is_empty()
    ));
}

#[test]
fn review_source_rejects_selector_and_positional_conflicts() {
    let explicit_conflict = ReviewSourceOptions {
        from_diff: Some("diff.json".to_owned()),
        stdin: true,
        ..ReviewSourceOptions::default()
    };
    let error = assert_review_source_selector("tdiff", None, &explicit_conflict)
        .expect_err("explicit source selectors should conflict");
    assert!(error.message.contains("source selector conflict"));
    assert!(error.hint.is_some());

    let positional_conflict = ReviewSourceOptions {
        stream: Some("dev".to_owned()),
        ..ReviewSourceOptions::default()
    };
    let error = assert_review_source_selector("tdiff", Some("main"), &positional_conflict)
        .expect_err("a positional target should conflict with an explicit selector");
    assert!(error.message.contains("positional"));
}

#[test]
fn review_source_resolves_against_a_state_snapshot() {
    let state = ReviewSourceState {
        current_stream: "dev".to_owned(),
        streams: BTreeSet::from(["dev".to_owned(), "release".to_owned()]),
        changelists: BTreeSet::from(["cl-42".to_owned()]),
    };

    let stream = resolve_review_source(Some("release"), &ReviewSourceOptions::default(), &state);
    assert_eq!(
        stream,
        Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Stream,
            id: "release".to_owned(),
            stream: Some("release".to_owned()),
            c: None,
            dpk_path: None,
        })
    );

    let changelist = resolve_review_source(Some("cl-42"), &ReviewSourceOptions::default(), &state);
    assert_eq!(
        changelist,
        Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Changelist,
            id: "cl-42".to_owned(),
            stream: None,
            c: Some("cl-42".to_owned()),
            dpk_path: None,
        })
    );

    let commit = resolve_review_source(Some("HEAD"), &ReviewSourceOptions::default(), &state);
    assert_eq!(
        commit,
        Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Commit,
            id: "HEAD".to_owned(),
            stream: None,
            c: Some("HEAD".to_owned()),
            dpk_path: None,
        })
    );
}

#[test]
fn review_source_resolves_history_alias_and_depth() {
    assert!(is_review_history_alias(Some("...")));
    assert_eq!(
        resolve_review_history_depth(&ReviewSourceOptions::default()),
        25.0
    );
    assert_eq!(
        resolve_review_history_depth(&ReviewSourceOptions {
            m: Some("50".to_owned()),
            ..ReviewSourceOptions::default()
        }),
        50.0
    );
    assert_eq!(
        resolve_review_history_depth(&ReviewSourceOptions {
            m: Some("\u{feff}50".to_owned()),
            ..ReviewSourceOptions::default()
        }),
        50.0
    );
    assert_eq!(
        resolve_review_history_depth(&ReviewSourceOptions {
            m: Some("\u{0085}50".to_owned()),
            ..ReviewSourceOptions::default()
        }),
        25.0
    );
    assert_eq!(
        resolve_review_history_depth(&ReviewSourceOptions {
            m: Some("50views".to_owned()),
            ..ReviewSourceOptions::default()
        }),
        50.0
    );

    let accepted = ReviewSourceOptions {
        m: Some("50".to_owned()),
        ..ReviewSourceOptions::default()
    };
    assert_history_depth_alias_only("vdiff", true, &accepted)
        .expect("history depth should be accepted for the history alias");
}

#[test]
fn review_source_rejects_m_without_the_history_alias() {
    let options = ReviewSourceOptions {
        m: Some("50".to_owned()),
        ..ReviewSourceOptions::default()
    };
    let error = assert_history_depth_alias_only("vdiff", false, &options)
        .expect_err("-m should require the history alias");
    let ReviewSourceError { message, hint } = error;
    assert!(message.contains("vdiff"));
    assert!(hint.is_some());
}
