//! In-file string search for native `sd vdiff`.

use std::collections::HashMap;

use soda_ui_contract::{RowKind, TextFile};

use crate::diff_layout::{self, VisualRow};

/// One occurrence of a search query within a diff file's trimmed line body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FindMatch {
    /// Zero-based index into `TextFile::rows`.
    pub row_index: usize,
    /// `false` for old (left / Delete) text; `true` for new (right / Insert / Context) text.
    pub side: bool,
    /// In Split mode, an unchanged `Context` line displays identical text on both sides.
    /// Emit one navigation step (`side: true`, `mirror_context: true`) while highlighting both columns.
    pub mirror_context: bool,
    /// Byte offset start within `raw.trim_end_matches(['\r', '\n'])`.
    pub body_start: usize,
    /// Byte offset end within `raw.trim_end_matches(['\r', '\n'])`.
    pub body_end: usize,
}

impl FindMatch {
    pub fn applies_to(&self, row_index: usize, side: bool) -> bool {
        self.row_index == row_index && (self.side == side || self.mirror_context)
    }
}

/// Pure state for the docked in-file Find bar.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FindState {
    pub open: bool,
    pub query: String,
    pub case_sensitive: bool,
    pub matches: Vec<FindMatch>,
    matches_by_row: HashMap<usize, Vec<usize>>,
    pub active: Option<usize>,
}

impl FindState {
    pub fn recompute(
        &mut self,
        file: Option<&TextFile>,
        split: bool,
        first_visible_row: Option<usize>,
    ) {
        let previous = self.active_match().copied();
        self.matches = match file {
            Some(file) if !self.query.is_empty() => {
                find_matches_in_file(file, &self.query, self.case_sensitive, split)
            }
            _ => Vec::new(),
        };
        self.matches_by_row.clear();
        for (index, item) in self.matches.iter().enumerate() {
            self.matches_by_row
                .entry(item.row_index)
                .or_default()
                .push(index);
        }
        if self.matches.is_empty() {
            self.active = None;
            return;
        }
        if let Some(prev) = previous {
            if let Some(exact) = self.matches.iter().position(|candidate| {
                candidate.row_index == prev.row_index
                    && candidate.side == prev.side
                    && candidate.body_start == prev.body_start
            }) {
                self.active = Some(exact);
                return;
            }
        }
        self.active = Some(pick_initial_match(&self.matches, first_visible_row));
    }

    pub fn row_match_indices(&self, row_index: usize) -> &[usize] {
        self.matches_by_row
            .get(&row_index)
            .map_or(&[], Vec::as_slice)
    }

    pub fn active_match(&self) -> Option<&FindMatch> {
        self.active.and_then(|index| self.matches.get(index))
    }

    pub fn step(&mut self, forward: bool) -> Option<&FindMatch> {
        let count = self.matches.len();
        if count == 0 {
            self.active = None;
            return None;
        }
        let next = match self.active {
            Some(current) if current < count => {
                if forward {
                    (current + 1) % count
                } else {
                    (current + count - 1) % count
                }
            }
            _ => {
                if forward {
                    0
                } else {
                    count - 1
                }
            }
        };
        self.active = Some(next);
        self.matches.get(next)
    }

    pub fn status_text(&self) -> String {
        if self.query.is_empty() {
            return String::new();
        }
        if self.matches.is_empty() {
            return "No matches".to_owned();
        }
        let current = self.active.map_or(1, |index| index + 1);
        format!("{current} of {}", self.matches.len())
    }
}

fn pick_initial_match(matches: &[FindMatch], first_visible_row: Option<usize>) -> usize {
    let Some(start_row) = first_visible_row else {
        return 0;
    };
    matches
        .iter()
        .position(|candidate| candidate.row_index >= start_row)
        .unwrap_or(0)
}

