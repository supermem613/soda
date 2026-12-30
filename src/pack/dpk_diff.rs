use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use serde_json::{json, Value};

use crate::dpk::{facet_present, read_archive_for_diff, DpkDiffArchive, DpkDiffRecord};
use crate::path_policy::resolve_filesystem_artifact_path;

#[cfg(test)]
use std::io::{Cursor, Write};
#[cfg(test)]
use zip::write::SimpleFileOptions;
#[cfg(test)]
use zip::ZipWriter;

#[derive(Debug)]
pub enum DpkDiffError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for DpkDiffError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

pub fn render(path: &Path, requested_root: &Path) -> Result<Value, DpkDiffError> {
    let (resolved_path, archive) = load_archive(path, requested_root)?;
    Ok(render_archive(&archive, &resolved_path))
}

pub fn render_with_full_text(path: &Path, requested_root: &Path) -> Result<Value, DpkDiffError> {
    let (resolved_path, archive) = load_archive(path, requested_root)?;
    let Value::Array(mut records) = render_archive(&archive, &resolved_path) else {
        return Err(DpkDiffError::Failed(
            "soda: DPK renderer returned no records.".to_owned(),
        ));
    };
    for (record, rendered) in archive.records.iter().zip(records.iter_mut().skip(1)) {
        if record.file_type != "text"
            || !matches!(record.action.as_str(), "edit" | "add" | "delete")
        {
            continue;
        }
        let stem = facet_stem(record);
        let old = if record.action == "add" {
            ""
        } else {
            full_text_facet(&archive, record, &stem)?
        };
        let new = if record.action == "delete" {
            ""
        } else {
            full_text_facet(&archive, record, &format!("{stem}_changed"))?
        };
        let fields = rendered.as_object_mut().ok_or_else(|| {
            DpkDiffError::Failed("soda: DPK renderer returned an invalid file record.".to_owned())
        })?;
        fields.insert("oldContent".to_owned(), Value::String(old.to_owned()));
        fields.insert("newContent".to_owned(), Value::String(new.to_owned()));
    }
    Ok(Value::Array(records))
}

fn full_text_facet<'a>(
    archive: &'a DpkDiffArchive,
    record: &DpkDiffRecord,
    name: &str,
) -> Result<&'a str, DpkDiffError> {
    let bytes = archive.entries.get(name).ok_or_else(|| {
        DpkDiffError::Invalid(format!(
            "soda: DPK full text for {} is unavailable: missing facet {name}.",
            record.depot_path
        ))
    })?;
    std::str::from_utf8(bytes).map_err(|error| {
        DpkDiffError::Invalid(format!(
            "soda: DPK text facet {name} for {} is not UTF-8: {error}.",
            record.depot_path
        ))
    })
}

fn load_archive(
    path: &Path,
    requested_root: &Path,
) -> Result<(std::path::PathBuf, DpkDiffArchive), DpkDiffError> {
    let resolved_path = resolve_filesystem_artifact_path(requested_root, path);
    let archive = read_archive_for_diff(&resolved_path).map_err(|error| {
        DpkDiffError::Invalid(format!(
            "invalid .dpk archive {}: {error}",
            resolved_path.display()
        ))
    })?;
    Ok((resolved_path, archive))
}

fn render_archive(archive: &DpkDiffArchive, archive_path: &Path) -> Value {
    let mut records = vec![json!({
        "kind": "meta",
        "source": "dpk",
        "readOnly": true,
        "archive": archive_path.to_string_lossy(),
        "version": archive.version,
        "description": archive.descriptions.join("\n"),
        "provenance": archive.provenance,
    })];

    for record in &archive.records {
        records.push(render_record(archive, record));
    }
    Value::Array(records)
}

