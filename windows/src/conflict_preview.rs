//! Read-only three-pane conflict preview model for native vdiff.

use soda_ui_contract::{NativeActionContext, NativeMergeSide};

const ABSENT_TEXT: &str = "(Source is absent or text is unavailable.)";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThreePanePreview {
    pub heading: String,
    pub ours: String,
    pub base: String,
    pub theirs: String,
    pub selected: String,
}

fn find_side_by_prefix<'a>(
    sides: &'a [NativeMergeSide],
    prefix: &str,
    fallback_index: usize,
) -> Option<&'a NativeMergeSide> {
    sides
        .iter()
        .find(|side| side.label.starts_with(prefix))
        .or_else(|| sides.get(fallback_index))
}

fn format_pane(
    role: &str,
    side: Option<&NativeMergeSide>,
    selected_reference: Option<&str>,
) -> String {
    let Some(side) = side else {
        return format!("{role}\r\n\r\n{ABSENT_TEXT}");
    };
    let marker = if selected_reference == Some(side.reference.as_str()) {
        " [SELECTED]"
    } else {
        ""
    };
    let body = side.content.as_deref().unwrap_or(ABSENT_TEXT);
    format!("{}{marker}\r\n\r\n{body}", side.label)
}

/// Builds read-only Ours / Base / Theirs pane text plus selected-source preview
/// from stored `conflicts.json` v3 sources without altering resolution semantics.
pub fn build_three_pane_preview(
    context: &NativeActionContext,
    selected_reference: Option<&str>,
    selected_chunk: Option<&str>,
) -> Result<ThreePanePreview, String> {
    let (sides, heading) = match selected_chunk {
        Some(id) => {
            let Some(chunk) = context.merge_chunks.iter().find(|chunk| chunk.id == id) else {
                return Err("The selected canonical chunk is unavailable.".to_owned());
            };
            (
                &chunk.sides,
                format!("{} — Chunk {} [{}]", context.file, chunk.ordinal + 1, id),
            )
        }
        None => (
            &context.merge_references,
            format!("{} — Whole file", context.file),
        ),
    };

    let ours_side = find_side_by_prefix(sides, "Current:", 0);
    let theirs_side = find_side_by_prefix(sides, "Incoming:", 1);
    let base_side = find_side_by_prefix(sides, "Base:", 2);

    let selected = match selected_reference {
        Some(reference) => {
            let Some(side) = sides.iter().find(|side| side.reference == reference) else {
                return Err("The selected merge reference is unavailable.".to_owned());
            };
            format!(
                "{heading}\r\n{}\r\n\r\n{}",
                side.label,
                side.content.as_deref().unwrap_or(ABSENT_TEXT)
            )
        }
        None => {
            format!("{heading}\r\nChoose a reference and, for chunk resolution, a canonical chunk.")
        }
    };

    Ok(ThreePanePreview {
        heading,
        ours: format_pane("Current", ours_side, selected_reference),
        base: format_pane("Base", base_side, selected_reference),
        theirs: format_pane("Incoming", theirs_side, selected_reference),
        selected,
    })
}

/// Computes `(x, width)` for three equal-width side-by-side panes: Ours | Base | Theirs.
pub fn three_pane_columns(total_width: i32, gap: i32) -> [(i32, i32); 3] {
    let width = total_width.max(0);
    let gap = gap.max(0);
    let usable = (width - gap * 2).max(0);
    let col = usable / 3;
    let x0 = 0;
    let x1 = col + gap;
    let x2 = (col + gap) * 2;
    let last_width = (width - x2).max(0);
    [(x0, col), (x1, col), (x2, last_width)]
}

#[cfg(test)]
mod tests {
    use soda_ui_contract::{NativeActionContext, NativeMergeChunk, NativeMergeSide};

    use super::*;

