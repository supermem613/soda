use soda_ui_contract::{NativeInlineThread, NativeNoteRange, NativeNoteSide, RowKind, TextFile};

use crate::diff_layout::VisualRow;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ChunkRevertSpan {
    pub old_start: usize,
    pub old_end: usize,
    pub new_start: usize,
    pub new_end: usize,
}

/// Returns the 0-based half-open old/new line spans of the contiguous changed
/// chunk containing `row_index`, or `None` if `row_index` is a context row.
pub(crate) fn find_chunk_span_at_row(
    file: &TextFile,
    row_index: usize,
) -> Option<ChunkRevertSpan> {
    let row = file.rows.get(row_index)?;
    if row.kind == RowKind::Context {
        return None;
    }
    let mut start = row_index;
    while start > 0 && file.rows[start - 1].kind != RowKind::Context {
        start -= 1;
    }
    let mut end = row_index;
    while end + 1 < file.rows.len() && file.rows[end + 1].kind != RowKind::Context {
        end += 1;
    }

    let mut old_min: Option<usize> = None;
    let mut old_max: Option<usize> = None;
    let mut new_min: Option<usize> = None;
    let mut new_max: Option<usize> = None;

    for r in &file.rows[start..=end] {
        if let Some(old) = r.old {
            let idx = old.number.saturating_sub(1);
            old_min = Some(old_min.map_or(idx, |cur| cur.min(idx)));
            old_max = Some(old_max.map_or(idx + 1, |cur| cur.max(idx + 1)));
        }
        if let Some(new) = r.new {
            let idx = new.number.saturating_sub(1);
            new_min = Some(new_min.map_or(idx, |cur| cur.min(idx)));
            new_max = Some(new_max.map_or(idx + 1, |cur| cur.max(idx + 1)));
        }
    }

    if old_min.is_none() && new_min.is_none() {
        return None;
    }

    // For a pure insertion (no old lines) or pure deletion (no new lines),
    // anchor the empty side right after the last preceding line on that side.
    let (old_start, old_end) = match (old_min, old_max) {
        (Some(s), Some(e)) => (s, e),
        _ => {
            let anchor = file.rows[..start]
                .iter()
                .rev()
                .find_map(|r| r.old.map(|l| l.number))
                .unwrap_or(0);
            (anchor, anchor)
        }
    };
    let (new_start, new_end) = match (new_min, new_max) {
        (Some(s), Some(e)) => (s, e),
        _ => {
            let anchor = file.rows[..start]
                .iter()
                .rev()
                .find_map(|r| r.new.map(|l| l.number))
                .unwrap_or(0);
            (anchor, anchor)
        }
    };

    Some(ChunkRevertSpan {
        old_start,
        old_end,
        new_start,
        new_end,
    })
}

/// Maps each open inline thread to the visual row index where its card should
/// render immediately beneath its anchored line. Threads whose anchor line is
/// folded or absent fall back to the nearest visible row (or `usize::MAX` for
/// file-level / unanchored comments rendered at the bottom).
pub(crate) fn anchor_inline_threads(
    visual_rows: &[VisualRow],
    threads: &[NativeInlineThread],
) -> Vec<(usize, usize)> {
    let mut anchored = Vec::new();
    for (thread_idx, thread) in threads.iter().enumerate() {
        if thread.resolved {
            continue;
        }
        let target_line = if thread.end_line > 0 {
            Some(thread.end_line)
        } else if thread.start_line > 0 {
            Some(thread.start_line)
        } else {
            None
        };
        let row_slot = match target_line {
            Some(line) => find_visual_row_for_line(visual_rows, thread.side, line)
                .unwrap_or_else(|| visual_rows.len().saturating_sub(1)),
            None => visual_rows.len().saturating_sub(1),
        };
        anchored.push((row_slot, thread_idx));
    }
    anchored
}

/// Finds the visual row index that displays `line` on `side`.
pub(crate) fn find_visual_row_for_line(
    visual_rows: &[VisualRow],
    side: NativeNoteSide,
    line: u64,
) -> Option<usize> {
    let target = usize::try_from(line).ok()?;
    for (idx, row) in visual_rows.iter().enumerate() {
        let VisualRow::Source { old, new } = row else {
            continue;
        };
        let matched = match side {
            NativeNoteSide::New => new.is_some_and(|(_, span)| span.number == target),
            NativeNoteSide::Old => old.is_some_and(|(_, span)| span.number == target),
        };
        if matched {
            return Some(idx);
        }
    }
    None
}

pub(crate) fn format_range_label(range: NativeNoteRange) -> String {
    let side_suffix = match range.side {
        NativeNoteSide::Old => " (old)",
        NativeNoteSide::New => "",
    };
    if range.start_line == range.end_line {
        format!("Line {}{}", range.start_line, side_suffix)
    } else {
        format!(
            "Lines {}–{}{}",
            range.start_line, range.end_line, side_suffix
        )
    }
}