fn render_record(archive: &DpkDiffArchive, record: &DpkDiffRecord) -> Value {
    let repo_rel = depot_to_repo_rel(&record.depot_path);
    let reconstructable = matches!(record.action.as_str(), "edit" | "add" | "delete")
        && matches!(record.file_type.as_str(), "text" | "binary");
    if !reconstructable {
        let opaque_data = serde_json::to_string(&json!({
            "seqno": record.seqno,
            "action": record.action,
            "type": record.file_type,
            "ocd": record.ocd,
            "depotSpec": record.depot_path,
            "baseRev": record.base_rev,
            "mappedSpec": record.mapped_path,
            "facetStem": facet_stem(record),
        }))
        .unwrap_or_else(|_| {
            "{\"serializationError\":\"opaque DPK metadata could not be serialized\"}".to_owned()
        });
        return json!({
            "kind": "opaque",
            "path": repo_rel,
            "opaqueType": "record",
            "opaqueData": opaque_data,
        });
    }

    let stem = facet_stem(record);
    let orig_name = stem.clone();
    let changed_name = format!("{stem}_changed");
    let diff_name = format!("{stem}_diff");
    let has_orig =
        facet_present(&record.ocd, 0).unwrap_or(archive.entry_names.contains(&orig_name));
    let has_changed =
        facet_present(&record.ocd, 1).unwrap_or(archive.entry_names.contains(&changed_name));
    let orig = if has_orig {
        archive.entries.get(&orig_name).cloned().unwrap_or_default()
    } else {
        Vec::new()
    };
    let changed = if has_changed {
        archive
            .entries
            .get(&changed_name)
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut fields = render_images(
        &repo_rel,
        &record.action,
        &record.file_type,
        &orig,
        &changed,
    );
    if !record.ocd.is_empty() {
        fields.insert("ocd".to_owned(), Value::String(record.ocd.clone()));
    }
    fields.insert(
        "depotSpec".to_owned(),
        Value::String(record.depot_path.clone()),
    );
    fields.insert("baseRev".to_owned(), json!(record.base_rev));
    fields.insert(
        "mappedSpec".to_owned(),
        Value::String(record.mapped_path.clone()),
    );
    let diff_present = archive.entry_names.contains(&diff_name);
    fields.insert(
        "passthrough".to_owned(),
        Value::String(
            [
                (orig_name, has_orig),
                (changed_name, has_changed),
                (diff_name, diff_present),
            ]
            .iter()
            .filter(|(_, present)| *present)
            .map(|(name, _)| {
                let label = if name.ends_with("_changed") {
                    "changed"
                } else if name.ends_with("_diff") {
                    "diff"
                } else {
                    "orig"
                };
                format!("{label}:{name}")
            })
            .collect::<Vec<_>>()
            .join(","),
        ),
    );
    Value::Object(fields)
}

pub(crate) fn render_payload_file(record: &crate::dpk::DpkRecord) -> Value {
    let old = record.orig.as_deref().unwrap_or_default();
    let new = record.changed.as_deref().unwrap_or_default();
    let mut fields = render_images(
        &record.mapped_path,
        record.action.as_str(),
        record.file_type.as_str(),
        old,
        new,
    );
    if record.file_type == crate::dpk::DpkFileType::Text {
        fields.insert("oldContent".into(), json!(String::from_utf8_lossy(old)));
        fields.insert("newContent".into(), json!(String::from_utf8_lossy(new)));
    }
    Value::Object(fields)
}

fn render_images(
    path: &str,
    action: &str,
    file_type: &str,
    orig: &[u8],
    changed: &[u8],
) -> serde_json::Map<String, Value> {
    let (diff_body, additions, deletions) = if file_type == "binary" {
        (String::new(), 0, 0)
    } else {
        let old = normalize_text(orig);
        let new = normalize_text(changed);
        let diff = format_hunks(&old, &new);
        let additions = diff.lines().filter(|line| line.starts_with('+')).count();
        let deletions = diff.lines().filter(|line| line.starts_with('-')).count();
        (diff, additions, deletions)
    };
    let mut fields = serde_json::Map::new();
    fields.insert("kind".to_owned(), Value::String("file".to_owned()));
    fields.insert("path".to_owned(), json!(path));
    fields.insert("readOnly".to_owned(), Value::Bool(true));
    fields.insert("action".to_owned(), json!(action));
    fields.insert("oldPath".to_owned(), json!(path));
    fields.insert("newPath".to_owned(), json!(path));
    fields.insert("format".to_owned(), json!(file_type));
    fields.insert("additions".to_owned(), json!(additions));
    fields.insert("deletions".to_owned(), json!(deletions));
    fields.insert("diff".to_owned(), Value::String(diff_body));
    fields.insert("type".to_owned(), json!(file_type));
    fields
}

fn facet_stem(record: &DpkDiffRecord) -> String {
    let leaf = record.depot_path.rsplit('/').next().unwrap_or_default();
    format!("{:02}_{leaf}_v{}", record.seqno, record.base_rev)
}

fn depot_to_repo_rel(depot_path: &str) -> String {
    depot_path
        .strip_prefix("//depot/")
        .or_else(|| depot_path.strip_prefix("//"))
        .unwrap_or(depot_path)
        .to_owned()
}

fn normalize_text(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .replace("\r\n", "\n")
        .split_inclusive('\n')
        .map(ToOwned::to_owned)
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DiffKind {
    Equal,
    Delete,
    Add,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct DiffOp {
    kind: DiffKind,
    text: String,
}

// Match the TypeScript oracle's measured bound: 40,000 disjoint lines took 44s.
const MAX_EDIT_DISTANCE: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Snake {
    a_start: usize,
    b_start: usize,
    a_end: usize,
    b_end: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DiffWorkItem {
    Split {
        a_lo: usize,
        a_hi: usize,
        b_lo: usize,
        b_hi: usize,
    },
    Run {
        kind: DiffKind,
        count: usize,
    },
}

fn frontier_get(frontier: &[i32], offset: isize, diagonal: isize) -> i32 {
    frontier[(offset + diagonal) as usize]
}

fn frontier_set(frontier: &mut [i32], offset: isize, diagonal: isize, value: i32) {
    frontier[(offset + diagonal) as usize] = value;
}

struct DiffSearch<'a> {
    left: &'a [String],
    right: &'a [String],
    forward: &'a mut [i32],
    backward: &'a mut [i32],
    offset: isize,
}

impl DiffSearch<'_> {
    fn middle_snake(&mut self, a_lo: usize, a_hi: usize, b_lo: usize, b_hi: usize) -> Snake {
        let n = a_hi - a_lo;
        let m = b_hi - b_lo;
        let delta = n as isize - m as isize;
        let odd = delta & 1 != 0;
        let max_distance = ((n + m).div_ceil(2)).min(MAX_EDIT_DISTANCE);
        let band = max_distance as isize + 1;

        for diagonal in -band..=band {
            frontier_set(self.forward, self.offset, diagonal, 0);
            frontier_set(self.backward, self.offset, diagonal, 0);
        }

        let mut best_a = -1_i32;
        let mut best_b = -1_i32;
        let mut best_reach = -1_i32;
        for distance in 0..=max_distance {
            let distance = distance as isize;
            for diagonal in (-distance..=distance).step_by(2) {
                let x = if diagonal == -distance
                    || (diagonal != distance
                        && frontier_get(self.forward, self.offset, diagonal - 1)
                            < frontier_get(self.forward, self.offset, diagonal + 1))
                {
                    frontier_get(self.forward, self.offset, diagonal + 1)
                } else {
                    frontier_get(self.forward, self.offset, diagonal - 1) + 1
                };
                let mut x = x;
                let mut y = x - diagonal as i32;
                let snake_a = x;
                let snake_b = y;
                while x < n as i32
                    && y < m as i32
                    && self.left[a_lo + x as usize] == self.right[b_lo + y as usize]
                {
                    x += 1;
                    y += 1;
                }
                frontier_set(self.forward, self.offset, diagonal, x);
                if x <= n as i32
                    && y >= 0
                    && y <= m as i32
                    && x + y > best_reach
                    && (x > 0 || y > 0)
                    && (x < n as i32 || y < m as i32)
                {
                    best_reach = x + y;
                    best_a = x;
                    best_b = y;
                }
                let backward_diagonal = delta - diagonal;
                if odd
                    && backward_diagonal >= -(distance - 1)
                    && backward_diagonal < distance
                    && x + frontier_get(self.backward, self.offset, backward_diagonal) >= n as i32
                {
                    return Snake {
                        a_start: a_lo + snake_a as usize,
                        b_start: b_lo + snake_b as usize,
                        a_end: a_lo + x as usize,
                        b_end: b_lo + y as usize,
                    };
                }
            }

            for diagonal in (-distance..=distance).step_by(2) {
                let x = if diagonal == -distance
                    || (diagonal != distance
                        && frontier_get(self.backward, self.offset, diagonal - 1)
                            < frontier_get(self.backward, self.offset, diagonal + 1))
                {
                    frontier_get(self.backward, self.offset, diagonal + 1)
                } else {
                    frontier_get(self.backward, self.offset, diagonal - 1) + 1
                };
                let mut x = x;
                let mut y = x - diagonal as i32;
                let snake_a = x;
                let snake_b = y;
                while x < n as i32
                    && y < m as i32
                    && self.left[a_hi - 1 - x as usize] == self.right[b_hi - 1 - y as usize]
                {
                    x += 1;
                    y += 1;
                }
                frontier_set(self.backward, self.offset, diagonal, x);
                let forward_diagonal = delta - diagonal;
                if !odd
                    && forward_diagonal >= -distance
                    && forward_diagonal <= distance
                    && x + frontier_get(self.forward, self.offset, forward_diagonal) >= n as i32
                {
                    return Snake {
                        a_start: a_lo + (n as i32 - x) as usize,
                        b_start: b_lo + (m as i32 - y) as usize,
                        a_end: a_lo + (n as i32 - snake_a) as usize,
                        b_end: b_lo + (m as i32 - snake_b) as usize,
                    };
                }
            }
        }

        let (split_a, split_b) = if best_reach >= 0 {
            (best_a as usize, best_b as usize)
        } else {
            (n.min(1), 0)
        };
        Snake {
            a_start: a_lo + split_a,
            b_start: b_lo + split_b,
            a_end: a_lo + split_a,
            b_end: b_lo + split_b,
        }
    }
}

fn diff_minimal(left: &[String], right: &[String]) -> Vec<DiffKind> {
    let mut operations = Vec::new();
    if left.is_empty() && right.is_empty() {
        return operations;
    }

    let span = left.len() + right.len();
    let offset = span as isize + 1;
    let mut forward = vec![0_i32; 2 * span + 3];
    let mut backward = vec![0_i32; 2 * span + 3];
    let mut search = DiffSearch {
        left,
        right,
        forward: &mut forward,
        backward: &mut backward,
        offset,
    };
    let mut stack = vec![DiffWorkItem::Split {
        a_lo: 0,
        a_hi: left.len(),
        b_lo: 0,
        b_hi: right.len(),
    }];

    while let Some(item) = stack.pop() {
        match item {
            DiffWorkItem::Run { kind, count } => {
                operations.extend(std::iter::repeat_n(kind, count));
            }
            DiffWorkItem::Split {
                mut a_lo,
                mut a_hi,
                mut b_lo,
                mut b_hi,
            } => {
                let mut prefix = 0;
                while a_lo < a_hi && b_lo < b_hi && left[a_lo] == right[b_lo] {
                    prefix += 1;
                    a_lo += 1;
                    b_lo += 1;
                }
                let mut suffix = 0;
                while a_hi > a_lo && b_hi > b_lo && left[a_hi - 1] == right[b_hi - 1] {
                    suffix += 1;
                    a_hi -= 1;
                    b_hi -= 1;
                }
                operations.extend(std::iter::repeat_n(DiffKind::Equal, prefix));
                if suffix > 0 {
                    stack.push(DiffWorkItem::Run {
                        kind: DiffKind::Equal,
                        count: suffix,
                    });
                }
                if a_lo == a_hi {
                    if b_lo < b_hi {
                        stack.push(DiffWorkItem::Run {
                            kind: DiffKind::Add,
                            count: b_hi - b_lo,
                        });
                    }
                    continue;
                }
                if b_lo == b_hi {
                    stack.push(DiffWorkItem::Run {
                        kind: DiffKind::Delete,
                        count: a_hi - a_lo,
                    });
                    continue;
                }

                let snake = search.middle_snake(a_lo, a_hi, b_lo, b_hi);
                stack.push(DiffWorkItem::Split {
                    a_lo: snake.a_end,
                    a_hi,
                    b_lo: snake.b_end,
                    b_hi,
                });
                if snake.a_end > snake.a_start {
                    stack.push(DiffWorkItem::Run {
                        kind: DiffKind::Equal,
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

fn diff_script(left: &[String], right: &[String]) -> Vec<DiffOp> {
    let mut operations = Vec::new();
    let left_len = left.len();
    let right_len = right.len();
    let mut head = 0;
    while head < left_len && head < right_len && left[head] == right[head] {
        head += 1;
    }
    let mut tail = 0;
    while tail < left_len - head
        && tail < right_len - head
        && left[left_len - 1 - tail] == right[right_len - 1 - tail]
    {
        tail += 1;
    }
    for line in left.iter().take(head) {
        operations.push(DiffOp {
            kind: DiffKind::Equal,
            text: line.clone(),
        });
    }

    let left_middle = &left[head..left_len - tail];
    let right_middle = &right[head..right_len - tail];
    let left_values = left_middle
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let right_values = right_middle
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let left_kept = left_middle
        .iter()
        .filter(|line| right_values.contains(line.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    let right_kept = right_middle
        .iter()
        .filter(|line| left_values.contains(line.as_str()))
        .cloned()
        .collect::<Vec<_>>();

    let mut left_index = 0;
    let mut right_index = 0;
    for kind in diff_minimal(&left_kept, &right_kept) {
        if kind != DiffKind::Add {
            while left_index < left_middle.len()
                && !right_values.contains(left_middle[left_index].as_str())
            {
                operations.push(DiffOp {
                    kind: DiffKind::Delete,
                    text: left_middle[left_index].clone(),
                });
                left_index += 1;
            }
        }
        if kind != DiffKind::Delete {
            while right_index < right_middle.len()
                && !left_values.contains(right_middle[right_index].as_str())
            {
                operations.push(DiffOp {
                    kind: DiffKind::Add,
                    text: right_middle[right_index].clone(),
                });
                right_index += 1;
            }
        }
        match kind {
            DiffKind::Equal => {
                operations.push(DiffOp {
                    kind,
                    text: left_middle[left_index].clone(),
                });
                left_index += 1;
                right_index += 1;
            }
            DiffKind::Delete => {
                operations.push(DiffOp {
                    kind,
                    text: left_middle[left_index].clone(),
                });
                left_index += 1;
            }
            DiffKind::Add => {
                operations.push(DiffOp {
                    kind,
                    text: right_middle[right_index].clone(),
                });
                right_index += 1;
            }
        }
    }
    while left_index < left_middle.len() {
        operations.push(DiffOp {
            kind: DiffKind::Delete,
            text: left_middle[left_index].clone(),
        });
        left_index += 1;
    }
    while right_index < right_middle.len() {
        operations.push(DiffOp {
            kind: DiffKind::Add,
            text: right_middle[right_index].clone(),
        });
        right_index += 1;
    }
    for index in 0..tail {
        operations.push(DiffOp {
            kind: DiffKind::Equal,
            text: left[left_len - tail + index].clone(),
        });
    }
    operations
}

fn pair_unchanged(left_changed: &[bool], right_changed: &[bool]) -> (Vec<isize>, Vec<isize>) {
    let mut left_to_right = vec![-1; left_changed.len()];
    let mut right_to_left = vec![-1; right_changed.len()];
    let (mut left_index, mut right_index) = (0, 0);
    while left_index < left_changed.len() && right_index < right_changed.len() {
        if left_changed[left_index] {
            left_index += 1;
        } else if right_changed[right_index] {
            right_index += 1;
        } else {
            left_to_right[left_index] = right_index as isize;
            right_to_left[right_index] = left_index as isize;
            left_index += 1;
            right_index += 1;
        }
    }
    (left_to_right, right_to_left)
}

fn slide_once(
    lines: &[String],
    changed: &mut [bool],
    other_changed: &[bool],
    to_other: &[isize],
) -> bool {
    for start in 0..changed.len() {
        if !changed[start] || start == 0 || changed[start - 1] {
            continue;
        }
        let mut end = start;
        while end < changed.len() && changed[end] {
            end += 1;
        }
        if lines[start - 1] != lines[end - 1] {
            continue;
        }
        let same_side = start >= 2 && changed[start - 2];
        let partner = to_other[start - 1];
        let other_side = partner > 0 && other_changed[partner as usize - 1];
        if !same_side && !other_side {
            continue;
        }
        changed[start - 1] = true;
        changed[end - 1] = false;
        return true;
    }
    false
}

fn compact_script(operations: &[DiffOp]) -> Vec<DiffOp> {
    let mut left_lines = Vec::new();
    let mut right_lines = Vec::new();
    let mut left_changed = Vec::new();
    let mut right_changed = Vec::new();
    for operation in operations {
        if operation.kind != DiffKind::Add {
            left_lines.push(operation.text.clone());
            left_changed.push(operation.kind == DiffKind::Delete);
        }
        if operation.kind != DiffKind::Delete {
            right_lines.push(operation.text.clone());
            right_changed.push(operation.kind == DiffKind::Add);
        }
    }

    loop {
        let (left_to_right, right_to_left) = pair_unchanged(&left_changed, &right_changed);
        if slide_once(
            &left_lines,
            &mut left_changed,
            &right_changed,
            &left_to_right,
        ) {
            continue;
        }
        if slide_once(
            &right_lines,
            &mut right_changed,
            &left_changed,
            &right_to_left,
        ) {
            continue;
        }
        break;
    }

    let mut compacted = Vec::new();
    let (mut left_index, mut right_index) = (0, 0);
    while left_index < left_lines.len() || right_index < right_lines.len() {
        if left_index < left_lines.len() && left_changed[left_index] {
            compacted.push(DiffOp {
                kind: DiffKind::Delete,
                text: left_lines[left_index].clone(),
            });
            left_index += 1;
            continue;
        }
        if right_index < right_lines.len() && right_changed[right_index] {
            compacted.push(DiffOp {
                kind: DiffKind::Add,
                text: right_lines[right_index].clone(),
            });
            right_index += 1;
            continue;
        }
        compacted.push(DiffOp {
            kind: DiffKind::Equal,
            text: left_lines[left_index].clone(),
        });
        left_index += 1;
        right_index += 1;
    }
    compacted
}

fn format_hunks(left: &[String], right: &[String]) -> String {
    let operations = compact_script(&diff_script(left, right));
    let changed = operations
        .iter()
        .enumerate()
        .filter_map(|(index, operation)| (operation.kind != DiffKind::Equal).then_some(index))
        .collect::<Vec<_>>();
    if changed.is_empty() {
        return String::new();
    }

    let mut groups = Vec::new();
    let mut group_start = changed[0];
    let mut group_end = changed[0];
    for &index in &changed[1..] {
        if index - group_end - 1 <= 6 {
            group_end = index;
        } else {
            groups.push((group_start, group_end));
            group_start = index;
            group_end = index;
        }
    }
    groups.push((group_start, group_end));

    let mut output = String::new();
    for (change_start, change_end) in groups {
        let low = change_start.saturating_sub(3);
        let high = (change_end + 3).min(operations.len() - 1);
        let (left_start, right_start) = positions_before(&operations, low);
        let (left_count, right_count) = counts_in(&operations, low, high);
        let left_header = hunk_header(left_start, left_count);
        let right_header = hunk_header(right_start, right_count);
        let heading = heading_before(left, left_start);
        output.push_str(&format!(
            "@@ -{left_header} +{right_header} @@{}\n",
            if heading.is_empty() {
                String::new()
            } else {
                format!(" {heading}")
            }
        ));
        for operation in &operations[low..=high] {
            let prefix = match operation.kind {
                DiffKind::Equal => ' ',
                DiffKind::Delete => '-',
                DiffKind::Add => '+',
            };
            output.push(prefix);
            output.push_str(&operation.text);
            if !operation.text.ends_with('\n') {
                output.push_str("\n\\ No newline at end of file\n");
            }
        }
    }
    output
}

fn positions_before(operations: &[DiffOp], end: usize) -> (usize, usize) {
    let mut left = 0;
    let mut right = 0;
    for operation in &operations[..end] {
        if operation.kind != DiffKind::Add {
            left += 1;
        }
        if operation.kind != DiffKind::Delete {
            right += 1;
        }
    }
    (left, right)
}

fn counts_in(operations: &[DiffOp], low: usize, high: usize) -> (usize, usize) {
    let mut left = 0;
    let mut right = 0;
    for operation in &operations[low..=high] {
        if operation.kind != DiffKind::Add {
            left += 1;
        }
        if operation.kind != DiffKind::Delete {
            right += 1;
        }
    }
    (left, right)
}

fn hunk_header(start: usize, count: usize) -> String {
    if count == 1 {
        (start + 1).to_string()
    } else if count == 0 {
        start.to_string()
    } else {
        format!("{},{}", start + 1, count)
    }
}

fn heading_before(lines: &[String], start: usize) -> String {
    for line in lines[..start.min(lines.len())].iter().rev() {
        let content = line.strip_suffix('\n').unwrap_or(line);
        if content.chars().next().is_some_and(|character| {
            character.is_ascii_alphabetic() || matches!(character, '$' | '_')
        }) {
            return cap_heading(content);
        }
    }
    String::new()
}

fn cap_heading(value: &str) -> String {
    let mut bytes = 0;
    let mut end = 0;
    for (index, character) in value.char_indices() {
        let width = character.len_utf8();
        if bytes + width > 80 {
            break;
        }
        bytes += width;
        end = index + width;
    }
    value[..end].trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Required, RequiredErr};
    use std::fs;

    fn archive_bytes(manifest: &str, entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("_MANIFEST", SimpleFileOptions::default())
            .required("start manifest");
        writer
            .write_all(manifest.as_bytes())
            .required("write manifest");
        for (name, bytes) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .required("start facet");
            writer.write_all(bytes).required("write facet");
        }
        writer.finish().required("finish archive").into_inner()
    }

    fn edit_archive() -> Vec<u8> {
        archive_bytes(
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\nDescription:review\nX-Soda-sourceHead:abc\n00:edit:text:oc_://depot/src/main.rs:1://depot/src/main.rs\n",
            &[
                ("00_main.rs_v1", b"a\nb\nc\n"),
                ("00_main.rs_v1_changed", b"a\nB\nc\n"),
            ],
        )
    }

    #[test]
    fn dpk_diff_renders_text_edit_hunk_and_bundle_metadata() {
        let archive = crate::dpk::decode_archive_for_diff(&edit_archive()).required("decode edit");
        let value = render_archive(&archive, Path::new("change.dpk"));
        let records = value.as_array().required("bundle array");
        assert_eq!(records[0]["kind"], "meta");
        assert_eq!(records[0]["source"], "dpk");
        assert_eq!(records[0]["provenance"]["sourceHead"], "abc");
        assert_eq!(records[0]["description"], "review");
        assert_eq!(records[1]["kind"], "file");
        assert_eq!(records[1]["readOnly"], true);
        assert_eq!(records[1]["path"], "src/main.rs");
        assert_eq!(records[1]["additions"], 1);
        assert_eq!(records[1]["deletions"], 1);
        assert!(records[1]["diff"].as_str().required("hunk").contains("@@"));
        assert!(records[1]["diff"]
            .as_str()
            .required("addition")
            .contains("+B"));
        assert_eq!(records[1]["ocd"], "oc_");
    }

    #[test]
    fn dpk_diff_matches_oracle_alignment_for_ambiguous_repeated_lines() {
        let left = normalize_text(b"a\n");
        let right = normalize_text(b"b\na\na\n");

        assert_eq!(format_hunks(&left, &right), "@@ -1 +1,3 @@\n+b\n+a\n a\n");
    }

    #[test]
    fn dpk_diff_renders_binary_and_opaque_records() {
        let bytes = archive_bytes(
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:add:binary:_c_://depot/blob.bin:0://depot/blob.bin\n01:branch:text:___://depot/branch.txt:1://depot/branch.txt\n",
            &[
                ("00_blob.bin_v0_changed", &[0, 255, 1]),
            ],
        );
        let archive = crate::dpk::decode_archive_for_diff(&bytes).required("decode mixed");
        let rendered = render_archive(&archive, Path::new("mixed.dpk"));
        let records = rendered.as_array().required("mixed bundle");
        assert_eq!(records[1]["type"], "binary");
        assert_eq!(records[1]["diff"], "");
        assert_eq!(records[1]["additions"], 0);
        assert_eq!(records[1]["deletions"], 0);
        assert_eq!(records[2]["kind"], "opaque");
        assert_eq!(records[2]["opaqueType"], "record");
        let opaque = records[2]["opaqueData"].as_str().required("opaque data");
        assert!(opaque.contains("\"action\":\"branch\""));
    }

    #[test]
    fn dpk_diff_infers_legacy_facets_and_empty_missing_facets() {
        let legacy = archive_bytes(
            "VerSDPak:2\nUser:u\nClient:c\nDatime:1\n00:edit:text://depot/old.txt:1://depot/old.txt\n",
            &[("00_old.txt_v1_changed", b"new\n")],
        );
        let archive = crate::dpk::decode_archive_for_diff(&legacy).required("decode legacy");
        let rendered = render_archive(&archive, Path::new("legacy.dpk"));
        let record = rendered.as_array().required("legacy bundle");
        assert!(record[1].get("ocd").is_none());
        assert_eq!(record[1]["additions"], 1);
        assert_eq!(record[1]["deletions"], 0);

        let missing = archive_bytes(
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text:oc_://depot/missing.txt:1://depot/missing.txt\n",
            &[("00_missing.txt_v1_changed", b"new\n")],
        );
        let archive = crate::dpk::decode_archive_for_diff(&missing).required("decode missing");
        let rendered = render_archive(&archive, Path::new("missing.dpk"));
        let record = rendered.as_array().required("missing bundle");
        assert_eq!(record[1]["additions"], 1);
        assert_eq!(record[1]["deletions"], 0);
    }

    #[test]
    fn dpk_diff_does_not_materialize_unreferenced_archive_payloads() {
        let unrelated = vec![b'x'; 4096];
        let bytes = archive_bytes(
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text:oc_://depot/main.txt:1://depot/main.txt\n",
            &[
                ("00_main.txt_v1", b"old\n"),
                ("00_main.txt_v1_changed", b"new\n"),
                ("unrelated", unrelated.as_slice()),
            ],
        );

        let archive = crate::dpk::decode_archive_for_diff(&bytes).required("decode archive");
        assert_eq!(archive.entries.len(), 2);
        assert!(!archive.entries.contains_key("unrelated"));
    }

    #[test]
    fn dpk_diff_rejects_malformed_archive() {
        let error = crate::dpk::decode_archive_for_diff(b"not a zip")
            .required_err("malformed archive must fail");
        assert!(error.to_string().contains("invalid DPK ZIP archive"));
    }

    #[test]
    fn dpk_diff_from_archive_does_not_initialize_workspace() {
        let root = std::env::temp_dir().join(format!("soda-rs-dpk-diff-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create offline root");
        fs::write(root.join("change.dpk"), edit_archive()).required("write offline archive");
        let archive_path = root.join("change.dpk");
        let archive_arg = archive_path.to_string_lossy().into_owned();
        let output = crate::render_at(&root, ["diff", "-p", archive_arg.as_str()]);
        assert_eq!(
            output.exit_code,
            crate::SUCCESS_EXIT_CODE,
            "{}",
            output.stdout
        );
        assert!(!root.join(".sd").exists());
        fs::remove_dir_all(&root).required("remove offline root");
    }
}
