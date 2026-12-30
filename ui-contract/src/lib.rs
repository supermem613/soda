//! Owned review display contracts shared by the safe core and UI adapters (native Windows and TUI).

mod conflict_draft;
mod conflict_preview;
mod diff_layout;
mod find_in_file;
mod inline_comments;
mod reviewed;

pub use conflict_draft::{encode_manual_edit_bytes, ConflictDraft};
pub use conflict_preview::{build_three_pane_preview, three_pane_columns, ThreePanePreview};
pub use diff_layout::{
    file_title, fold_label, rows as layout_rows, tokens as syntax_tokens, whitespace_comparison,
    word_highlights, ChangeBand, Overview, SyntaxKind, Token, VisualRow, CONTEXT_HEIGHT,
    CONTEXT_RADIUS, CONTEXT_TEXT_LEFT, DOCUMENT_PADDING, EDGE_WIDTH, GUTTER_WIDTH, OVERVIEW_BOTTOM,
    OVERVIEW_GUTTER, OVERVIEW_LEFT, OVERVIEW_MIN_MARK, OVERVIEW_TOP, OVERVIEW_WIDTH, ROW_HEIGHT,
    SIGN_WIDTH, SPLIT_GUTTER_WIDTH, TEXT_PADDING,
};
pub use find_in_file::{find_line_matches, find_matches_in_file, FindMatch, FindState};
pub use inline_comments::{
    anchor_inline_threads, copy_all_badge_text, find_chunk_span_at_row, find_visual_row_for_line,
    format_range_label, format_thread_anchor, ChunkRevertSpan,
};
pub use reviewed::{
    ReviewedDiffOptions, ReviewedKey, ReviewedTracker, SourceIdentity as ContractSourceIdentity,
};

use std::fmt;

/// Scope of a sidequest source in the native and terminal review pickers.
pub const SIDEQUEST_REVIEW_DETAIL: &str = "Committed + working changes (read-only)";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeSourceEntry {
    pub id: String,
    pub label: String,
    pub author: Option<String>,
    pub date: Option<String>,
}