    fn sample_context() -> NativeActionContext {
        NativeActionContext {
            revision: "rev-1".to_owned(),
            file: "src/lib.rs".to_owned(),
            changelist: "default".to_owned(),
            old_content: "base\n".to_owned(),
            new_content: "<<<<<<<\nours\n=======\ntheirs\n>>>>>>>\n".to_owned(),
            changelist_files: vec!["src/lib.rs".to_owned()],
            available_changelists: vec!["default".to_owned()],
            assignable_files: vec![soda_ui_contract::NativeAssignableFile {
                path: "src/lib.rs".to_owned(),
                changelist: "default".to_owned(),
            }],
            merge_references: vec![
                NativeMergeSide {
                    reference: "refs/heads/main".to_owned(),
                    label: "Current: main [refs/heads/main]".to_owned(),
                    content: Some("ours-whole\n".to_owned()),
                },
                NativeMergeSide {
                    reference: "refs/heads/topic".to_owned(),
                    label: "Incoming: topic [refs/heads/topic]".to_owned(),
                    content: Some("theirs-whole\n".to_owned()),
                },
                NativeMergeSide {
                    reference: "base-oid".to_owned(),
                    label: "Base: ancestor [base-oid]".to_owned(),
                    content: Some("base-whole\n".to_owned()),
                },
            ],
            merge_chunks: vec![NativeMergeChunk {
                id: "chunk-001".to_owned(),
                ordinal: 0,
                sides: vec![
                    NativeMergeSide {
                        reference: "refs/heads/main".to_owned(),
                        label: "Current: main [refs/heads/main]".to_owned(),
                        content: Some("ours-chunk\n".to_owned()),
                    },
                    NativeMergeSide {
                        reference: "refs/heads/topic".to_owned(),
                        label: "Incoming: topic [refs/heads/topic]".to_owned(),
                        content: None,
                    },
                    NativeMergeSide {
                        reference: "base-oid".to_owned(),
                        label: "Base: ancestor [base-oid]".to_owned(),
                        content: Some("base-chunk\n".to_owned()),
                    },
                ],
            }],
            staged_conflict: None,
            merge_transaction: None,
        }
    }

    #[test]
    fn builds_whole_file_three_pane_preview_with_selection_marker() {
        let context = sample_context();
        let initial = build_three_pane_preview(&context, None, None).expect("initial preview");
        assert!(initial.ours.contains("ours-whole"));
        assert!(initial.base.contains("base-whole"));
        assert!(initial.theirs.contains("theirs-whole"));
        assert!(initial.selected.contains("Choose a reference"));

        let picked = build_three_pane_preview(&context, Some("refs/heads/topic"), None)
            .expect("picked preview");
        assert!(picked.theirs.contains("[SELECTED]"));
        assert!(!picked.ours.contains("[SELECTED]"));
        assert!(!picked.base.contains("[SELECTED]"));
        assert!(picked.selected.contains("theirs-whole"));
    }

    #[test]
    fn builds_canonical_chunk_preview_and_handles_absent_side() {
        let context = sample_context();
        let preview =
            build_three_pane_preview(&context, Some("refs/heads/main"), Some("chunk-001"))
                .expect("chunk preview");
        assert!(preview.heading.contains("Chunk 1 [chunk-001]"));
        assert!(preview.ours.contains("[SELECTED]"));
        assert!(preview.ours.contains("ours-chunk"));
        assert!(preview.base.contains("base-chunk"));
        assert!(preview.theirs.contains(ABSENT_TEXT));
        assert!(preview.selected.contains("chunk-001"));
        assert!(preview.selected.contains("ours-chunk"));
    }

    #[test]
    fn rejects_unknown_chunk_or_reference_and_computes_non_overlapping_columns() {
        let context = sample_context();
        assert!(build_three_pane_preview(&context, None, Some("missing")).is_err());
        assert!(build_three_pane_preview(&context, Some("missing"), None).is_err());

        let cols = three_pane_columns(908, 4);
        assert_eq!(cols, [(0, 300), (304, 300), (608, 300)]);
        assert_eq!(cols[2].0 + cols[2].1, 908);
        assert_eq!(three_pane_columns(0, 4), [(0, 0), (4, 0), (8, 0)]);
    }
}
