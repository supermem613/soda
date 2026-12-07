use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use soda_rs::dpk::{write_archive, DpkAction, DpkFileType, DpkManifest, DpkPayloads, DpkRecord};
use soda_rs::dpk_diff::DpkDiffError;
use soda_rs::review_captured::{resolve_offline_review_source, ReviewCapturedError};
use soda_rs::review_source::{
    ResolvedReviewSource, ReviewSourceError, ReviewSourceKind, ReviewSourceOptions,
};

fn temp_path(prefix: &str, extension: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "{prefix}-{}-{}.{}",
        std::process::id(),
        uuid::Uuid::new_v4(),
        extension
    ))
}

fn diff_options(path: &Path) -> ReviewSourceOptions {
    ReviewSourceOptions {
        from_diff: Some(path.display().to_string()),
        ..ReviewSourceOptions::default()
    }
}

#[test]
fn captured_diff_file_returns_its_original_json_records() {
    let path = temp_path("soda-review-captured-offline-diff", "json");
    let expected = vec![
        json!({"path": "src/main.rs", "kind": "file", "action": "modify"}),
        json!(["raw", "captured", 7]),
    ];
    let envelope = json!({
        "ok": true,
        "command": "diff",
        "data": expected,
    });
    fs::write(
        &path,
        serde_json::to_vec(&envelope).expect("captured diff fixture should serialize"),
    )
    .expect("captured diff fixture should be writable");

    let actual = resolve_offline_review_source(
        "tdiff",
        None,
        &diff_options(&path),
        None,
        &std::env::temp_dir(),
    )
    .map(|source| source.map(|source| (source.records, source.source)))
    .map_err(|error| error.to_string());

    fs::remove_file(&path).expect("captured diff fixture should be removable");

    assert_eq!(
        actual,
        Ok(Some((expected, None))),
        "captured diff file must return its original JSON records"
    );
}

#[test]
fn captured_stdin_returns_its_original_json_records() {
    let stdin_text =
        r#"{"ok":true,"command":"diff","data":[{"path":"src/lib.rs","kind":"file"},["raw",9]]}"#;
    let expected = vec![
        json!({"path": "src/lib.rs", "kind": "file"}),
        json!(["raw", 9]),
    ];
    let options = ReviewSourceOptions {
        stdin: true,
        ..ReviewSourceOptions::default()
    };

    let actual = resolve_offline_review_source(
        "tdiff",
        None,
        &options,
        Some(stdin_text),
        &std::env::temp_dir(),
    )
    .map(|source| source.map(|source| (source.records, source.source)))
    .map_err(|error| error.to_string());

    assert_eq!(
        actual,
        Ok(Some((expected, None))),
        "captured stdin must return its original JSON records"
    );
}

#[test]
fn positional_dpk_source_preserves_offline_metadata_and_read_only_records() {
    let working_dir = temp_path("soda-review-captured-offline-working", "dir");
    fs::create_dir(&working_dir).expect("offline working directory should be creatable");
    let archive_path = working_dir.join("offline-review.DPK");
    let target = "offline-review.DPK";
    let record = DpkRecord::new(
        1,
        DpkAction::Edit,
        DpkFileType::Text,
        "//depot/src/offline.txt",
        1,
        "//depot/src/offline.txt",
        DpkPayloads::new(Some(b"before\n".to_vec()), Some(b"after\n".to_vec()), None),
    );
    let manifest = DpkManifest::new(
        "soda-native",
        "offline-user",
        "offline-client",
        1,
        vec!["captured review".to_owned()],
        vec![record],
    );
    write_archive(&archive_path, &manifest).expect("DPK fixture should be writable");

    let actual = resolve_offline_review_source(
        "vdiff",
        Some(target),
        &ReviewSourceOptions::default(),
        None,
        &working_dir,
    )
    .map(|source| {
        source.map(|source| {
            let metadata = source.records.first().cloned().unwrap_or(Value::Null);
            let file = source.records.get(1).cloned().unwrap_or(Value::Null);
            (
                source.source,
                json!({
                    "kind": metadata["kind"],
                    "source": metadata["source"],
                    "sourceKind": metadata["sourceKind"],
                    "sourceId": metadata["sourceId"],
                    "readOnly": metadata["readOnly"],
                    "archive": metadata["archive"],
                    "version": metadata["version"],
                    "description": metadata["description"],
                    "provenance": metadata["provenance"],
                }),
                (
                    file["readOnly"].clone(),
                    file["diff"]
                        .as_str()
                        .map(|diff| diff.contains("+after"))
                        .unwrap_or(false),
                ),
            )
        })
    })
    .map_err(|error| error.to_string());
    let expected_source = Some(ResolvedReviewSource {
        kind: ReviewSourceKind::Dpk,
        id: target.to_owned(),
        stream: None,
        c: None,
        dpk_path: Some(archive_path.display().to_string()),
    });
    let expected_metadata = json!({
        "kind": "meta",
        "source": "dpk",
        "sourceKind": "dpk",
        "sourceId": target,
        "readOnly": true,
        "archive": archive_path.display().to_string(),
        "version": 6,
        "description": "captured review",
        "provenance": {},
    });
    let expected_file = (json!(true), true);

    fs::remove_file(&archive_path).expect("DPK fixture should be removable");
    fs::remove_dir(&working_dir).expect("offline working directory should be removable");

    assert_eq!(
        actual,
        Ok(Some((expected_source, expected_metadata, expected_file))),
        "positional .dpk must resolve to an offline source with read-only metadata"
    );
}