impl NativeSourceEntry {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            author: None,
            date: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeNoteSide {
    Old,
    New,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeNoteRange {
    pub side: NativeNoteSide,
    pub start_line: u64,
    pub end_line: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NativeContextAction {
    Blame {
        old: bool,
    },
    Notes,
    PostNote {
        body: String,
        line: Option<u64>,
    },
    PostRangeNote {
        body: String,
        range: NativeNoteRange,
    },
    Reply {
        thread: String,
        body: String,
    },
    ResolveThread {
        thread: String,
        message: Option<String>,
    },
    AbandonThread {
        thread: String,
        reason: Option<String>,
    },
    ReleaseThread {
        thread: String,
        reason: Option<String>,
    },
    CopyAllNotes,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeInlineMessage {
    pub actor: String,
    pub body: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeInlineThread {
    pub id: String,
    pub file: String,
    pub side: NativeNoteSide,
    pub start_line: u64,
    pub end_line: u64,
    pub resolved: bool,
    pub messages: Vec<NativeInlineMessage>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NativeInlineNotesSnapshot {
    pub inline_threads: Vec<NativeInlineThread>,
    pub open_note_count: usize,
    pub file_open_counts: Vec<(String, usize)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeContextView {
    pub text: String,
    pub threads: Vec<(String, String)>,
    pub clipboard_text: Option<String>,
    pub inline_threads: Vec<NativeInlineThread>,
    pub open_note_count: usize,
    pub file_open_counts: Vec<(String, usize)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeAgentTarget {
    pub file: String,
    pub source_id: Option<String>,
    pub generation: Option<String>,
    pub line: Option<u64>,
    pub hunk_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NativeAgentOperation {
    Show,
    Navigate {
        command_id: String,
        actor: String,
    },
    Note {
        body: String,
        thread: Option<String>,
        actor: Option<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeAgentRequest {
    pub target: NativeAgentTarget,
    pub operation: NativeAgentOperation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeStagedPick {
    Ours,
    Theirs,
    Base,
    BothOursFirst,
    BothTheirsFirst,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NativeConflictSegment {
    Stable {
        text: String,
    },
    Conflict {
        id: String,
        ordinal: u64,
        base: Option<String>,
        ours: Option<String>,
        theirs: Option<String>,
        decided: Option<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeStagedConflictGuard {
    pub conflict_fingerprint: String,
    pub decisions_fingerprint: String,
    pub expected_worktree_sha256: Option<String>,
    pub expected_unresolved_chunks: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeStagedConflict {
    pub guard: NativeStagedConflictGuard,
    pub segments: Vec<NativeConflictSegment>,
    pub whole_file_ours: Option<Vec<u8>>,
    pub whole_file_theirs: Option<Vec<u8>>,
    pub whole_file_base: Option<Vec<u8>>,
    pub editable_utf8: bool,
    pub has_utf8_bom: bool,
    pub line_ending: String,
    pub non_utf8_reason: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeMergeTransaction {
    pub id: String,
    pub origin: String,
    pub target_ref: String,
    pub remaining_conflicts: usize,
    pub can_continue: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NativeFileAction {
    Inspect,
    Assign {
        changelist: String,
        files: Vec<String>,
    },
    Chunk {
        changelist: String,
        line: u64,
    },
    Revert,
    RevertChunk {
        old_start: usize,
        old_end: usize,
        new_start: usize,
        new_end: usize,
    },
    RevertChangelist,
    SubmitChangelist,
    ResolveFile {
        reference: String,
    },
    ResolveChunk {
        reference: String,
        chunk: String,
    },
    ApplyStagedResolution {
        guard: NativeStagedConflictGuard,
        resolved_bytes: Option<Vec<u8>>,
        resolved_chunks: Vec<String>,
        provenance: String,
    },
    ContinueMerge {
        transaction_id: String,
    },
    AbortMerge {
        transaction_id: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeAssignableFile {
    pub path: String,
    pub changelist: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeActionContext {
    pub revision: String,
    pub file: String,
    pub changelist: String,
    pub old_content: String,
    pub new_content: String,
    pub changelist_files: Vec<String>,
    pub available_changelists: Vec<String>,
    pub assignable_files: Vec<NativeAssignableFile>,
    pub merge_references: Vec<NativeMergeSide>,
    pub merge_chunks: Vec<NativeMergeChunk>,
    pub staged_conflict: Option<Box<NativeStagedConflict>>,
    pub merge_transaction: Option<Box<NativeMergeTransaction>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeMergeSide {
    pub reference: String,
    pub label: String,
    pub content: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeMergeChunk {
    pub id: String,
    pub ordinal: u64,
    pub sides: Vec<NativeMergeSide>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeMergeAvailability {
    pub file: String,
    pub changelist: String,
    pub has_unresolved_chunks: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NativeActionResult {
    Available(Box<NativeActionContext>),
    Applied(String),
    AppliedRefreshError(String),
    Refused(String),
    Failed(String),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Utf8Offset(pub usize);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Utf16Offset(pub usize);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextPositionError {
    InvalidUtf8Boundary(Utf8Offset),
    InvalidUtf16Boundary(Utf16Offset),
}

impl fmt::Display for TextPositionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8Boundary(offset) => {
                write!(
                    formatter,
                    "invalid UTF-8 text boundary at byte {}",
                    offset.0
                )
            }
            Self::InvalidUtf16Boundary(offset) => {
                write!(
                    formatter,
                    "invalid UTF-16 text boundary at code unit {}",
                    offset.0
                )
            }
        }
    }
}

impl std::error::Error for TextPositionError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowKind {
    Context,
    Delete,
    Insert,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceLine {
    pub number: usize,
    pub start: Utf8Offset,
    pub end: Utf8Offset,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DisplayRow {
    pub kind: RowKind,
    pub old: Option<SourceLine>,
    pub new: Option<SourceLine>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextFile {
    pub path: String,
    pub status: Option<FileStatus>,
    /// An explicit read-only non-source presentation. Never copied as source.
    pub notice: Option<String>,
    pub old: TextSnapshot,
    pub new: TextSnapshot,
    pub rows: Vec<DisplayRow>,
}

impl TextFile {
    pub fn normalized_path(&self) -> String {
        self.path.replace('\\', "/")
    }

    pub fn change_status(&self) -> FileStatus {
        if let Some(status) = self.status {
            return status;
        }
        if self.old.text().is_empty() && !self.new.text().is_empty() {
            FileStatus::Added
        } else if self.new.text().is_empty() && !self.old.text().is_empty() {
            FileStatus::Deleted
        } else {
            FileStatus::Modified
        }
    }

    pub fn change_rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows.iter().enumerate().filter_map(|(index, row)| {
            (row.kind != RowKind::Context
                && (index == 0 || self.rows[index - 1].kind == RowKind::Context))
                .then_some(index)
        })
    }

    pub fn validate_rows(&self) -> Result<(), TextPositionError> {
        for row in &self.rows {
            if let Some(line) = row.old {
                self.old.slice(line.start, line.end)?;
            }
            if let Some(line) = row.new {
                self.new.slice(line.start, line.end)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextSnapshot {
    text: String,
    utf16: Vec<u16>,
    boundaries: Vec<(Utf8Offset, Utf16Offset)>,
}

impl TextSnapshot {
    pub fn new(text: String) -> Self {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let mut boundaries = Vec::new();
        let mut utf16_position = 0;
        for (utf8_position, character) in text.char_indices() {
            boundaries.push((Utf8Offset(utf8_position), Utf16Offset(utf16_position)));
            utf16_position += character.len_utf16();
        }
        boundaries.push((Utf8Offset(text.len()), Utf16Offset(utf16_position)));
        Self {
            text,
            utf16,
            boundaries,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn slice(&self, start: Utf8Offset, end: Utf8Offset) -> Result<&str, TextPositionError> {
        if start.0 > end.0 || !self.text.is_char_boundary(start.0) {
            return Err(TextPositionError::InvalidUtf8Boundary(start));
        }
        if !self.text.is_char_boundary(end.0) {
            return Err(TextPositionError::InvalidUtf8Boundary(end));
        }
        self.text
            .get(start.0..end.0)
            .ok_or(TextPositionError::InvalidUtf8Boundary(end))
    }

    pub fn utf16(&self) -> &[u16] {
        &self.utf16
    }

    pub fn to_utf16(&self, offset: Utf8Offset) -> Result<Utf16Offset, TextPositionError> {
        self.boundaries
            .binary_search_by_key(&offset, |boundary| boundary.0)
            .map(|index| self.boundaries[index].1)
            .map_err(|_| TextPositionError::InvalidUtf8Boundary(offset))
    }

    pub fn to_utf8(&self, offset: Utf16Offset) -> Result<Utf8Offset, TextPositionError> {
        self.boundaries
            .binary_search_by_key(&offset, |boundary| boundary.1)
            .map(|index| self.boundaries[index].0)
            .map_err(|_| TextPositionError::InvalidUtf16Boundary(offset))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewerAdopt {
    pub generation: u64,
    pub loading: bool,
    pub error: Option<String>,
    pub files: Vec<TextFile>,
    pub selected: usize,
    pub destination_line: Option<u64>,
    pub navigation_command_id: Option<String>,
    pub active_file_identity: Option<(String, String)>,
    pub file_identities: Vec<(String, String)>,
}

impl ViewerAdopt {
    pub fn accept(self, expected: u64) -> Option<Self> {
        (self.generation == expected).then_some(self)
    }

    pub fn with_identities(
        mut self,
        active_file_identity: Option<(String, String)>,
        file_identities: Vec<(String, String)>,
    ) -> Result<Self, String> {
        if file_identities.len() != self.files.len() {
            return Err(format!(
                "soda: live native vdiff adopt file identities ({}) do not match files ({}).",
                file_identities.len(),
                self.files.len()
            ));
        }
        self.active_file_identity = active_file_identity;
        self.file_identities = file_identities;
        Ok(self)
    }

    pub fn with_refresh_loading(
        mut self,
        selected: usize,
        generation: u64,
    ) -> Result<Self, String> {
        let path = self
            .files
            .get(selected)
            .map(|file| file.path.clone())
            .ok_or_else(|| format!("soda: native vdiff has no open file at {selected}."))?;
        self.files[selected].notice = Some(format!("Loading — {path}"));
        self.generation = generation;
        self.loading = true;
        self.error = None;
        self.selected = selected;
        self.destination_line = None;
        self.navigation_command_id = None;
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::{TextFile, TextPositionError, TextSnapshot, Utf16Offset, Utf8Offset, ViewerAdopt};

    #[test]
    fn preserves_exact_owned_text_and_document_extents() {
        let text = "a\0\t\r\ne\u{301}😀אב\n";
        let snapshot = TextSnapshot::new(text.to_owned());
        assert_eq!(snapshot.text(), text);
        assert_eq!(
            snapshot.utf16(),
            &[97, 0, 9, 13, 10, 101, 769, 0xd83d, 0xde00, 0x05d0, 0x05d1, 10]
        );
        assert_eq!(snapshot.to_utf16(Utf8Offset(0)), Ok(Utf16Offset(0)));
        assert_eq!(snapshot.to_utf8(Utf16Offset(12)), Ok(Utf8Offset(17)));
        let empty = TextSnapshot::new(String::new());
        assert_eq!(empty.text(), "");
        assert_eq!(empty.utf16(), &[]);
        assert_eq!(empty.to_utf8(Utf16Offset(0)), Ok(Utf8Offset(0)));
    }

    #[test]
    fn maps_every_scalar_boundary_without_normalizing_source_text() {
        let snapshot = TextSnapshot::new("a\0\t\r\ne\u{301}😀אב\n".to_owned());
        let expected = [
            (0, 0),
            (1, 1),
            (2, 2),
            (3, 3),
            (4, 4),
            (5, 5),
            (6, 6),
            (8, 7),
            (12, 9),
            (14, 10),
            (16, 11),
            (17, 12),
        ];
        for (utf8, utf16) in expected {
            assert_eq!(snapshot.to_utf16(Utf8Offset(utf8)), Ok(Utf16Offset(utf16)));
            assert_eq!(snapshot.to_utf8(Utf16Offset(utf16)), Ok(Utf8Offset(utf8)));
        }
    }

    #[test]
    fn reports_invalid_positions_instead_of_rounding_to_another_character() {
        let snapshot = TextSnapshot::new("😀".to_owned());
        assert_eq!(
            snapshot.to_utf8(Utf16Offset(1)),
            Err(TextPositionError::InvalidUtf16Boundary(Utf16Offset(1)))
        );
        assert_eq!(
            snapshot.to_utf16(Utf8Offset(1)),
            Err(TextPositionError::InvalidUtf8Boundary(Utf8Offset(1)))
        );
        assert_eq!(
            snapshot.to_utf8(Utf16Offset(3)),
            Err(TextPositionError::InvalidUtf16Boundary(Utf16Offset(3)))
        );
        assert_eq!(
            snapshot.to_utf16(Utf8Offset(5)),
            Err(TextPositionError::InvalidUtf8Boundary(Utf8Offset(5)))
        );
    }

    #[test]
    fn adopt_keeps_matching_generation_and_rejects_stale() {
        let current = ViewerAdopt {
            generation: 4,
            loading: false,
            error: None,
            files: Vec::new(),
            selected: 0,
            destination_line: None,
            navigation_command_id: None,
            active_file_identity: None,
            file_identities: Vec::new(),
        };
        assert_eq!(
            current.clone().accept(4).map(|adopt| adopt.generation),
            Some(4)
        );
        assert_eq!(current.accept(3), None);
    }

    #[test]
    fn refresh_loading_keeps_confirmed_body_and_identity() {
        let old = TextSnapshot::new(String::new());
        let new = TextSnapshot::new(String::new());
        let file = TextFile {
            path: "empty.txt".to_owned(),
            status: None,
            notice: None,
            old,
            new,
            rows: Vec::new(),
        };
        let confirmed = ViewerAdopt {
            generation: 2,
            loading: false,
            error: None,
            files: vec![file],
            selected: 0,
            destination_line: None,
            navigation_command_id: None,
            active_file_identity: None,
            file_identities: Vec::new(),
        }
        .with_identities(
            Some(("empty.txt".to_owned(), "default".to_owned())),
            vec![("empty.txt".to_owned(), "default".to_owned())],
        )
        .expect("confirmed refresh identity");
        let loading = confirmed
            .clone()
            .with_refresh_loading(0, 3)
            .expect("production refresh loading");
        assert_eq!(loading.generation, 3);
        assert!(loading.loading);
        assert_eq!(loading.error, None);
        assert_eq!(loading.selected, 0);
        assert_eq!(loading.destination_line, None);
        assert_eq!(loading.navigation_command_id, None);
        assert_eq!(
            loading.files[0].notice.as_deref(),
            Some("Loading — empty.txt")
        );
        assert_eq!(loading.files[0].old.text(), "");
        assert_eq!(loading.files[0].new.text(), "");
        assert_eq!(loading.files[0].old.text(), confirmed.files[0].old.text());
        assert_eq!(loading.files[0].new.text(), confirmed.files[0].new.text());
        assert_eq!(loading.files[0].rows, confirmed.files[0].rows);
        assert_eq!(loading.active_file_identity, confirmed.active_file_identity);
        assert_eq!(loading.file_identities, confirmed.file_identities);
        assert_eq!(
            confirmed.clone().with_refresh_loading(1, 3).unwrap_err(),
            "soda: native vdiff has no open file at 1."
        );
    }
}
