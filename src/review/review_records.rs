use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Map, Value};

pub type VdiffRecord = Map<String, Value>;
pub type NormalizedVdiffRecord = VdiffRecord;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VdiffRecordKind {
    Meta,
    File,
    Chunk,
    Merge,
    MergeChunk,
}

pub fn classify_vdiff_record(record: &Value) -> Option<VdiffRecordKind> {
    let kind = record
        .as_object()
        .and_then(|record| record.get("kind"))
        .and_then(Value::as_str)?;
    match kind {
        "meta" => Some(VdiffRecordKind::Meta),
        "file" => Some(VdiffRecordKind::File),
        "chunk" => Some(VdiffRecordKind::Chunk),
        "merge" => Some(VdiffRecordKind::Merge),
        "mergeChunk" => Some(VdiffRecordKind::MergeChunk),
        _ => None,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiffBundleStore {
    pub entries: BTreeMap<String, DiffBundleStoreEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiffBundleStoreEntry {
    pub kind: String,
    pub content: String,
    pub path: String,
    pub encoding: String,
    pub sha256: String,
    pub size: Value,
}

pub fn normalize_vdiff_records(
    records: &[Value],
    bundle_store: Option<&DiffBundleStore>,
) -> Vec<Value> {
    records
        .iter()
        .map(|record| {
            let resolved = resolve_content_references(record, bundle_store);
            match resolved {
                Value::Object(record)
                    if record.get("kind") == Some(&Value::String("file".to_owned())) =>
                {
                    match serde_json::from_value::<VdiffFileProjection>(Value::Object(
                        record.clone(),
                    )) {
                        Ok(projection) => Value::Object(expand_file_record(VdiffFileRecord {
                            fields: record,
                            projection,
                        })),
                        Err(_) => Value::Object(record),
                    }
                }
                _ => resolved,
            }
        })
        .collect()
}

fn resolve_content_references(value: &Value, bundle_store: Option<&DiffBundleStore>) -> Value {
    match value {
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| resolve_content_references(value, bundle_store))
                .collect(),
        ),
        Value::Object(record) => {
            if record.get("kind") == Some(&Value::String("bundleRef".to_owned())) {
                if let (Some(store), Some(reference)) =
                    (bundle_store, record.get("ref").and_then(Value::as_str))
                {
                    if let Some(entry) = store.entries.get(reference) {
                        let mut resolved = bundle_entry_value(entry);
                        if let Some(path) = record.get("path").and_then(Value::as_str) {
                            resolved.insert("path".to_owned(), Value::String(path.to_owned()));
                        }
                        return Value::Object(resolved);
                    }
                }
            }

            let nested_store = record.get("bundleStore").and_then(parse_bundle_store);
            let active_store = nested_store.as_ref().or(bundle_store);
            let mut resolved = Map::new();
            for (key, child) in record {
                if key != "bundleStore" {
                    resolved.insert(key.clone(), resolve_content_references(child, active_store));
                }
            }
            Value::Object(resolved)
        }
        _ => value.clone(),
    }
}

fn parse_bundle_store(value: &Value) -> Option<DiffBundleStore> {
    let entries = value.as_object()?.get("entries")?.as_object()?;
    let mut parsed = BTreeMap::new();
    for (reference, entry) in entries {
        let entry = match entry.as_object() {
            Some(entry) => entry,
            None => continue,
        };
        let kind = match entry.get("kind").and_then(Value::as_str) {
            Some("inline") | Some("opaque") => entry.get("kind")?.as_str()?.to_owned(),
            _ => continue,
        };
        let encoding = match entry.get("encoding").and_then(Value::as_str) {
            Some("utf8") | Some("base64") => entry.get("encoding")?.as_str()?.to_owned(),
            _ => continue,
        };
        let (Some(content), Some(path), Some(sha256), Some(size)) = (
            entry.get("content").and_then(Value::as_str),
            entry.get("path").and_then(Value::as_str),
            entry.get("sha256").and_then(Value::as_str),
            entry.get("size").filter(|value| value.is_number()),
        ) else {
            continue;
        };
        parsed.insert(
            reference.clone(),
            DiffBundleStoreEntry {
                kind,
                content: content.to_owned(),
                path: path.to_owned(),
                encoding,
                sha256: sha256.to_owned(),
                size: size.clone(),
            },
        );
    }
    Some(DiffBundleStore { entries: parsed })
}

fn bundle_entry_value(entry: &DiffBundleStoreEntry) -> Map<String, Value> {
    Map::from_iter([
        ("kind".to_owned(), Value::String(entry.kind.clone())),
        ("content".to_owned(), Value::String(entry.content.clone())),
        ("path".to_owned(), Value::String(entry.path.clone())),
        ("encoding".to_owned(), Value::String(entry.encoding.clone())),
        ("sha256".to_owned(), Value::String(entry.sha256.clone())),
        ("size".to_owned(), entry.size.clone()),
    ])
}

#[derive(Deserialize)]
struct VdiffFileProjection {
    diff: Option<Value>,
    #[serde(rename = "oldContent")]
    old_content: Option<Value>,
    #[serde(rename = "newContent")]
    new_content: Option<Value>,
}

struct VdiffFileRecord {
    fields: Map<String, Value>,
    projection: VdiffFileProjection,
}

fn expand_file_record(mut record: VdiffFileRecord) -> Map<String, Value> {
    let diff = record.projection.diff.as_ref().and_then(Value::as_str);
    let new_content = record
        .projection
        .new_content
        .as_ref()
        .and_then(Value::as_str);
    if let (Some(diff), Some(new_content)) = (diff, new_content) {
        if !diff.is_empty() {
            record.fields.insert(
                "diff".to_owned(),
                Value::String(inflate_unified_diff_to_full_context(diff, new_content)),
            );
            return record.fields;
        }
    }

    if let (Some(old_content), Some(new_content)) = (
        record
            .projection
            .old_content
            .as_ref()
            .and_then(Value::as_str),
        new_content,
    ) {
        record.fields.insert(
            "diff".to_owned(),
            Value::String(full_context_unified_diff(old_content, new_content)),
        );
    }
    record.fields
}

fn split_content_lines(text: &str) -> Vec<String> {
    let mut lines = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect::<Vec<_>>();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

fn parse_unified_hunk_header(raw: &str) -> Option<(usize, usize, usize, usize)> {
    let mut parts = raw.strip_prefix("@@ ")?.split_whitespace();
    let old = parse_unified_range(parts.next()?, '-')?;
    let new = parse_unified_range(parts.next()?, '+')?;
    Some((old.0, old.1, new.0, new.1))
}

fn parse_unified_range(raw: &str, marker: char) -> Option<(usize, usize)> {
    let raw = raw.strip_prefix(marker)?;
    let (start, count) = raw.split_once(',').unwrap_or((raw, "1"));
    Some((start.parse().ok()?, count.parse().ok()?))
}

fn inflate_unified_diff_to_full_context(diff: &str, new_text: &str) -> String {
    let new_lines = split_content_lines(new_text);
    let mut body = Vec::new();
    let mut new_content_index = 0usize;
    let mut old_line = 1usize;
    let mut new_line = 1usize;
    let mut added = 0isize;
    let mut deleted = 0isize;
    let mut saw_hunk = false;
    for raw in diff
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
    {
        if let Some((old_start, old_count, new_start, new_count)) = parse_unified_hunk_header(raw) {
            let old_gap = old_start as isize - old_line as isize;
            let new_gap = new_start as isize - new_line as isize;
            if old_gap < 0 || new_gap < 0 || old_gap != new_gap {
                return diff.to_owned();
            }
            while new_content_index < new_start.saturating_sub(1)
                && new_content_index < new_lines.len()
            {
                body.push(format!(" {}", new_lines[new_content_index]));
                new_content_index += 1;
            }
            saw_hunk = true;
            old_line = old_start + old_count;
            new_line = new_start + new_count;
            new_content_index = new_start.saturating_add(new_count).saturating_sub(1);
            continue;
        }
        if !saw_hunk || raw.starts_with('\\') {
            continue;
        }
        match raw.as_bytes().first().copied() {
            Some(b'+') => {
                body.push(raw.to_owned());
                added += 1;
            }
            Some(b'-') => {
                body.push(raw.to_owned());
                deleted += 1;
            }
            Some(b' ') => body.push(raw.to_owned()),
            _ => {}
        }
    }
    if !saw_hunk {
        return diff.to_owned();
    }
    while new_content_index < new_lines.len() {
        body.push(format!(" {}", new_lines[new_content_index]));
        new_content_index += 1;
    }
    let old_len = (new_lines.len() as isize - added + deleted).max(1);
    let new_len = (new_lines.len() as isize).max(1);
    format!("@@ -1,{old_len} +1,{new_len} @@\n{}", body.join("\n"))
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum DiffOp {
    Common,
    Delete,
    Insert,
}

pub(crate) fn full_context_unified_diff(old_text: &str, new_text: &str) -> String {
    let old_lines = split_content_lines(old_text);
    let new_lines = split_content_lines(new_text);
    if old_lines.is_empty() && new_lines.is_empty() {
        return String::new();
    }
    let mut output = vec![format!(
        "@@ -1,{} +1,{} @@",
        old_lines.len(),
        new_lines.len()
    )];
    let mut old_index = 0;
    let mut new_index = 0;
    for operation in diff_operations(&old_lines, &new_lines) {
        match operation {
            DiffOp::Common => {
                output.push(format!(" {}", new_lines[new_index]));
                old_index += 1;
                new_index += 1;
            }
            DiffOp::Delete => {
                output.push(format!("-{}", old_lines[old_index]));
                old_index += 1;
            }
            DiffOp::Insert => {
                output.push(format!("+{}", new_lines[new_index]));
                new_index += 1;
            }
        }
    }
    output.join("\n")
}

const MAX_EDIT_DISTANCE: usize = 4096;

#[derive(Clone, Copy)]
struct Snake {
    a_start: usize,
    b_start: usize,
    a_end: usize,
    b_end: usize,
}

struct MiddleSnakeInput<'a> {
    old: &'a [String],
    new: &'a [String],
    a_lo: usize,
    a_hi: usize,
    b_lo: usize,
    b_hi: usize,
    forward: &'a mut [isize],
    backward: &'a mut [isize],
    offset: usize,
}

enum DiffWorkItem {
    Split {
        a_lo: usize,
        a_hi: usize,
        b_lo: usize,
        b_hi: usize,
    },
    Run {
        operation: DiffOp,
        count: usize,
    },
}

fn frontier_index(offset: usize, diagonal: isize) -> usize {
    (offset as isize + diagonal) as usize
}

fn middle_snake(input: MiddleSnakeInput<'_>) -> Snake {
    let MiddleSnakeInput {
        old,
        new,
        a_lo,
        a_hi,
        b_lo,
        b_hi,
        forward,
        backward,
        offset,
    } = input;
    let n = a_hi - a_lo;
    let m = b_hi - b_lo;
    let delta = n as isize - m as isize;
    let odd = delta & 1 != 0;
    let d_max = ((n + m).div_ceil(2)).min(MAX_EDIT_DISTANCE);

    let mut best_a = -1isize;
    let mut best_b = -1isize;
    let mut best_reach = -1isize;
    let lo = offset - d_max - 1;
    let hi = offset + d_max + 1;
    forward[lo..=hi].fill(0);
    backward[lo..=hi].fill(0);

    for d in 0..=d_max {
        let d = d as isize;
        for k in (-d..=d).step_by(2) {
            let mut x = if k == -d
                || (k != d
                    && forward[frontier_index(offset, k - 1)]
                        < forward[frontier_index(offset, k + 1)])
            {
                forward[frontier_index(offset, k + 1)]
            } else {
                forward[frontier_index(offset, k - 1)] + 1
            };
            let mut y = x - k;
            let snake_a = x;
            let snake_b = y;
            while x < n as isize
                && y < m as isize
                && old[a_lo + x as usize] == new[b_lo + y as usize]
            {
                x += 1;
                y += 1;
            }
            forward[frontier_index(offset, k)] = x;
            if x <= n as isize
                && y >= 0
                && y <= m as isize
                && x + y > best_reach
                && (x > 0 || y > 0)
                && (x < n as isize || y < m as isize)
            {
                best_reach = x + y;
                best_a = x;
                best_b = y;
            }
            let back = delta - k;
            if odd
                && back >= -(d - 1)
                && back < d
                && x + backward[frontier_index(offset, back)] >= n as isize
            {
                return Snake {
                    a_start: a_lo + snake_a as usize,
                    b_start: b_lo + snake_b as usize,
                    a_end: a_lo + x as usize,
                    b_end: b_lo + y as usize,
                };
            }
        }

        for k in (-d..=d).step_by(2) {
            let mut x = if k == -d
                || (k != d
                    && backward[frontier_index(offset, k - 1)]
                        < backward[frontier_index(offset, k + 1)])
            {
                backward[frontier_index(offset, k + 1)]
            } else {
                backward[frontier_index(offset, k - 1)] + 1
            };
            let mut y = x - k;
            let snake_a = x;
            let snake_b = y;
            while x < n as isize
                && y < m as isize
                && old[a_hi - 1 - x as usize] == new[b_hi - 1 - y as usize]
            {
                x += 1;
                y += 1;
            }
            backward[frontier_index(offset, k)] = x;
            let forward_diagonal = delta - k;
            if !odd
                && forward_diagonal >= -d
                && forward_diagonal <= d
                && x + forward[frontier_index(offset, forward_diagonal)] >= n as isize
            {
                return Snake {
                    a_start: a_lo + (n as isize - x) as usize,
                    b_start: b_lo + (m as isize - y) as usize,
                    a_end: a_lo + (n as isize - snake_a) as usize,
                    b_end: b_lo + (m as isize - snake_b) as usize,
                };
            }
        }
    }

    let split_a = if best_reach >= 0 {
        best_a
    } else {
        (1.min(n)) as isize
    };
    let split_b = if best_reach >= 0 { best_b } else { 0 };
    Snake {
        a_start: a_lo + split_a as usize,
        b_start: b_lo + split_b as usize,
        a_end: a_lo + split_a as usize,
        b_end: b_lo + split_b as usize,
    }
}

fn diff_minimal(old: &[String], new: &[String]) -> Vec<DiffOp> {
    let mut operations = Vec::new();
    if old.is_empty() && new.is_empty() {
        return operations;
    }

    let span = old.len() + new.len();
    let offset = span + 1;
    let mut forward = vec![0isize; (2 * span) + 3];
    let mut backward = vec![0isize; (2 * span) + 3];
    let mut stack = vec![DiffWorkItem::Split {
        a_lo: 0,
        a_hi: old.len(),
        b_lo: 0,
        b_hi: new.len(),
    }];

    while let Some(item) = stack.pop() {
        match item {
            DiffWorkItem::Run { operation, count } => {
                operations.extend(std::iter::repeat_n(operation, count));
            }
            DiffWorkItem::Split {
                mut a_lo,
                mut a_hi,
                mut b_lo,
                mut b_hi,
            } => {
                let mut prefix = 0;
                while a_lo < a_hi && b_lo < b_hi && old[a_lo] == new[b_lo] {
                    prefix += 1;
                    a_lo += 1;
                    b_lo += 1;
                }
                let mut suffix = 0;
                while a_hi > a_lo && b_hi > b_lo && old[a_hi - 1] == new[b_hi - 1] {
                    suffix += 1;
                    a_hi -= 1;
                    b_hi -= 1;
                }
                operations.extend(std::iter::repeat_n(DiffOp::Common, prefix));
                if suffix > 0 {
                    stack.push(DiffWorkItem::Run {
                        operation: DiffOp::Common,
                        count: suffix,
                    });
                }
                if a_lo == a_hi {
                    if b_hi > b_lo {
                        stack.push(DiffWorkItem::Run {
                            operation: DiffOp::Insert,
                            count: b_hi - b_lo,
                        });
                    }
                    continue;
                }
                if b_lo == b_hi {
                    stack.push(DiffWorkItem::Run {
                        operation: DiffOp::Delete,
                        count: a_hi - a_lo,
                    });
                    continue;
                }

                let snake = middle_snake(MiddleSnakeInput {
                    old,
                    new,
                    a_lo,
                    a_hi,
                    b_lo,
                    b_hi,
                    forward: &mut forward,
                    backward: &mut backward,
                    offset,
                });
                stack.push(DiffWorkItem::Split {
                    a_lo: snake.a_end,
                    a_hi,
                    b_lo: snake.b_end,
                    b_hi,
                });
                if snake.a_end > snake.a_start {
                    stack.push(DiffWorkItem::Run {
                        operation: DiffOp::Common,
                        count: snake.a_end - snake.a_start,
                    });
                }
                stack.push(DiffWorkItem::Split {
                    a_lo,
                    a_hi: snake.a_start,
                    b_lo,
                    b_hi: snake.b_start,
                });
            }
        }
    }
    operations
}

pub(crate) fn diff_operations(old: &[String], new: &[String]) -> Vec<DiffOp> {
    let mut operations = Vec::new();
    let old_len = old.len();
    let new_len = new.len();
    let mut head = 0;
    while head < old_len && head < new_len && old[head] == new[head] {
        head += 1;
    }
    let mut tail = 0;
    while tail < old_len - head
        && tail < new_len - head
        && old[old_len - 1 - tail] == new[new_len - 1 - tail]
    {
        tail += 1;
    }
    operations.extend(std::iter::repeat_n(DiffOp::Common, head));

    let old_middle = &old[head..old_len - tail];
    let new_middle = &new[head..new_len - tail];
    let old_tokens: BTreeSet<String> = old_middle.iter().cloned().collect();
    let new_tokens: BTreeSet<String> = new_middle.iter().cloned().collect();
    let old_keep: Vec<String> = old_middle
        .iter()
        .filter(|token| new_tokens.contains(*token))
        .cloned()
        .collect();
    let new_keep: Vec<String> = new_middle
        .iter()
        .filter(|token| old_tokens.contains(*token))
        .cloned()
        .collect();

    let mut old_index = 0;
    let mut new_index = 0;
    for operation in diff_minimal(&old_keep, &new_keep) {
        if operation != DiffOp::Insert {
            while old_index < old_middle.len() && !new_tokens.contains(&old_middle[old_index]) {
                operations.push(DiffOp::Delete);
                old_index += 1;
            }
        }
        if operation != DiffOp::Delete {
            while new_index < new_middle.len() && !old_tokens.contains(&new_middle[new_index]) {
                operations.push(DiffOp::Insert);
                new_index += 1;
            }
        }
        operations.push(operation);
        if operation != DiffOp::Insert {
            old_index += 1;
        }
        if operation != DiffOp::Delete {
            new_index += 1;
        }
    }
    while old_index < old_middle.len() {
        operations.push(DiffOp::Delete);
        old_index += 1;
    }
    while new_index < new_middle.len() {
        operations.push(DiffOp::Insert);
        new_index += 1;
    }
    operations.extend(std::iter::repeat_n(DiffOp::Common, tail));
    operations
}

#[cfg(test)]
mod tests {
    use super::{classify_vdiff_record, normalize_vdiff_records, VdiffRecordKind};
    use crate::test_support::Required;
    use serde_json::{json, Value};

    #[test]
    fn classifies_all_five_record_kinds() {
        let cases = [
            ("meta", VdiffRecordKind::Meta),
            ("file", VdiffRecordKind::File),
            ("chunk", VdiffRecordKind::Chunk),
            ("merge", VdiffRecordKind::Merge),
            ("mergeChunk", VdiffRecordKind::MergeChunk),
        ];

        for (kind, expected) in cases {
            assert_eq!(
                classify_vdiff_record(&json!({ "kind": kind })),
                Some(expected)
            );
        }
        assert_eq!(classify_vdiff_record(&Value::Null), None);
        assert_eq!(classify_vdiff_record(&json!({ "kind": "unknown" })), None);
    }

    #[test]
    fn normalizes_shared_diff_fixture_without_changing_record_shape() {
        let capture: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shared-core/diff-one.capture.json"
        )))
        .required("shared diff capture must be valid JSON");
        let records = capture
            .get("data")
            .and_then(Value::as_array)
            .required("shared diff capture must contain data");

        let normalized = normalize_vdiff_records(records, None);
        assert_eq!(normalized[0], records[0]);
        assert_eq!(
            normalized[1]
                .get("diff")
                .and_then(Value::as_str)
                .expect("fixture file must contain a diff"),
            "@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three"
        );
        assert!(!normalized[1]
            .get("diff")
            .and_then(Value::as_str)
            .expect("fixture file must contain a diff")
            .ends_with('\n'));
        assert_eq!(normalized[2], records[2]);
    }

    #[test]
    fn normalizes_all_kinds_and_preserves_unknown_fields() {
        let records = vec![
            json!({ "kind": "meta", "head": "head", "extra": { "owner": "review" } }),
            json!({ "kind": "file", "path": "a.txt", "extra": true }),
            json!({ "kind": "chunk", "path": "a.txt", "index": 0, "extra": 1 }),
            json!({ "kind": "merge", "path": "a.txt", "extra": ["merge"] }),
            json!({ "kind": "mergeChunk", "path": "a.txt", "extra": null }),
            json!({
                "kind": "file",
                "oldContent": "one\ntwo\nthree\n",
                "newContent": "one\nTWO\nthree\n",
                "diff": "@@ -2,1 +2,1 @@\n-two\n+TWO",
                "extra": { "kept": true }
            }),
        ];

        let normalized = normalize_vdiff_records(&records, None);

        assert_eq!(
            normalized[0].get("extra"),
            Some(&json!({ "owner": "review" }))
        );
        assert_eq!(normalized[1..5], records[1..5]);
        assert_eq!(
            normalized[5],
            json!({
                "kind": "file",
                "oldContent": "one\ntwo\nthree\n",
                "newContent": "one\nTWO\nthree\n",
                "diff": "@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three",
                "extra": { "kept": true }
            })
        );
    }

    #[test]
    fn uses_old_and_new_content_when_diff_is_missing() {
        let records = vec![json!({
            "kind": "file",
            "oldContent": "one\ntwo\nthree\n",
            "newContent": "one\nTWO\nthree\n",
            "extra": { "kept": true }
        })];

        let normalized = normalize_vdiff_records(&records, None);

        assert_eq!(
            normalized[0],
            json!({
                "kind": "file",
                "oldContent": "one\ntwo\nthree\n",
                "newContent": "one\nTWO\nthree\n",
                "diff": "@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three",
                "extra": { "kept": true }
            })
        );
    }

    #[test]
    fn resolves_nested_bundle_store_references_and_preserves_unknown_fields() {
        let records = vec![json!({
            "kind": "file",
            "oldContent": "one\ntwo\nthree\n",
            "newContent": "one\nTWO\nthree\n",
            "orig": {
                "kind": "bundleRef",
                "ref": "content:old",
                "path": "//depot/a.txt"
            },
            "changed": {
                "kind": "bundleRef",
                "ref": "content:new",
                "path": "//depot/a.txt"
            },
            "extra": { "owner": "review" },
            "bundleStore": {
                "entries": {
                    "content:old": {
                        "kind": "inline",
                        "content": "one\ntwo\nthree\n",
                        "path": "old.txt",
                        "encoding": "utf8",
                        "sha256": "old-hash",
                        "size": 14
                    },
                    "content:new": {
                        "kind": "inline",
                        "content": "one\nTWO\nthree\n",
                        "path": "new.txt",
                        "encoding": "utf8",
                        "sha256": "new-hash",
                        "size": 14
                    }
                }
            }
        })];

        let normalized = normalize_vdiff_records(&records, None);
        let file = normalized[0]
            .as_object()
            .required("normalized file must be an object");

        assert_eq!(file.get("extra"), Some(&json!({ "owner": "review" })));
        assert_eq!(
            file.get("orig"),
            Some(&json!({
                "kind": "inline",
                "content": "one\ntwo\nthree\n",
                "path": "//depot/a.txt",
                "encoding": "utf8",
                "sha256": "old-hash",
                "size": 14
            }))
        );
        assert_eq!(
            file.get("changed"),
            Some(&json!({
                "kind": "inline",
                "content": "one\nTWO\nthree\n",
                "path": "//depot/a.txt",
                "encoding": "utf8",
                "sha256": "new-hash",
                "size": 14
            }))
        );
        assert!(file.get("bundleStore").is_none());
    }
}
