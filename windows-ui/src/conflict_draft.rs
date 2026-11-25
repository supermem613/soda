//! Local staged conflict draft with pre-Apply undo, explicit Apply, and stale/dirty guards.

use std::collections::BTreeMap;

use soda_ui_contract::{
    NativeConflictSegment, NativeFileAction, NativeStagedConflict, NativeStagedConflictGuard,
    NativeStagedPick,
};

#[derive(Clone, Debug, Eq, PartialEq)]
struct ConflictDraftSnapshot {
    whole_file_pick: Option<NativeStagedPick>,
    chunk_picks: BTreeMap<String, NativeStagedPick>,
    manual_override: Option<Vec<u8>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConflictDraft {
    pub file: String,
    pub changelist: String,
    pub revision: String,
    pub staged: NativeStagedConflict,
    whole_file_pick: Option<NativeStagedPick>,
    chunk_picks: BTreeMap<String, NativeStagedPick>,
    manual_override: Option<Vec<u8>>,
    manual_editing: bool,
    manual_editor_modified: bool,
    undo_stack: Vec<ConflictDraftSnapshot>,
}

fn contains_conflict_marker_bytes(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    bytes.split(|&byte| byte == b'\n').any(|raw_line| {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        let prefix = |marker: u8| {
            let count = line.iter().take_while(|&&byte| byte == marker).count();
            count >= 7 && line.get(count).is_none_or(|&byte| byte == b' ')
        };
        prefix(b'<') || prefix(b'=') || prefix(b'>')
    })
}

fn join_both_bytes(first: Option<&[u8]>, second: Option<&[u8]>, crlf: bool) -> Option<Vec<u8>> {
    match (first, second) {
        (None, None) => None,
        (Some(a), None) => Some(a.to_vec()),
        (None, Some(b)) => Some(b.to_vec()),
        (Some(a), Some(b)) => {
            let mut out = Vec::with_capacity(a.len() + b.len() + 2);
            out.extend_from_slice(a);
            if !out.is_empty() && !out.ends_with(b"\n") && !b.is_empty() {
                if crlf {
                    out.extend_from_slice(b"\r\n");
                } else {
                    out.push(b'\n');
                }
            }
            out.extend_from_slice(b);
            Some(out)
        }
    }
}

fn join_both_text(first: Option<&str>, second: Option<&str>, crlf: bool) -> String {
    match (first, second) {
        (None, None) => String::new(),
        (Some(a), None) => a.to_owned(),
        (None, Some(b)) => b.to_owned(),
        (Some(a), Some(b)) => {
            let mut out = String::with_capacity(a.len() + b.len() + 2);
            out.push_str(a);
            if !out.is_empty() && !out.ends_with('\n') && !b.is_empty() {
                out.push_str(if crlf { "\r\n" } else { "\n" });
            }
            out.push_str(b);
            out
        }
    }
}

fn pick_label(pick: NativeStagedPick) -> &'static str {
    match pick {
        NativeStagedPick::Ours => "Ours",
        NativeStagedPick::Theirs => "Theirs",
        NativeStagedPick::Base => "Base",
        NativeStagedPick::BothOursFirst => "Both (Ours then Theirs)",
        NativeStagedPick::BothTheirsFirst => "Both (Theirs then Ours)",
    }
}

/// Encodes Win32 EDIT control text back into exact file bytes honoring the
/// conflict's detected LF/CRLF line endings and UTF-8 BOM.
pub fn encode_manual_edit_bytes(
    editor_text: &str,
    line_ending: &str,
    has_utf8_bom: bool,
) -> Vec<u8> {
    let stripped = editor_text.strip_prefix('\u{FEFF}').unwrap_or(editor_text);
    let mut normalized = String::with_capacity(stripped.len());
    let mut chars = stripped.chars().peekable();
    let target_eol = if line_ending == "CRLF" { "\r\n" } else { "\n" };
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            normalized.push_str(target_eol);
        } else if ch == '\n' {
            normalized.push_str(target_eol);
        } else {
            normalized.push(ch);
        }
    }
    let mut bytes = Vec::with_capacity(normalized.len() + if has_utf8_bom { 3 } else { 0 });
    if has_utf8_bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    bytes.extend_from_slice(normalized.as_bytes());
    bytes
}