/// Find all non-overlapping matches of `query` in `file` in top-to-bottom visual row order,
/// including lines currently hidden inside collapsed context folds.
pub fn find_matches_in_file(
    file: &TextFile,
    query: &str,
    case_sensitive: bool,
    split: bool,
) -> Vec<FindMatch> {
    if query.is_empty() || file.notice.is_some() {
        return Vec::new();
    }

    let mut matches = Vec::new();
    for visual in diff_layout::rows(file, true, &[], split) {
        let VisualRow::Source { old, new } = visual else {
            continue;
        };
        if split {
            if let (Some((old_row, old_span)), Some((new_row, new_span))) = (old, new) {
                let old_body = file
                    .old
                    .slice(old_span.start, old_span.end)
                    .unwrap_or("")
                    .trim_end_matches(['\r', '\n']);
                let new_body = file
                    .new
                    .slice(new_span.start, new_span.end)
                    .unwrap_or("")
                    .trim_end_matches(['\r', '\n']);
                if old_row == new_row
                    && file.rows[old_row].kind == RowKind::Context
                    && old_body == new_body
                {
                    push_line_matches(
                        &mut matches,
                        new_row,
                        true,
                        true,
                        new_body,
                        query,
                        case_sensitive,
                    );
                    continue;
                }
                push_line_matches(
                    &mut matches,
                    old_row,
                    false,
                    false,
                    old_body,
                    query,
                    case_sensitive,
                );
                push_line_matches(
                    &mut matches,
                    new_row,
                    true,
                    false,
                    new_body,
                    query,
                    case_sensitive,
                );
                continue;
            }
            if let Some((old_row, old_span)) = old {
                let old_body = file
                    .old
                    .slice(old_span.start, old_span.end)
                    .unwrap_or("")
                    .trim_end_matches(['\r', '\n']);
                push_line_matches(
                    &mut matches,
                    old_row,
                    false,
                    false,
                    old_body,
                    query,
                    case_sensitive,
                );
            }
            if let Some((new_row, new_span)) = new {
                let new_body = file
                    .new
                    .slice(new_span.start, new_span.end)
                    .unwrap_or("")
                    .trim_end_matches(['\r', '\n']);
                push_line_matches(
                    &mut matches,
                    new_row,
                    true,
                    false,
                    new_body,
                    query,
                    case_sensitive,
                );
            }
        } else if let Some((new_row, new_span)) = new {
            let new_body = file
                .new
                .slice(new_span.start, new_span.end)
                .unwrap_or("")
                .trim_end_matches(['\r', '\n']);
            push_line_matches(
                &mut matches,
                new_row,
                true,
                false,
                new_body,
                query,
                case_sensitive,
            );
        } else if let Some((old_row, old_span)) = old {
            let old_body = file
                .old
                .slice(old_span.start, old_span.end)
                .unwrap_or("")
                .trim_end_matches(['\r', '\n']);
            push_line_matches(
                &mut matches,
                old_row,
                false,
                false,
                old_body,
                query,
                case_sensitive,
            );
        }
    }
    matches
}

fn push_line_matches(
    out: &mut Vec<FindMatch>,
    row_index: usize,
    side: bool,
    mirror_context: bool,
    body: &str,
    query: &str,
    case_sensitive: bool,
) {
    for (body_start, body_end) in find_line_matches(body, query, case_sensitive) {
        out.push(FindMatch {
            row_index,
            side,
            mirror_context,
            body_start,
            body_end,
        });
    }
}