#[test]
fn positional_dpk_preserves_archive_path_extension_case() {
    let working_dir = temp_path("soda-review-captured-offline-case", "dir");
    fs::create_dir(&working_dir).expect("offline working directory should be creatable");
    let archive_path = working_dir.join("offline-review.DPK");
    let target = "offline-review.DPK";
    let record = DpkRecord::new(
        1,
        DpkAction::Edit,
        DpkFileType::Text,
        "//depot/src/offline-case.txt",
        1,
        "//depot/src/offline-case.txt",
        DpkPayloads::new(Some(b"before\n".to_vec()), Some(b"after\n".to_vec()), None),
    );
    let manifest = DpkManifest::new(
        "soda-native",
        "offline-user",
        "offline-client",
        1,
        vec!["captured review".to_owned()],
        vec![record],
    );
    write_archive(&archive_path, &manifest).expect("DPK fixture should be writable");

    let actual = resolve_offline_review_source(
        "vdiff",
        Some(target),
        &ReviewSourceOptions::default(),
        None,
        &working_dir,
    )
    .map(|source| {
        source.map(|source| {
            (
                source.source.and_then(|resolved| resolved.dpk_path),
                source
                    .records
                    .first()
                    .and_then(|record| record["archive"].as_str().map(str::to_owned)),
            )
        })
    })
    .map_err(|error| error.to_string());
    let expected_path = archive_path.display().to_string();

    fs::remove_file(&archive_path).expect("DPK fixture should be removable");
    fs::remove_dir(&working_dir).expect("offline working directory should be removable");

    assert_eq!(
        actual,
        Ok(Some((Some(expected_path.clone()), Some(expected_path)))),
        "DPK resolved path and archive metadata should preserve the supplied path case"
    );
}

#[test]
fn live_sources_are_left_for_the_normal_resolution_path() {
    let commit_actual = resolve_offline_review_source(
        "vdiff",
        Some("abc123"),
        &ReviewSourceOptions::default(),
        None,
        &std::env::temp_dir(),
    )
    .map(|source| source.map(|captured| captured.source))
    .map_err(|error| error.to_string());
    let empty_from_diff_actual = resolve_offline_review_source(
        "vdiff",
        None,
        &ReviewSourceOptions {
            from_diff: Some(String::new()),
            ..ReviewSourceOptions::default()
        },
        None,
        &std::env::temp_dir(),
    )
    .map(|source| source.map(|captured| captured.source))
    .map_err(|error| error.to_string());

    assert_eq!(
        (commit_actual, empty_from_diff_actual),
        (Ok(None), Ok(None)),
        "live sources must hand off to normal source resolution"
    );
}

#[test]
fn malformed_positional_dpk_returns_an_explicit_invalid_archive_error() {
    let working_dir = temp_path("soda-review-captured-offline-invalid", "dir");
    fs::create_dir(&working_dir).expect("offline working directory should be creatable");
    let archive_path = working_dir.join("malformed.DPK");
    let target = "malformed.DPK";
    fs::write(&archive_path, b"not a zip").expect("malformed DPK fixture should be writable");

    let actual = resolve_offline_review_source(
        "vdiff",
        Some(target),
        &ReviewSourceOptions::default(),
        None,
        &working_dir,
    );
    let expected_prefix = format!(
        "invalid .dpk archive {}: invalid DPK ZIP archive",
        archive_path.display()
    );

    fs::remove_file(&archive_path).expect("malformed DPK fixture should be removable");
    fs::remove_dir(&working_dir).expect("offline working directory should be removable");

    assert!(
        matches!(
            actual,
            Err(ReviewCapturedError::Dpk(DpkDiffError::Invalid(message)))
                if message.starts_with(&expected_prefix)
        ),
        "malformed positional DPK must return an explicit DPK invalid-archive error"
    );
}

#[test]
fn conflicting_selectors_return_the_existing_selector_error() {
    let options = ReviewSourceOptions {
        from_diff: Some("captured.json".to_owned()),
        stdin: true,
        ..ReviewSourceOptions::default()
    };

    let actual =
        resolve_offline_review_source("tdiff", None, &options, Some(""), &std::env::temp_dir());

    assert!(
        matches!(
            actual,
            Err(ReviewCapturedError::Selector(ReviewSourceError { message, .. }))
                if message.contains("source selector conflict")
        ),
        "conflicting selectors must return the existing selector error"
    );
}

#[test]
fn stdin_selected_without_supplied_text_returns_an_explicit_missing_input_error() {
    let options = ReviewSourceOptions {
        stdin: true,
        ..ReviewSourceOptions::default()
    };

    let actual =
        resolve_offline_review_source("tdiff", None, &options, None, &std::env::temp_dir());

    assert!(
        matches!(actual, Err(ReviewCapturedError::MissingStdin)),
        "stdin selected without supplied text must return an explicit missing-input error"
    );
}
