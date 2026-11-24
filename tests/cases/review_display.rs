use serde_json::{json, Value};
use soda_rs::review_display::{project_text_file, DisplayError};
use soda_ui_contract::{DisplayRow, RowKind, SourceLine, Utf8Offset};

fn line(number: usize, start: usize, end: usize) -> Option<SourceLine> {
    Some(SourceLine {
        number,
        start: Utf8Offset(start),
        end: Utf8Offset(end),
    })
}

#[test]
fn captured_reference_projects_exact_old_and_new_source_ranges() {
    let capture: Value = serde_json::from_str(include_str!(
        "../fixtures/shared-core/diff-one.capture.json"
    ))
    .expect("independent captured reference parses");
    let display = project_text_file(&capture["data"][1]).expect("full captured text");
    assert_eq!(
        display.rows,
        vec![
            DisplayRow {
                kind: RowKind::Context,
                old: line(1, 0, 4),
                new: line(1, 0, 4)
            },
            DisplayRow {
                kind: RowKind::Delete,
                old: line(2, 4, 8),
                new: None
            },
            DisplayRow {
                kind: RowKind::Insert,
                old: None,
                new: line(2, 4, 8)
            },
            DisplayRow {
                kind: RowKind::Context,
                old: line(3, 8, 14),
                new: line(3, 8, 14)
            },
        ]
    );
    assert_eq!(display.path, "a.txt");
    assert_eq!(display.old.text(), "one\ntwo\nthree\n");
    assert_eq!(display.new.text(), "one\nTWO\nthree\n");
}

#[test]
fn inline_text_keeps_unicode_nul_crlf_and_final_newline_changes() {
    let old = "a\0\t\u{1f600}\r\n";
    let new = "a\0\t\u{1f600}";
    let display = project_text_file(&json!({
        "kind":"file", "path":"unicode.txt",
        "orig":{"kind":"inline", "encoding":"utf8", "content":old},
        "changed":{"kind":"inline", "encoding":"utf8", "content":new}
    }))
    .expect("inline source text");
    assert_eq!(
        display.rows,
        vec![
            DisplayRow {
                kind: RowKind::Delete,
                old: line(1, 0, 9),
                new: None
            },
            DisplayRow {
                kind: RowKind::Insert,
                old: None,
                new: line(1, 0, 7)
            },
        ]
    );
    assert_eq!(display.old.text(), old);
    assert_eq!(display.new.text(), new);
}

#[test]
fn empty_text_projects_a_complete_empty_file() {
    let display = project_text_file(&json!({
        "kind":"file", "path":"empty.txt", "oldContent":"", "newContent":""
    }))
    .expect("empty source text");
    assert_eq!(display.rows, Vec::new());
    assert_eq!(display.old.text(), "");
    assert_eq!(display.new.text(), "");
}

#[test]
fn line_ending_conversion_keeps_real_review_edits_local() {
    let old = "## Review control plane\n\nHuman review surfaces stay on their launchers:\n\nAgents must not launch those UIs just to inspect a review.\n";
    let new = "## Review control plane\r\n\r\nHuman review UIs stay on their launchers:\r\n\r\nAgents must not launch those UIs just to inspect a review.\r\n";
    for (old, new) in [(old, new), (new, old)] {
        let display = project_text_file(&json!({
            "kind": "file", "path": "SKILL.md", "oldContent": old, "newContent": new
        }))
        .unwrap();
        assert_eq!(
            display.rows.iter().map(|row| row.kind).collect::<Vec<_>>(),
            [
                RowKind::Context,
                RowKind::Context,
                RowKind::Delete,
                RowKind::Insert,
                RowKind::Context,
                RowKind::Context,
            ]
        );
        for row in &display.rows {
            if let Some(span) = row.old {
                assert_eq!(
                    &display.old.text()[span.start.0..span.end.0],
                    old.split_inclusive('\n').nth(span.number - 1).unwrap()
                );
            }
            if let Some(span) = row.new {
                assert_eq!(
                    &display.new.text()[span.start.0..span.end.0],
                    new.split_inclusive('\n').nth(span.number - 1).unwrap()
                );
            }
        }
    }
}

#[test]
fn unavailable_text_is_an_explicit_error_instead_of_an_empty_file() {
    assert_eq!(
        project_text_file(&json!({
            "kind":"file", "path":"binary.bin", "oldContent":"",
            "changed":{"kind":"inline", "encoding":"base64", "content":"AA=="}
        })),
        Err(DisplayError::MissingText {
            path: "binary.bin".to_owned(),
            side: "new"
        })
    );
}