/// Find non-overlapping byte ranges `(start, end)` of `query` in `body`.
/// Returned offsets always lie on valid UTF-8 boundaries in `body`.
pub fn find_line_matches(body: &str, query: &str, case_sensitive: bool) -> Vec<(usize, usize)> {
    if query.is_empty() || body.is_empty() {
        return Vec::new();
    }
    if case_sensitive {
        let mut out = Vec::new();
        let mut offset = 0;
        while let Some(pos) = body[offset..].find(query) {
            let start = offset + pos;
            let end = start + query.len();
            out.push((start, end));
            offset = end;
        }
        return out;
    }

    if body.is_ascii() && query.is_ascii() {
        let haystack = body.as_bytes();
        let needle = query.as_bytes();
        if needle.len() > haystack.len() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut offset = 0;
        while offset + needle.len() <= haystack.len() {
            if haystack[offset..offset + needle.len()].eq_ignore_ascii_case(needle) {
                out.push((offset, offset + needle.len()));
                offset += needle.len();
            } else {
                offset += 1;
            }
        }
        return out;
    }

    // Unicode fallback: track the source UTF-8 byte span of every lowered byte so
    // case expansions such as 'İ' -> "i\u{307}" always map back to valid char boundaries.
    let lowered_query = query.to_lowercase();
    if lowered_query.is_empty() {
        return Vec::new();
    }
    let mut lowered = String::with_capacity(body.len());
    let mut origins: Vec<(usize, usize)> = Vec::with_capacity(body.len());
    for (byte_start, ch) in body.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        for lower_ch in ch.to_lowercase() {
            let before = lowered.len();
            lowered.push(lower_ch);
            for _ in before..lowered.len() {
                origins.push((byte_start, byte_end));
            }
        }
    }

    let mut out = Vec::new();
    let mut offset = 0;
    while offset < lowered.len() {
        let Some(pos) = lowered[offset..].find(&lowered_query) else {
            break;
        };
        let match_start = offset + pos;
        let match_end = match_start + lowered_query.len();
        let orig_start = origins[match_start].0;
        let orig_end = origins[match_end - 1].1;
        out.push((orig_start, orig_end));
        offset = match_end;
        while offset < origins.len() && origins[offset].0 < orig_end {
            offset += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use soda_ui_contract::{
        DisplayRow, FileStatus, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset,
    };

    use super::*;

    fn line_spans(text: &str) -> Vec<SourceLine> {
        let mut spans = Vec::new();
        let mut offset = 0;
        for (index, line) in text.split_inclusive('\n').enumerate() {
            let start = offset;
            offset += line.len();
            spans.push(SourceLine {
                number: index + 1,
                start: Utf8Offset(start),
                end: Utf8Offset(offset),
            });
        }
        if offset < text.len() {
            spans.push(SourceLine {
                number: spans.len() + 1,
                start: Utf8Offset(offset),
                end: Utf8Offset(text.len()),
            });
        }
        spans
    }

    fn make_file(
        old_text: &str,
        new_text: &str,
        rows: Vec<(RowKind, Option<usize>, Option<usize>)>,
    ) -> TextFile {
        let old = TextSnapshot::new(old_text.to_owned());
        let new = TextSnapshot::new(new_text.to_owned());
        let old_spans = line_spans(old_text);
        let new_spans = line_spans(new_text);
        let diff_rows = rows
            .into_iter()
            .map(|(kind, o, n)| DisplayRow {
                kind,
                old: o.map(|i| old_spans[i]),
                new: n.map(|i| new_spans[i]),
            })
            .collect();
        TextFile {
            path: "src/demo.rs".to_owned(),
            status: Some(FileStatus::Modified),
            old,
            new,
            rows: diff_rows,
            notice: None,
        }
    }

    #[test]
    fn line_matches_supports_case_insensitive_case_sensitive_and_multiple_hits() {
        assert_eq!(
            find_line_matches("Foo foo FOO", "foo", false),
            vec![(0, 3), (4, 7), (8, 11)]
        );
        assert_eq!(find_line_matches("Foo foo FOO", "foo", true), vec![(4, 7)]);
        assert_eq!(find_line_matches("aaaa", "aa", false), vec![(0, 2), (2, 4)]);
        assert!(find_line_matches("hello", "", false).is_empty());
    }

    #[test]
    fn line_matches_handles_unicode_case_expansion_with_valid_utf8_bounds() {
        // Turkish capital dotted I ('İ', 2 UTF-8 bytes) lowercases to "i\u{307}" (3 bytes).
        let line = "İa café CAFÉ";
        let hits = find_line_matches(line, "café", false);
        assert_eq!(hits.len(), 2);
        assert_eq!(&line[hits[0].0..hits[0].1], "café");
        assert_eq!(&line[hits[1].0..hits[1].1], "CAFÉ");

        let i_hits = find_line_matches(line, "i", false);
        assert_eq!(i_hits, vec![(0, 'İ'.len_utf8())]);
        assert_eq!(&line[i_hits[0].0..i_hits[0].1], "İ");
    }

    #[test]
    fn split_mode_deduplicates_unchanged_context_and_searches_both_sides_of_changes() {
        let old = "alpha\nold alpha\nomega\n";
        let new = "alpha\nnew alpha\nomega\n";
        let file = make_file(
            old,
            new,
            vec![
                (RowKind::Context, Some(0), Some(0)),
                (RowKind::Delete, Some(1), None),
                (RowKind::Insert, None, Some(1)),
                (RowKind::Context, Some(2), Some(2)),
            ],
        );

        let split_matches = find_matches_in_file(&file, "alpha", false, true);
        assert_eq!(
            split_matches,
            vec![
                FindMatch {
                    row_index: 0,
                    side: true,
                    mirror_context: true,
                    body_start: 0,
                    body_end: 5,
                },
                FindMatch {
                    row_index: 1,
                    side: false,
                    mirror_context: false,
                    body_start: 4,
                    body_end: 9,
                },
                FindMatch {
                    row_index: 2,
                    side: true,
                    mirror_context: false,
                    body_start: 4,
                    body_end: 9,
                },
            ]
        );
        // Mirror context applies to both left and right columns of row 0.
        assert!(split_matches[0].applies_to(0, false));
        assert!(split_matches[0].applies_to(0, true));
        // Delete match applies only to left side of row 1.
        assert!(split_matches[1].applies_to(1, false));
        assert!(!split_matches[1].applies_to(1, true));

        let unified_matches = find_matches_in_file(&file, "alpha", false, false);
        assert_eq!(unified_matches.len(), 3);
        assert!(!unified_matches[0].mirror_context);
        assert_eq!(unified_matches[1].row_index, 1);
        assert!(!unified_matches[1].side);
        assert_eq!(unified_matches[2].row_index, 2);
        assert!(unified_matches[2].side);
    }

    #[test]
    fn split_mode_searches_both_sides_when_context_bodies_differ_under_ignore_whitespace() {
        let old = "  token\n";
        let new = "token\n";
        let file = make_file(old, new, vec![(RowKind::Context, Some(0), Some(0))]);

        let matches = find_matches_in_file(&file, "token", false, true);
        assert_eq!(
            matches,
            vec![
                FindMatch {
                    row_index: 0,
                    side: false,
                    mirror_context: false,
                    body_start: 2,
                    body_end: 7,
                },
                FindMatch {
                    row_index: 0,
                    side: true,
                    mirror_context: false,
                    body_start: 0,
                    body_end: 5,
                },
            ]
        );
    }

    #[test]
    fn find_matches_includes_lines_inside_folded_context_and_steps_with_wrap_around() {
        let mut old = String::new();
        let mut new = String::new();
        let mut rows = Vec::new();
        for i in 0..20 {
            let line = if i == 10 {
                "hidden needle\n".to_owned()
            } else {
                format!("line {i}\n")
            };
            old.push_str(&line);
            new.push_str(&line);
            rows.push((RowKind::Context, Some(i), Some(i)));
        }
        old.push_str("old needle\n");
        new.push_str("new needle\n");
        rows.push((RowKind::Delete, Some(20), None));
        rows.push((RowKind::Insert, None, Some(20)));
        let file = make_file(&old, &new, rows);

        let mut state = FindState {
            open: true,
            query: "needle".to_owned(),
            ..FindState::default()
        };
        state.recompute(Some(&file), true, Some(0));
        assert_eq!(state.matches.len(), 3);
        assert_eq!(state.matches[0].row_index, 10);
        assert_eq!(state.status_text(), "1 of 3");

        assert_eq!(state.step(true).map(|m| m.row_index), Some(20));
        assert_eq!(state.status_text(), "2 of 3");
        assert_eq!(state.step(true).map(|m| m.row_index), Some(21));
        assert_eq!(state.status_text(), "3 of 3");
        // Wrap forward to start.
        assert_eq!(state.step(true).map(|m| m.row_index), Some(10));
        assert_eq!(state.status_text(), "1 of 3");
        // Wrap backward to end.
        assert_eq!(state.step(false).map(|m| m.row_index), Some(21));
        assert_eq!(state.status_text(), "3 of 3");
    }

    #[test]
    fn recompute_selects_first_match_at_or_after_viewport_and_reports_no_matches() {
        let text = "hit\nother\nhit\n";
        let file = make_file(
            text,
            text,
            vec![
                (RowKind::Context, Some(0), Some(0)),
                (RowKind::Context, Some(1), Some(1)),
                (RowKind::Context, Some(2), Some(2)),
            ],
        );
        let mut state = FindState {
            open: true,
            query: "hit".to_owned(),
            ..FindState::default()
        };
        state.recompute(Some(&file), false, Some(1));
        assert_eq!(state.active, Some(1));
        assert_eq!(state.status_text(), "2 of 2");

        state.query = "absent".to_owned();
        state.recompute(Some(&file), false, Some(0));
        assert!(state.matches.is_empty());
        assert_eq!(state.active, None);
        assert_eq!(state.status_text(), "No matches");

        state.query.clear();
        state.recompute(Some(&file), false, Some(0));
        assert_eq!(state.status_text(), "");
    }

    #[test]
    fn notice_file_produces_no_matches() {
        let mut file = make_file(
            "binary\n",
            "binary\n",
            vec![(RowKind::Context, Some(0), Some(0))],
        );
        file.notice = Some("Binary file".to_owned());
        assert!(find_matches_in_file(&file, "binary", false, true).is_empty());
    }
}
