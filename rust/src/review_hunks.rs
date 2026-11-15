use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use soda_ui_contract::{RowKind, TextFile};

fn hex_digest(bytes: impl IntoIterator<Item = u8>) -> String {
    bytes
        .into_iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn tuple_digest(fields: &[&str]) -> String {
    let mut digest = Sha256::new();
    for field in fields {
        digest.update(field.len().to_string().as_bytes());
        digest.update(b":");
        digest.update(field.as_bytes());
    }
    hex_digest(digest.finalize())
}

fn source_line(output: &mut String, marker: char, text: &str) {
    output.push(marker);
    output.push_str(text);
    if !text.ends_with('\n') {
        output.push_str("\n\\ No newline at end of file\n");
    }
}

pub(crate) fn diff_digest(file: &TextFile) -> String {
    let old_count = file.old.text().split_inclusive('\n').count();
    let new_count = file.new.text().split_inclusive('\n').count();
    let mut diff = format!(
        "@@ -{},{old_count} +{},{new_count} @@\n",
        usize::from(old_count != 0),
        usize::from(new_count != 0)
    );
    for row in &file.rows {
        match row.kind {
            RowKind::Context | RowKind::Insert => {
                let Some(span) = row.new else {
                    diff.push_str("! invalid projected row: missing new source span\n");
                    continue;
                };
                let Some(text) = file.new.text().get(span.start.0..span.end.0) else {
                    diff.push_str("! invalid projected row: out-of-range new source span\n");
                    continue;
                };
                source_line(
                    &mut diff,
                    if row.kind == RowKind::Context {
                        ' '
                    } else {
                        '+'
                    },
                    text,
                );
            }
            RowKind::Delete => {
                let Some(span) = row.old else {
                    diff.push_str("! invalid projected row: missing old source span\n");
                    continue;
                };
                let Some(text) = file.old.text().get(span.start.0..span.end.0) else {
                    diff.push_str("! invalid projected row: out-of-range old source span\n");
                    continue;
                };
                source_line(&mut diff, '-', text);
            }
        }
    }
    hex_digest(Sha256::digest(diff.as_bytes()))
}

pub(crate) fn inventory(file: &TextFile, source: &str, cl: &str, diff_digest: &str) -> Vec<Value> {
    let mut hunks = Vec::new();
    let mut old_line = 0;
    let mut new_line = 0;
    let mut index = 0;
    while index < file.rows.len() {
        let row = file.rows[index];
        if row.kind == RowKind::Context {
            old_line += usize::from(row.old.is_some());
            new_line += usize::from(row.new.is_some());
            index += 1;
            continue;
        }
        let old_before = old_line;
        let new_before = new_line;
        let mut payload = String::new();
        while let Some(row) = file
            .rows
            .get(index)
            .filter(|row| row.kind != RowKind::Context)
        {
            if let Some(span) = row.old {
                source_line(
                    &mut payload,
                    '-',
                    &file.old.text()[span.start.0..span.end.0],
                );
                old_line += 1;
            }
            if let Some(span) = row.new {
                source_line(
                    &mut payload,
                    '+',
                    &file.new.text()[span.start.0..span.end.0],
                );
                new_line += 1;
            }
            index += 1;
        }
        let old_count = old_line - old_before;
        let new_count = new_line - new_before;
        let old_start = old_before + usize::from(old_count != 0);
        let new_start = new_before + usize::from(new_count != 0);
        let ordinal = hunks.len() + 1;
        let payload_digest = hex_digest(Sha256::digest(payload.as_bytes()));
        let digest = tuple_digest(&[
            "sd-review-hunk/v1",
            source,
            &file.path,
            cl,
            diff_digest,
            &ordinal.to_string(),
            &old_start.to_string(),
            &old_count.to_string(),
            &new_start.to_string(),
            &new_count.to_string(),
            &payload_digest,
        ]);
        hunks.push(json!({
            "id": format!("sdh1:{digest}"), "ordinal": ordinal,
            "oldStart": old_start, "oldCount": old_count,
            "newStart": new_start, "newCount": new_count,
        }));
    }
    hunks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;

    #[test]
    fn canonical_tuple_preserves_crlf_and_final_newline_markers() {
        let file = crate::review_display::project_text_file(&json!({
            "kind": "file", "path": "p.txt", "cl": "default",
            "oldContent": "A\r\nB", "newContent": "A\r\nC\n",
        }))
        .required("exact source projection");
        let digest = diff_digest(&file);
        assert_eq!(
            digest,
            "149bcb8cfdc61e347ccbb77d1508a3cf690e9c90ba4449b128147331c125a98d"
        );
        let hunks = inventory(&file, "workingSet", "default", &digest);
        assert_eq!(
            hunks,
            vec![json!({
                "id": "sdh1:82825fdfcd3950db1d77f0b708328b3e1432c2c33c2d8d94c6ddb70ebc32722d",
                "ordinal": 1, "oldStart": 2, "oldCount": 1, "newStart": 2, "newCount": 1,
            })]
        );
    }
}