#[test]
fn captured_unavailable_presentations_do_not_reconstruct_source() {
    use soda_rs::review_display::project_captured_file;
    let patch = "@@ -1 +1 @@\r\n-old e\u{0301}😀\r\n+new\tβeta\r\n";
    let display = project_captured_file(&json!({
        "kind":"file","path":"patch.txt","diff":patch
    }))
    .expect("captured patch-only state");
    assert_eq!(
        display.notice.as_deref(),
        Some("Captured patch only — patch.txt\nFull source text is unavailable. No source reconstruction or mutation.")
    );
    assert!(display.rows.is_empty());
    assert_eq!((display.old.text(), display.new.text()), ("", ""));
    let merge = project_captured_file(&json!({
        "kind":"merge","path":"merge.txt","unresolved":2
    }))
    .expect("read-only merge preview is not discarded");
    assert_eq!(
        merge.notice.as_deref(),
        Some(
            "Merge preview — merge.txt\nCaptured input is read-only. Merge resolution is unavailable in this viewer."
        )
    );
    assert!(merge.rows.is_empty());
    assert_eq!(
        project_captured_file(&json!({"kind":"meta"})),
        Err(DisplayError::InvalidFile)
    );
    assert_eq!(
        project_captured_file(&json!({"kind":"merge"})),
        Err(DisplayError::MissingPath)
    );
    let text = project_captured_file(
        &json!({"kind":"file","path":"text.txt","oldContent":"old\r\n","newContent":"new\r\n"}),
    )
    .expect("full-text source remains exact");
    assert_eq!(text.notice, None);
    assert_eq!((text.old.text(), text.new.text()), ("old\r\n", "new\r\n"));
}

#[test]
fn captured_added_file_projects_the_available_source_as_insert_rows() {
    use soda_rs::review_display::project_captured_file;

    let source = "# Native Windows vdiff\n";
    let display = project_captured_file(&json!({
        "kind": "file",
        "path": "docs/NATIVE-VDIFF.md",
        "action": "add",
        "type": "text",
        "oldContent": null,
        "newContent": source,
        "diff": format!("@@ -0,0 +1 @@\n+{source}")
    }))
    .expect("an added text file has an explicitly empty old side");

    assert_eq!(
        display.rows,
        vec![DisplayRow {
            kind: RowKind::Insert,
            old: None,
            new: line(1, 0, source.len()),
        }]
    );
    assert_eq!(display.new.text(), source);
    assert_eq!(display.old.text(), "");
}

#[test]
fn captured_deleted_file_projects_the_available_source_as_delete_rows() {
    use soda_rs::review_display::project_captured_file;

    let source = "# Native Windows vdiff\n";
    let display = project_captured_file(&json!({
        "kind": "file",
        "path": "docs/NATIVE-VDIFF.md",
        "action": "delete",
        "type": "text",
        "oldContent": source,
        "newContent": null,
        "diff": format!("@@ -1 +0,0 @@\n-{source}")
    }))
    .expect("a deleted text file has an explicitly empty new side");

    assert_eq!(
        display.rows,
        vec![DisplayRow {
            kind: RowKind::Delete,
            old: line(1, 0, source.len()),
            new: None,
        }]
    );
    assert_eq!(display.old.text(), source);
    assert_eq!(display.new.text(), "");
}

#[test]
fn added_documentation_projects_every_available_utf8_source_span() {
    let source = include_str!("../../docs/NATIVE-VDIFF.md");
    let display = project_text_file(&json!({
        "kind": "file", "path": "docs/NATIVE-VDIFF.md", "action": "add",
        "type": "text", "oldContent": null, "newContent": source
    }))
    .expect("complete documentation source is available");
    assert_eq!(display.new.text(), source);
    assert_eq!(display.rows.len(), source.split_inclusive('\n').count());
    let mut offset = 0;
    for (index, (row, text)) in display
        .rows
        .iter()
        .zip(source.split_inclusive('\n'))
        .enumerate()
    {
        assert_eq!(
            *row,
            DisplayRow {
                kind: RowKind::Insert,
                old: None,
                new: line(index + 1, offset, offset + text.len()),
            }
        );
        offset += text.len();
    }
    assert_eq!(offset, source.len());
}