fn bytes_have_mixed_line_endings(bytes: &[u8]) -> bool {
    let mut crlf = false;
    let mut lf = false;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            if index > 0 && bytes[index - 1] == b'\r' {
                crlf = true;
            } else {
                lf = true;
            }
        }
    }
    crlf && lf
}

fn to_win32_editor_text(bytes: &[u8]) -> Result<String, String> {
    if bytes_have_mixed_line_endings(bytes) {
        return Err(
            "Mixed CRLF/LF line endings cannot be safely edited in the native editor; use staged picks instead."
                .to_owned(),
        );
    }
    let raw = std::str::from_utf8(bytes)
        .map_err(|_| "Conflict content is not valid UTF-8 for manual editing.".to_owned())?;
    let stripped = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let mut out = String::with_capacity(stripped.len());
    let mut chars = stripped.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            out.push_str("\r\n");
        } else if ch == '\n' {
            out.push_str("\r\n");
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

impl ConflictDraft {
    pub fn new(
        file: String,
        changelist: String,
        revision: String,
        staged: NativeStagedConflict,
    ) -> Self {
        Self {
            file,
            changelist,
            revision,
            staged,
            whole_file_pick: None,
            chunk_picks: BTreeMap::new(),
            manual_override: None,
            manual_editing: false,
            manual_editor_modified: false,
            undo_stack: Vec::new(),
        }
    }

    fn push_undo(&mut self) {
        self.undo_stack.push(ConflictDraftSnapshot {
            whole_file_pick: self.whole_file_pick,
            chunk_picks: self.chunk_picks.clone(),
            manual_override: self.manual_override.clone(),
        });
    }

    pub fn is_dirty(&self) -> bool {
        self.whole_file_pick.is_some()
            || !self.chunk_picks.is_empty()
            || self.manual_override.is_some()
            || self.manual_editor_modified
    }

    pub fn is_manual_editing(&self) -> bool {
        self.manual_editing
    }

    pub fn mark_editor_modified(&mut self) {
        if self.manual_editing {
            self.manual_editor_modified = true;
        }
    }

    pub fn can_manual_edit(&self) -> Result<(), String> {
        if !self.staged.editable_utf8 {
            return Err(self
                .staged
                .non_utf8_reason
                .clone()
                .unwrap_or_else(|| "Binary or non-UTF-8 conflict cannot be manually edited.".to_owned()));
        }
        if self.staged.line_ending == "MIXED" {
            return Err(
                "Mixed CRLF/LF line endings cannot be safely edited in the native editor; use staged picks instead."
                    .to_owned(),
            );
        }
        Ok(())
    }

    pub fn begin_manual_edit(&mut self) -> Result<String, String> {
        self.can_manual_edit()?;
        let seed_bytes = if let Some(manual) = &self.manual_override {
            manual.clone()
        } else if self.is_complete() {
            self.resolve_bytes_and_provenance()?
                .0
                .unwrap_or_default()
        } else if let Some(ours) = &self.staged.whole_file_ours {
            ours.clone()
        } else if let Some(theirs) = &self.staged.whole_file_theirs {
            theirs.clone()
        } else {
            self.staged.whole_file_base.clone().unwrap_or_default()
        };
        let editor_text = to_win32_editor_text(&seed_bytes)?;
        self.manual_editing = true;
        self.manual_editor_modified = false;
        Ok(editor_text)
    }

    pub fn stage_manual_edit(&mut self, editor_text: &str) -> Result<String, String> {
        self.can_manual_edit()?;
        let bytes = encode_manual_edit_bytes(
            editor_text,
            &self.staged.line_ending,
            self.staged.has_utf8_bom,
        );
        if self.manual_override.as_deref() != Some(bytes.as_slice()) {
            self.push_undo();
            self.manual_override = Some(bytes);
        }
        self.manual_editing = false;
        self.manual_editor_modified = false;
        Ok(format!(
            "Staged manual edit for {} ({}{}; press Apply to save).",
            self.file,
            self.staged.line_ending,
            if self.staged.has_utf8_bom {
                " + UTF-8 BOM"
            } else {
                ""
            }
        ))
    }

    pub fn finalize_after_apply(&mut self) {
        // Undo history and local staging end at Apply; no post-Apply rollback.
        self.whole_file_pick = None;
        self.chunk_picks.clear();
        self.manual_override = None;
        self.manual_editing = false;
        self.manual_editor_modified = false;
        self.undo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn is_stale(
        &self,
        current_revision: &str,
        current_guard: Option<&NativeStagedConflictGuard>,
    ) -> bool {
        self.revision != current_revision || current_guard != Some(&self.staged.guard)
    }

    pub fn dirty_close_warning(&self) -> Option<String> {
        self.is_dirty().then(|| {
            format!(
                "Unsaved staged conflict resolution for {} [{}]. Discard local draft changes?",
                self.file, self.changelist
            )
        })
    }

    pub fn stage_whole_file(&mut self, pick: NativeStagedPick) -> Result<String, String> {
        if matches!(
            pick,
            NativeStagedPick::BothOursFirst | NativeStagedPick::BothTheirsFirst
        ) && !self.staged.editable_utf8
        {
            return Err(self
                .staged
                .non_utf8_reason
                .clone()
                .unwrap_or_else(|| "Take Both requires UTF-8 text conflict sources.".to_owned()));
        }
        self.push_undo();
        self.whole_file_pick = Some(pick);
        self.chunk_picks.clear();
        self.manual_override = None;
        self.manual_editing = false;
        self.manual_editor_modified = false;
        Ok(format!(
            "Staged whole-file {} locally (not written yet; press Apply to save).",
            pick_label(pick)
        ))
    }

    pub fn stage_chunk(&mut self, chunk_id: &str, pick: NativeStagedPick) -> Result<String, String> {
        if !self.staged.editable_utf8 {
            return Err(self
                .staged
                .non_utf8_reason
                .clone()
                .unwrap_or_else(|| "Per-chunk staging requires UTF-8 text conflict sources.".to_owned()));
        }
        if !self
            .staged
            .guard
            .expected_unresolved_chunks
            .iter()
            .any(|id| id == chunk_id)
        {
            return Err(format!(
                "Chunk [{chunk_id}] is not an unresolved conflict chunk in {}.",
                self.file
            ));
        }
        self.push_undo();
        self.whole_file_pick = None;
        self.manual_override = None;
        self.manual_editing = false;
        self.manual_editor_modified = false;
        self.chunk_picks.insert(chunk_id.to_owned(), pick);
        let remaining = self.unresolved_chunk_ids().len();
        if remaining == 0 {
            Ok(format!(
                "Staged chunk [{chunk_id}] as {}. All chunks resolved locally; press Apply to save.",
                pick_label(pick)
            ))
        } else {
            Ok(format!(
                "Staged chunk [{chunk_id}] as {}. {remaining} unresolved chunk(s) remain.",
                pick_label(pick)
            ))
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo_stack.pop() else {
            return false;
        };
        self.whole_file_pick = snapshot.whole_file_pick;
        self.chunk_picks = snapshot.chunk_picks;
        self.manual_override = snapshot.manual_override;
        self.manual_editing = false;
        self.manual_editor_modified = false;
        true
    }

    pub fn discard(&mut self) {
        self.whole_file_pick = None;
        self.chunk_picks.clear();
        self.manual_override = None;
        self.manual_editing = false;
        self.manual_editor_modified = false;
        self.undo_stack.clear();
    }

    pub fn unresolved_chunk_ids(&self) -> Vec<String> {
        if self.whole_file_pick.is_some() || self.manual_override.is_some() {
            return Vec::new();
        }
        self.staged
            .guard
            .expected_unresolved_chunks
            .iter()
            .filter(|id| !self.chunk_picks.contains_key(id.as_str()))
            .cloned()
            .collect()
    }

    pub fn resolved_chunk_ids(&self) -> Vec<String> {
        if self.whole_file_pick.is_some() || self.manual_override.is_some() {
            return self.staged.guard.expected_unresolved_chunks.clone();
        }
        self.staged
            .guard
            .expected_unresolved_chunks
            .iter()
            .filter(|id| self.chunk_picks.contains_key(id.as_str()))
            .cloned()
            .collect()
    }

    pub fn is_complete(&self) -> bool {
        self.is_dirty() && self.unresolved_chunk_ids().is_empty()
    }

    fn resolve_bytes_and_provenance(&self) -> Result<(Option<Vec<u8>>, String), String> {
        if let Some(manual) = &self.manual_override {
            return Ok((Some(manual.clone()), "staged-manual-edit".to_owned()));
        }
        let crlf = self.staged.line_ending == "CRLF";
        if let Some(pick) = self.whole_file_pick {
            let bytes = match pick {
                NativeStagedPick::Ours => self.staged.whole_file_ours.clone(),
                NativeStagedPick::Theirs => self.staged.whole_file_theirs.clone(),
                NativeStagedPick::Base => self.staged.whole_file_base.clone(),
                NativeStagedPick::BothOursFirst => join_both_bytes(
                    self.staged.whole_file_ours.as_deref(),
                    self.staged.whole_file_theirs.as_deref(),
                    crlf,
                ),
                NativeStagedPick::BothTheirsFirst => join_both_bytes(
                    self.staged.whole_file_theirs.as_deref(),
                    self.staged.whole_file_ours.as_deref(),
                    crlf,
                ),
            };
            let provenance = match pick {
                NativeStagedPick::Ours => "staged-whole-ours",
                NativeStagedPick::Theirs => "staged-whole-theirs",
                NativeStagedPick::Base => "staged-whole-base",
                NativeStagedPick::BothOursFirst => "staged-whole-both-ours-first",
                NativeStagedPick::BothTheirsFirst => "staged-whole-both-theirs-first",
            };
            return Ok((bytes, provenance.to_owned()));
        }

        let remaining = self.unresolved_chunk_ids();
        if !remaining.is_empty() {
            return Err(format!(
                "Staged resolution for {} is incomplete; unresolved chunks remain: {}",
                self.file,
                remaining.join(", ")
            ));
        }
        if !self.staged.editable_utf8 {
            return Err(self
                .staged
                .non_utf8_reason
                .clone()
                .unwrap_or_else(|| "Conflict content cannot be assembled as UTF-8 text.".to_owned()));
        }

        let mut out = String::new();
        let mut deleted_file = false;
        let single_conflict_segment = self.staged.segments.len() == 1
            && matches!(
                self.staged.segments.first(),
                Some(NativeConflictSegment::Conflict { .. })
            );
        for segment in &self.staged.segments {
            match segment {
                NativeConflictSegment::Stable { text } => out.push_str(text),
                NativeConflictSegment::Conflict {
                    id,
                    base,
                    ours,
                    theirs,
                    decided,
                    ..
                } => {
                    if let Some(decided_text) = decided {
                        out.push_str(decided_text);
                        continue;
                    }
                    let Some(&pick) = self.chunk_picks.get(id.as_str()) else {
                        return Err(format!(
                            "Staged resolution for {} is incomplete; unresolved chunk: {id}",
                            self.file
                        ));
                    };
                    match pick {
                        NativeStagedPick::Ours => match ours {
                            Some(text) => out.push_str(text),
                            None if single_conflict_segment => deleted_file = true,
                            None => {}
                        },
                        NativeStagedPick::Theirs => match theirs {
                            Some(text) => out.push_str(text),
                            None if single_conflict_segment => deleted_file = true,
                            None => {}
                        },
                        NativeStagedPick::Base => match base {
                            Some(text) => out.push_str(text),
                            None if single_conflict_segment => deleted_file = true,
                            None => {}
                        },
                        NativeStagedPick::BothOursFirst => {
                            out.push_str(&join_both_text(ours.as_deref(), theirs.as_deref(), crlf));
                        }
                        NativeStagedPick::BothTheirsFirst => {
                            out.push_str(&join_both_text(theirs.as_deref(), ours.as_deref(), crlf));
                        }
                    }
                }
            }
        }
        if deleted_file {
            Ok((None, "staged-chunks-delete".to_owned()))
        } else {
            Ok((Some(out.into_bytes()), "staged-chunks".to_owned()))
        }
    }

    pub fn render_preview(&self) -> String {
        let total = self.staged.guard.expected_unresolved_chunks.len();
        let resolved = self.resolved_chunk_ids().len();
        let header = if let Some(pick) = self.whole_file_pick {
            format!(
                "{} — Staged draft: whole-file {} (unsaved; press Apply to write)",
                self.file,
                pick_label(pick)
            )
        } else if self.manual_override.is_some() {
            format!(
                "{} — Staged draft: manual edit (unsaved; press Apply to write)",
                self.file
            )
        } else {
            let readiness = if self.is_complete() {
                "ready; press Apply to save"
            } else {
                "incomplete; pick remaining chunks before Apply"
            };
            format!(
                "{} — Staged draft: {resolved}/{total} chunks picked ({readiness})",
                self.file
            )
        };

        if let Some(manual) = &self.manual_override {
            let body = String::from_utf8_lossy(manual);
            return format!("{header}\r\n\r\n{body}");
        }
        if let Some(pick) = self.whole_file_pick {
            let crlf = self.staged.line_ending == "CRLF";
            let bytes = match pick {
                NativeStagedPick::Ours => self.staged.whole_file_ours.clone(),
                NativeStagedPick::Theirs => self.staged.whole_file_theirs.clone(),
                NativeStagedPick::Base => self.staged.whole_file_base.clone(),
                NativeStagedPick::BothOursFirst => join_both_bytes(
                    self.staged.whole_file_ours.as_deref(),
                    self.staged.whole_file_theirs.as_deref(),
                    crlf,
                ),
                NativeStagedPick::BothTheirsFirst => join_both_bytes(
                    self.staged.whole_file_theirs.as_deref(),
                    self.staged.whole_file_ours.as_deref(),
                    crlf,
                ),
            };
            let body = match bytes {
                Some(bytes) if self.staged.editable_utf8 => {
                    String::from_utf8_lossy(&bytes).into_owned()
                }
                Some(bytes) => format!("(Binary whole-file result: {} bytes)", bytes.len()),
                None => "(File will be deleted on Apply.)".to_owned(),
            };
            return format!("{header}\r\n\r\n{body}");
        }

        let crlf = self.staged.line_ending == "CRLF";
        let mut body = String::new();
        for segment in &self.staged.segments {
            match segment {
                NativeConflictSegment::Stable { text } => body.push_str(text),
                NativeConflictSegment::Conflict {
                    id,
                    base,
                    ours,
                    theirs,
                    decided,
                    ..
                } => {
                    if let Some(text) = decided {
                        body.push_str(text);
                    } else if let Some(&pick) = self.chunk_picks.get(id.as_str()) {
                        match pick {
                            NativeStagedPick::Ours => {
                                if let Some(text) = ours {
                                    body.push_str(text);
                                }
                            }
                            NativeStagedPick::Theirs => {
                                if let Some(text) = theirs {
                                    body.push_str(text);
                                }
                            }
                            NativeStagedPick::Base => {
                                if let Some(text) = base {
                                    body.push_str(text);
                                }
                            }
                            NativeStagedPick::BothOursFirst => {
                                body.push_str(&join_both_text(
                                    ours.as_deref(),
                                    theirs.as_deref(),
                                    crlf,
                                ));
                            }
                            NativeStagedPick::BothTheirsFirst => {
                                body.push_str(&join_both_text(
                                    theirs.as_deref(),
                                    ours.as_deref(),
                                    crlf,
                                ));
                            }
                        }
                    } else {
                        body.push_str(&format!("[UNRESOLVED CHUNK {id}]\n"));
                    }
                }
            }
        }
        format!("{header}\r\n\r\n{body}")
    }

    pub fn build_apply_action(
        &self,
        current_revision: &str,
        current_guard: Option<&NativeStagedConflictGuard>,
    ) -> Result<NativeFileAction, String> {
        if self.is_stale(current_revision, current_guard) {
            return Err(
                "Staged conflict draft is stale; discard or refresh and re-stage before applying."
                    .to_owned(),
            );
        }
        if !self.is_dirty() {
            return Err("Stage a conflict pick before applying.".to_owned());
        }
        let (resolved_bytes, provenance) = self.resolve_bytes_and_provenance()?;
        if resolved_bytes
            .as_deref()
            .is_some_and(contains_conflict_marker_bytes)
        {
            return Err(format!(
                "Conflict markers remain in staged resolution for {}.",
                self.file
            ));
        }
        Ok(NativeFileAction::ApplyStagedResolution {
            guard: self.staged.guard.clone(),
            resolved_bytes,
            resolved_chunks: self.resolved_chunk_ids(),
            provenance,
        })
    }
}

#[cfg(test)]
mod tests {
    use soda_ui_contract::{
        NativeConflictSegment, NativeFileAction, NativeStagedConflict, NativeStagedConflictGuard,
        NativeStagedPick,
    };

    use super::ConflictDraft;

    fn sample_staged() -> NativeStagedConflict {
        NativeStagedConflict {
            guard: NativeStagedConflictGuard {
                conflict_fingerprint: "fp-1".to_owned(),
                decisions_fingerprint: "dec-0".to_owned(),
                expected_worktree_sha256: Some("wt-sha-1".to_owned()),
                expected_unresolved_chunks: vec!["chunk-a".to_owned(), "chunk-b".to_owned()],
            },
            segments: vec![
                NativeConflictSegment::Stable {
                    text: "header\n".to_owned(),
                },
                NativeConflictSegment::Conflict {
                    id: "chunk-a".to_owned(),
                    ordinal: 0,
                    base: Some("base-a\n".to_owned()),
                    ours: Some("ours-a\n".to_owned()),
                    theirs: Some("theirs-a\n".to_owned()),
                    decided: None,
                },
                NativeConflictSegment::Stable {
                    text: "middle\n".to_owned(),
                },
                NativeConflictSegment::Conflict {
                    id: "chunk-b".to_owned(),
                    ordinal: 1,
                    base: Some("base-b\n".to_owned()),
                    ours: Some("ours-b\n".to_owned()),
                    theirs: Some("theirs-b\n".to_owned()),
                    decided: None,
                },
            ],
            whole_file_ours: Some(b"header\nours-a\nmiddle\nours-b\n".to_vec()),
            whole_file_theirs: Some(b"header\ntheirs-a\nmiddle\ntheirs-b\n".to_vec()),
            whole_file_base: Some(b"header\nbase-a\nmiddle\nbase-b\n".to_vec()),
            editable_utf8: true,
            has_utf8_bom: false,
            line_ending: "LF".to_owned(),
            non_utf8_reason: None,
        }
    }

    #[test]
    fn stages_per_chunk_picks_and_take_both_orders_with_completeness_and_undo() {
        let staged = sample_staged();
        let guard = staged.guard.clone();
        let mut draft = ConflictDraft::new(
            "src/lib.rs".to_owned(),
            "default".to_owned(),
            "rev-1".to_owned(),
            staged,
        );
        assert!(!draft.is_dirty());
        assert!(draft.dirty_close_warning().is_none());

        draft
            .stage_chunk("chunk-a", NativeStagedPick::BothOursFirst)
            .expect("stage chunk-a");
        assert!(draft.is_dirty());
        assert!(draft.dirty_close_warning().is_some());
        assert!(!draft.is_complete());
        let incomplete = draft
            .build_apply_action("rev-1", Some(&guard))
            .expect_err("incomplete draft must be refused");
        assert!(incomplete.contains("chunk-b"));

        draft
            .stage_chunk("chunk-b", NativeStagedPick::BothTheirsFirst)
            .expect("stage chunk-b");
        assert!(draft.is_complete());
        let action = draft
            .build_apply_action("rev-1", Some(&guard))
            .expect("complete draft builds ApplyStagedResolution");
        assert_eq!(
            action,
            NativeFileAction::ApplyStagedResolution {
                guard: guard.clone(),
                resolved_bytes: Some(
                    b"header\nours-a\ntheirs-a\nmiddle\ntheirs-b\nours-b\n".to_vec()
                ),
                resolved_chunks: vec!["chunk-a".to_owned(), "chunk-b".to_owned()],
                provenance: "staged-chunks".to_owned(),
            }
        );

        // Pre-Apply Undo steps back cleanly to clean state.
        assert!(draft.undo());
        assert!(!draft.is_complete());
        assert!(draft.is_dirty());
        assert!(draft.undo());
        assert!(!draft.is_dirty());
        assert!(!draft.can_undo());
        assert!(draft.dirty_close_warning().is_none());
    }

    #[test]
    fn rejects_stale_draft_on_revision_or_guard_change() {
        let staged = sample_staged();
        let mut other_guard = staged.guard.clone();
        other_guard.expected_worktree_sha256 = Some("wt-sha-changed".to_owned());
        let mut draft = ConflictDraft::new(
            "src/lib.rs".to_owned(),
            "default".to_owned(),
            "rev-1".to_owned(),
            staged.clone(),
        );
        draft
            .stage_whole_file(NativeStagedPick::Ours)
            .expect("stage whole file");

        assert!(draft.is_stale("rev-2", Some(&staged.guard)));
        assert!(draft.is_stale("rev-1", Some(&other_guard)));
        assert!(draft
            .build_apply_action("rev-2", Some(&staged.guard))
            .expect_err("stale revision must fail")
            .contains("stale"));
        assert!(draft
            .build_apply_action("rev-1", Some(&other_guard))
            .expect_err("stale guard must fail")
            .contains("stale"));
    }

    #[test]
    fn whole_file_absent_side_and_conflict_marker_rejection() {
        let mut staged = sample_staged();
        staged.whole_file_theirs = None;
        let guard = staged.guard.clone();
        let mut draft = ConflictDraft::new(
            "src/lib.rs".to_owned(),
            "default".to_owned(),
            "rev-1".to_owned(),
            staged,
        );
        draft
            .stage_whole_file(NativeStagedPick::Theirs)
            .expect("stage delete");
        let action = draft
            .build_apply_action("rev-1", Some(&guard))
            .expect("delete action");
        assert!(matches!(
            action,
            NativeFileAction::ApplyStagedResolution {
                resolved_bytes: None,
                ..
            }
        ));

        let mut marker_staged = sample_staged();
        marker_staged.whole_file_ours = Some(b"<<<<<<< ours\nbad\n=======\n>>>>>>> theirs\n".to_vec());
        let marker_guard = marker_staged.guard.clone();
        let mut marker_draft = ConflictDraft::new(
            "src/lib.rs".to_owned(),
            "default".to_owned(),
            "rev-1".to_owned(),
            marker_staged,
        );
        marker_draft
            .stage_whole_file(NativeStagedPick::Ours)
            .expect("stage");
        assert!(marker_draft
            .build_apply_action("rev-1", Some(&marker_guard))
            .expect_err("conflict markers must be refused")
            .contains("Conflict markers"));
    }

    #[test]
    fn manual_editing_preserves_lf_crlf_utf8_bom_and_ends_undo_at_apply() {
        // 1. LF + UTF-8 BOM + Unicode preservation from Win32 CRLF editor text.
        let mut lf_bom_staged = sample_staged();
        lf_bom_staged.has_utf8_bom = true;
        lf_bom_staged.line_ending = "LF".to_owned();
        lf_bom_staged.whole_file_ours = Some(b"\xEF\xBB\xBFhello\nworld \xE2\x9C\x93\n".to_vec());
        let guard = lf_bom_staged.guard.clone();
        let mut draft = ConflictDraft::new(
            "src/bom.rs".to_owned(),
            "default".to_owned(),
            "rev-1".to_owned(),
            lf_bom_staged,
        );
        let editor_seed = draft.begin_manual_edit().expect("enter manual edit");
        assert!(draft.is_manual_editing());
        assert_eq!(editor_seed, "hello\r\nworld ✓\r\n");
        draft.mark_editor_modified();
        assert!(draft.is_dirty());
        assert!(draft.dirty_close_warning().is_some());

        draft
            .stage_manual_edit("hello\r\nmanual ✓\r\n")
            .expect("stage manual edit");
        assert!(!draft.is_manual_editing());
        assert!(draft.can_undo());
        let action = draft
            .build_apply_action("rev-1", Some(&guard))
            .expect("build manual apply");
        assert_eq!(
            action,
            NativeFileAction::ApplyStagedResolution {
                guard: guard.clone(),
                resolved_bytes: Some(b"\xEF\xBB\xBFhello\nmanual \xE2\x9C\x93\n".to_vec()),
                resolved_chunks: vec!["chunk-a".to_owned(), "chunk-b".to_owned()],
                provenance: "staged-manual-edit".to_owned(),
            }
        );

        // Undo ends at Apply: finalize clears undo history and dirty state.
        draft.finalize_after_apply();
        assert!(!draft.can_undo());
        assert!(!draft.undo());
        assert!(!draft.is_dirty());

        // 2. CRLF preservation (including no trailing newline).
        let crlf_bytes = super::encode_manual_edit_bytes("a\r\nb", "CRLF", false);
        assert_eq!(crlf_bytes, b"a\r\nb");

        // 3. Encoding refusal: non-UTF-8/binary and mixed line endings are refused.
        let mut binary_staged = sample_staged();
        binary_staged.editable_utf8 = false;
        binary_staged.non_utf8_reason =
            Some("Binary or non-UTF-8 conflict content cannot be edited as text.".to_owned());
        let mut bin_draft = ConflictDraft::new(
            "blob.bin".to_owned(),
            "default".to_owned(),
            "rev-1".to_owned(),
            binary_staged,
        );
        assert!(bin_draft
            .begin_manual_edit()
            .expect_err("binary manual edit must refuse")
            .contains("Binary or non-UTF-8"));

        let mut mixed_staged = sample_staged();
        mixed_staged.line_ending = "MIXED".to_owned();
        let mut mixed_draft = ConflictDraft::new(
            "mixed.txt".to_owned(),
            "default".to_owned(),
            "rev-1".to_owned(),
            mixed_staged,
        );
        assert!(mixed_draft
            .begin_manual_edit()
            .expect_err("mixed EOL manual edit must refuse")
            .contains("Mixed CRLF/LF"));

        // Even if line_ending metadata claims LF, staging a mixed-EOL Theirs side
        // must still be refused by begin_manual_edit before Win32 normalization.
        let mut mixed_theirs_staged = sample_staged();
        mixed_theirs_staged.line_ending = "LF".to_owned();
        mixed_theirs_staged.whole_file_ours = Some(b"lf-only\nline2\n".to_vec());
        mixed_theirs_staged.whole_file_theirs = Some(b"crlf\r\nlf\n".to_vec());
        let mut mixed_theirs_draft = ConflictDraft::new(
            "mixed-theirs.txt".to_owned(),
            "default".to_owned(),
            "rev-1".to_owned(),
            mixed_theirs_staged,
        );
        mixed_theirs_draft
            .stage_whole_file(NativeStagedPick::Theirs)
            .expect("stage theirs");
        assert!(mixed_theirs_draft
            .begin_manual_edit()
            .expect_err("staged mixed-EOL content must refuse manual edit")
            .contains("Mixed CRLF/LF"));
    }
}