pub(crate) fn format_thread_anchor(thread: &NativeInlineThread) -> String {
    if thread.start_line == 0 && thread.end_line == 0 {
        return "File comment".to_owned();
    }
    let start = if thread.start_line > 0 {
        thread.start_line
    } else {
        thread.end_line
    };
    let end = if thread.end_line > 0 {
        thread.end_line
    } else {
        thread.start_line
    };
    format_range_label(NativeNoteRange {
        side: thread.side,
        start_line: start,
        end_line: end,
    })
}

pub(crate) fn copy_all_badge_text(open_count: usize) -> Option<String> {
    (open_count > 0).then(|| open_count.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use soda_ui_contract::{
        DisplayRow, FileStatus, NativeInlineMessage, SourceLine, TextSnapshot, Utf8Offset,
    };

    fn sample_file() -> TextFile {
        let old = TextSnapshot::new("ctx1\ndel1\ndel2\nctx2\n".to_owned());
        let new = TextSnapshot::new("ctx1\nins1\nctx2\nins2\n".to_owned());
        let rows = vec![
            DisplayRow {
                kind: RowKind::Context,
                old: Some(SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(4),
                }),
                new: Some(SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(4),
                }),
            },
            DisplayRow {
                kind: RowKind::Delete,
                old: Some(SourceLine {
                    number: 2,
                    start: Utf8Offset(5),
                    end: Utf8Offset(9),
                }),
                new: None,
            },
            DisplayRow {
                kind: RowKind::Delete,
                old: Some(SourceLine {
                    number: 3,
                    start: Utf8Offset(10),
                    end: Utf8Offset(14),
                }),
                new: None,
            },
            DisplayRow {
                kind: RowKind::Insert,
                old: None,
                new: Some(SourceLine {
                    number: 2,
                    start: Utf8Offset(5),
                    end: Utf8Offset(9),
                }),
            },
            DisplayRow {
                kind: RowKind::Context,
                old: Some(SourceLine {
                    number: 4,
                    start: Utf8Offset(15),
                    end: Utf8Offset(19),
                }),
                new: Some(SourceLine {
                    number: 3,
                    start: Utf8Offset(10),
                    end: Utf8Offset(14),
                }),
            },
            DisplayRow {
                kind: RowKind::Insert,
                old: None,
                new: Some(SourceLine {
                    number: 4,
                    start: Utf8Offset(15),
                    end: Utf8Offset(19),
                }),
            },
        ];
        TextFile {
            path: "src/lib.rs".to_owned(),
            status: Some(FileStatus::Modified),
            old,
            new,
            rows,
            notice: None,
        }
    }

    #[test]
    fn chunk_span_at_row_returns_contiguous_hunk_and_none_for_context() {
        let file = sample_file();
        assert_eq!(find_chunk_span_at_row(&file, 0), None);
        assert_eq!(find_chunk_span_at_row(&file, 4), None);

        // Any row inside the Delete+Delete+Insert hunk resolves to the full 0-based half-open span.
        let expected_first = Some(ChunkRevertSpan {
            old_start: 1,
            old_end: 3,
            new_start: 1,
            new_end: 2,
        });
        assert_eq!(find_chunk_span_at_row(&file, 1), expected_first);
        assert_eq!(find_chunk_span_at_row(&file, 2), expected_first);
        assert_eq!(find_chunk_span_at_row(&file, 3), expected_first);

        // Pure insert hunk anchors old at index 4 (after ctx2).
        assert_eq!(
            find_chunk_span_at_row(&file, 5),
            Some(ChunkRevertSpan {
                old_start: 4,
                old_end: 4,
                new_start: 3,
                new_end: 4,
            })
        );
    }

    #[test]
    fn anchor_inline_threads_places_only_active_threads_on_matching_side_and_line() {
        let file = sample_file();
        let visual: Vec<VisualRow> = file
            .rows
            .iter()
            .enumerate()
            .map(|(idx, row)| VisualRow::Source {
                old: row.old.map(|s| (idx, s)),
                new: row.new.map(|s| (idx, s)),
            })
            .collect();
        let threads = vec![
            NativeInlineThread {
                id: "t1".to_owned(),
                file: "src/lib.rs".to_owned(),
                resolved: false,
                side: NativeNoteSide::New,
                start_line: 2,
                end_line: 2,
                messages: vec![NativeInlineMessage {
                    actor: "human".to_owned(),
                    body: "Check this".to_owned(),
                }],
            },
            NativeInlineThread {
                id: "t2".to_owned(),
                file: "src/lib.rs".to_owned(),
                resolved: true,
                side: NativeNoteSide::New,
                start_line: 4,
                end_line: 4,
                messages: vec![],
            },
            NativeInlineThread {
                id: "t3".to_owned(),
                file: "src/lib.rs".to_owned(),
                resolved: false,
                side: NativeNoteSide::Old,
                start_line: 2,
                end_line: 3,
                messages: vec![],
            },
        ];

        let anchored = anchor_inline_threads(&visual, &threads);
        assert_eq!(anchored, vec![(3, 0), (2, 2)]);
        assert_eq!(copy_all_badge_text(0), None);
        assert_eq!(copy_all_badge_text(3).as_deref(), Some("3"));
        assert_eq!(format_thread_anchor(&threads[0]), "Line 2");
        assert_eq!(format_thread_anchor(&threads[2]), "Lines 2–3 (old)");
    }
}