#[test]
fn explicit_source_takes_precedence_over_an_absent_action_side() {
    for action in ["add", "delete"] {
        let display = project_text_file(&json!({
            "kind": "file", "path": "explicit.txt", "action": action, "type": "text",
            "oldContent": "old\r\n", "newContent": "new β\n"
        }))
        .expect("explicit source on both sides is preserved");
        assert_eq!(display.old.text(), "old\r\n");
        assert_eq!(display.new.text(), "new β\n");
        assert_eq!(display.rows[0].kind, RowKind::Delete);
        assert_eq!(display.rows[1].kind, RowKind::Insert);
    }
    let inline = project_text_file(&json!({
        "kind": "file", "path": "inline.txt", "action": "add", "type": "text",
        "oldContent": null, "orig": {"kind":"inline", "encoding":"utf8", "content":"old\n"},
        "newContent": "new\n"
    }))
    .expect("explicit inline source is not an absent side");
    assert_eq!(inline.old.text(), "old\n");
    assert_eq!(inline.rows[0].kind, RowKind::Delete);
}

#[test]
fn unavailable_populated_binary_and_nontext_sides_keep_strict_errors() {
    for (record, side) in [
        (
            json!({"action":"edit", "type":"text", "oldContent":null, "newContent":"new"}),
            "old",
        ),
        (
            json!({"action":"add", "type":"text", "oldContent":null, "newContent":null}),
            "new",
        ),
        (
            json!({"action":"delete", "type":"text", "oldContent":null, "newContent":null}),
            "old",
        ),
        (
            json!({"action":"add", "type":"binary", "oldContent":null, "newContent":"new"}),
            "old",
        ),
        (
            json!({"action":"add", "type":"text", "binary":true, "oldContent":null, "newContent":"new"}),
            "old",
        ),
        (
            json!({"action":"add", "type":"text", "oldContent":null, "orig":{"kind":"inline","encoding":"base64","content":"AA=="}, "newContent":"new"}),
            "old",
        ),
    ] {
        let mut record = record;
        record["kind"] = "file".into();
        record["path"] = "required.txt".into();
        assert_eq!(
            project_text_file(&record),
            Err(DisplayError::MissingText {
                path: "required.txt".to_owned(),
                side
            })
        );
    }
}

#[test]
fn captured_and_empty_added_or_deleted_files_preserve_explicit_status() {
    use soda_rs::review_display::project_captured_file;
    use soda_ui_contract::FileStatus;

    let empty_added = project_text_file(&json!({
        "kind": "file",
        "path": "empty_added.txt",
        "action": "add",
        "type": "text",
        "oldContent": null,
        "newContent": "",
    }))
    .expect("empty added file");
    assert_eq!(empty_added.notice, None);
    assert_eq!(empty_added.change_status(), FileStatus::Added);

    let empty_deleted = project_text_file(&json!({
        "kind": "file",
        "path": "empty_deleted.txt",
        "action": "delete",
        "type": "text",
        "oldContent": "",
        "newContent": null,
    }))
    .expect("empty deleted file");
    assert_eq!(empty_deleted.notice, None);
    assert_eq!(empty_deleted.change_status(), FileStatus::Deleted);

    let unselected_added = project_captured_file(&json!({
        "kind": "file",
        "path": "unselected_added.txt",
        "action": "add",
    }))
    .expect("unselected added stub");
    assert_eq!(unselected_added.change_status(), FileStatus::Added);

    let unselected_deleted = project_captured_file(&json!({
        "kind": "file",
        "path": "unselected_deleted.txt",
        "action": "delete",
    }))
    .expect("unselected deleted stub");
    assert_eq!(unselected_deleted.change_status(), FileStatus::Deleted);

    let binary_added = project_captured_file(&json!({
        "kind": "file",
        "path": "image.png",
        "action": "add",
        "binary": true,
        "oldContent": null,
        "newContent": null,
    }))
    .expect("binary added file");
    assert_eq!(binary_added.change_status(), FileStatus::Added);

    let binary_deleted = project_captured_file(&json!({
        "kind": "file",
        "path": "old.png",
        "action": "delete",
        "binary": true,
        "oldContent": null,
        "newContent": null,
    }))
    .expect("binary deleted file");
    assert_eq!(binary_deleted.change_status(), FileStatus::Deleted);
}
