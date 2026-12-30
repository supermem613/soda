//! Source-preserving presentation. Coordinates in this module are DIPs.

use std::ops::Range;

use crate::{DisplayRow, RowKind, SourceLine, TextFile};

// Context behavior stays unchanged. Chrome dimensions come from the approved layout sketch.
pub const CONTEXT_RADIUS: usize = 10;
pub const OVERVIEW_WIDTH: f32 = 9.0;
pub const OVERVIEW_LEFT: f32 = 10.0;
pub const OVERVIEW_GUTTER: f32 = 31.0;
pub const OVERVIEW_TOP: f32 = 12.0;
pub const OVERVIEW_BOTTOM: f32 = 10.0;
pub const OVERVIEW_MIN_MARK: f32 = 3.0;
pub const EDGE_WIDTH: f32 = 3.0;
pub const GUTTER_WIDTH: f32 = 47.0;
pub const SPLIT_GUTTER_WIDTH: f32 = 47.0;
pub const SIGN_WIDTH: f32 = 22.0;
pub const TEXT_PADDING: f32 = 14.0;
pub const ROW_HEIGHT: f32 = 21.0;
pub const DOCUMENT_PADDING: f32 = 8.0;
pub const CONTEXT_HEIGHT: f32 = 27.0;
pub const CONTEXT_TEXT_LEFT: f32 = 117.0;

pub fn file_title(file: &TextFile) -> String {
    let endings = |text: &str| {
        let mut lf = false;
        let mut crlf = false;
        for line in text.split_inclusive('\n') {
            if line.ends_with("\r\n") {
                crlf = true;
            } else if line.ends_with('\n') {
                lf = true;
            }
        }
        match (lf, crlf) {
            (true, true) => Some("Mixed"),
            (true, false) => Some("LF"),
            (false, true) => Some("CRLF"),
            (false, false) => None,
        }
    };
    match (endings(file.old.text()), endings(file.new.text())) {
        (Some(old), Some(new)) if old != new => {
            format!("{} [{old} -> {new}]", file.path)
        }
        _ => file.path.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VisualRow {
    Source {
        old: Option<(usize, SourceLine)>,
        new: Option<(usize, SourceLine)>,
    },
    Fold(Range<usize>),
}

pub fn rows(file: &TextFile, all: bool, expanded: &[Range<usize>], split: bool) -> Vec<VisualRow> {
    let show_all = all || file.rows.iter().all(|row| row.kind == RowKind::Context);
    let mut shown = vec![show_all; file.rows.len()];
    for (index, row) in file.rows.iter().enumerate() {
        if row.kind != RowKind::Context {
            let end = (index + CONTEXT_RADIUS + 1).min(shown.len());
            shown[index.saturating_sub(CONTEXT_RADIUS)..end].fill(true);
        }
    }
    for range in expanded {
        let end = range.end.min(shown.len());
        shown[range.start.min(end)..end].fill(true);
    }
    let mut result = Vec::new();
    let mut index = 0;
    while index < file.rows.len() {
        if !shown[index] {
            let start = index;
            while index < shown.len() && !shown[index] {
                index += 1;
            }
            result.push(VisualRow::Fold(start..index));
            continue;
        }
        let row = &file.rows[index];
        if row.kind != RowKind::Context {
            let start = index;
            while index < file.rows.len() && file.rows[index].kind != RowKind::Context {
                index += 1;
            }
            let old: Vec<_> = (start..index)
                .filter_map(|i| {
                    (file.rows[i].kind == RowKind::Delete)
                        .then_some(file.rows[i].old.map(|line| (i, line)))
                        .flatten()
                })
                .collect();
            let new: Vec<_> = (start..index)
                .filter_map(|i| {
                    (file.rows[i].kind == RowKind::Insert)
                        .then_some(file.rows[i].new.map(|line| (i, line)))
                        .flatten()
                })
                .collect();
            for pair in 0..old.len().max(new.len()) {
                let old = old.get(pair).copied();
                let new = new.get(pair).copied();
                if split {
                    result.push(VisualRow::Source { old, new });
                } else {
                    if old.is_some() {
                        result.push(VisualRow::Source { old, new: None });
                    }
                    if new.is_some() {
                        result.push(VisualRow::Source { old: None, new });
                    }
                }
            }
        } else {
            result.push(VisualRow::Source {
                old: row
                    .old
                    .filter(|_| row.kind != RowKind::Insert)
                    .map(|span| (index, span)),
                new: row
                    .new
                    .filter(|_| row.kind != RowKind::Delete)
                    .map(|span| (index, span)),
            });
            index += 1;
        }
    }
    result
}

pub fn whitespace_comparison(file: &TextFile) -> Vec<DisplayRow> {
    if file.notice.is_some() {
        return file.rows.clone();
    }
    let mut result = Vec::new();
    let mut index = 0;
    while index < file.rows.len() {
        if file.rows[index].kind == RowKind::Context {
            result.push(file.rows[index]);
            index += 1;
            continue;
        }
        let start = index;
        while index < file.rows.len() && file.rows[index].kind != RowKind::Context {
            index += 1;
        }
        let old: Vec<_> = file.rows[start..index]
            .iter()
            .filter(|row| row.kind == RowKind::Delete)
            .filter_map(|row| row.old)
            .collect();
        let new: Vec<_> = file.rows[start..index]
            .iter()
            .filter(|row| row.kind == RowKind::Insert)
            .filter_map(|row| row.new)
            .collect();
        let keys = |text: &str, lines: &[SourceLine]| {
            lines
                .iter()
                .map(|line| {
                    text[line.start.0..line.end.0]
                        .chars()
                        .filter(|character| !character.is_ascii_whitespace())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        let old_keys = keys(file.old.text(), &old);
        let new_keys = keys(file.new.text(), &new);
        let old_words: Vec<_> = old_keys.iter().map(String::as_str).collect();
        let new_words: Vec<_> = new_keys.iter().map(String::as_str).collect();
        let prefix = old_words
            .iter()
            .zip(&new_words)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = old_words[prefix..]
            .iter()
            .rev()
            .zip(new_words[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let mut common: Vec<_> = (0..prefix).map(|index| (index, index)).collect();
        let left = &old_words[prefix..old.len() - suffix];
        let right = &new_words[prefix..new.len() - suffix];
        let shared: std::collections::HashSet<_> = left.iter().copied().collect();
        if right.iter().any(|key| shared.contains(key)) {
            common_words(left, right, (prefix, prefix), &mut common);
        }
        common.extend(
            (0..suffix).map(|index| (old.len() - suffix + index, new.len() - suffix + index)),
        );
        let (mut old_start, mut new_start) = (0, 0);
        for (old_end, new_end) in common.into_iter().chain([(old.len(), new.len())]) {
            result.extend(old[old_start..old_end].iter().map(|line| DisplayRow {
                kind: RowKind::Delete,
                old: Some(*line),
                new: None,
            }));
            result.extend(new[new_start..new_end].iter().map(|line| DisplayRow {
                kind: RowKind::Insert,
                old: None,
                new: Some(*line),
            }));
            if old_end < old.len() && new_end < new.len() {
                result.push(DisplayRow {
                    kind: RowKind::Context,
                    old: Some(old[old_end]),
                    new: Some(new[new_end]),
                });
            }
            old_start = old_end + 1;
            new_start = new_end + 1;
        }
    }
    result
}

pub fn fold_label(range: &Range<usize>) -> String {
    format!(
        "... {} unchanged lines hidden ...   Expand context",
        range.len(),
    )
}

fn word_char_category(character: char) -> (bool, bool) {
    (
        character.is_whitespace(),
        character.is_alphanumeric() || character == '_' || !character.is_ascii(),
    )
}

fn next_word_range(text: &str, start: usize, end_bound: usize) -> Option<Range<usize>> {
    let slice = text.get(start..end_bound)?;
    let mut chars = slice.char_indices();
    let (_, first) = chars.next()?;
    let category = word_char_category(first);
    let mut end = start + first.len_utf8();
    if category.0 || category.1 {
        for (offset, character) in chars {
            if word_char_category(character) == category {
                end = start + offset + character.len_utf8();
            } else {
                break;
            }
        }
    }
    Some(start..end)
}

fn prev_word_range(text: &str, start_bound: usize, end: usize) -> Option<Range<usize>> {
    let slice = text.get(start_bound..end)?;
    let mut chars = slice.char_indices().rev();
    let (last_offset, last) = chars.next()?;
    let category = word_char_category(last);
    let mut start = start_bound + last_offset;
    if category.0 || category.1 {
        for (offset, character) in chars {
            if word_char_category(character) == category {
                start = start_bound + offset;
            } else {
                break;
            }
        }
    }
    Some(start..end)
}

fn lcs_lengths<'a>(old: impl Iterator<Item = &'a str>, new: &[&str]) -> Vec<usize> {
    let mut lengths = vec![0; new.len() + 1];
    for old in old {
        let mut diagonal = 0;
        for (index, new) in new.iter().enumerate() {
            let previous = lengths[index + 1];
            lengths[index + 1] = if old == *new {
                diagonal + 1
            } else {
                lengths[index + 1].max(lengths[index])
            };
            diagonal = previous;
        }
    }
    lengths
}

fn common_words(
    old: &[&str],
    new: &[&str],
    start: (usize, usize),
    common: &mut Vec<(usize, usize)>,
) {
    if old.is_empty() || new.is_empty() {
        return;
    }
    if old.len() == 1 {
        if let Some(index) = new.iter().position(|word| *word == old[0]) {
            common.push((start.0, start.1 + index));
        }
        return;
    }
    let middle = old.len() / 2;
    // Hirschberg keeps word alignment linear-space, including long source lines.
    let split = {
        let left = lcs_lengths(old[..middle].iter().copied(), new);
        let reversed: Vec<_> = new.iter().rev().copied().collect();
        let right = lcs_lengths(old[middle..].iter().rev().copied(), &reversed);
        (0..=new.len())
            .max_by_key(|index| left[*index] + right[new.len() - index])
            .expect("the empty prefix is a valid split")
    };
    common_words(&old[..middle], &new[..split], start, common);
    common_words(
        &old[middle..],
        &new[split..],
        (start.0 + middle, start.1 + split),
        common,
    );
}

/// Measured on Windows x64 debug builds: 100 tokens (10,000 cells) = 0.74 ms,
/// 500 tokens (250,000 cells) = 7.87 ms, 2,000 tokens (4,000,000 cells) = 146 ms,
/// 20,000 tokens (>15 s stall). Capping the trimmed middle DP grid at 262,144 cells
/// (512x512 tokens) keeps normal source lines exact while bounding worst-case minified
/// lines within a 16 ms frame budget via prefix/suffix fallback.
const MAX_WORD_LCS_CELLS: usize = 262_144;

type WordChanges = (Vec<Range<usize>>, Vec<Range<usize>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WordDiffStats {
    middle_tokens_scanned: usize,
    lcs_ran: bool,
}

fn changed_words(old: &str, new: &str) -> WordChanges {
    changed_words_measured(old, new).0
}

fn changed_words_measured(old: &str, new: &str) -> (WordChanges, WordDiffStats) {
    let mut old_start = 0;
    let mut new_start = 0;
    while let (Some(old_range), Some(new_range)) = (
        next_word_range(old, old_start, old.len()),
        next_word_range(new, new_start, new.len()),
    ) {
        if old[old_range.clone()] != new[new_range.clone()] {
            break;
        }
        old_start = old_range.end;
        new_start = new_range.end;
    }

    let mut old_end = old.len();
    let mut new_end = new.len();
    while let (Some(old_range), Some(new_range)) = (
        prev_word_range(old, old_start, old_end),
        prev_word_range(new, new_start, new_end),
    ) {
        if old[old_range.clone()] != new[new_range.clone()] {
            break;
        }
        old_end = old_range.start;
        new_end = new_range.start;
    }

    if old_start == old_end || new_start == new_end {
        let left = (old_start < old_end)
            .then_some(old_start..old_end)
            .into_iter()
            .collect();
        let right = (new_start < new_end)
            .then_some(new_start..new_end)
            .into_iter()
            .collect();
        return (
            (left, right),
            WordDiffStats {
                middle_tokens_scanned: 0,
                lcs_ran: false,
            },
        );
    }

    // WHY: Tokenize both middle slices in lockstep and abort as soon as the cell
    // product passes MAX_WORD_LCS_CELLS so minified lines avoid scanning and
    // allocating tens of thousands of tokens only to discard them.
    let mut old_mid_ranges = Vec::new();
    let mut new_mid_ranges = Vec::new();
    let mut old_cursor = old_start;
    let mut new_cursor = new_start;
    let capped_result = |scanned: usize| {
        (
            (
                std::iter::once(old_start..old_end).collect(),
                std::iter::once(new_start..new_end).collect(),
            ),
            WordDiffStats {
                middle_tokens_scanned: scanned,
                lcs_ran: false,
            },
        )
    };
    while old_cursor < old_end || new_cursor < new_end {
        if let Some(range) = next_word_range(old, old_cursor, old_end) {
            old_cursor = range.end;
            old_mid_ranges.push(range);
            if old_mid_ranges.len().saturating_mul(new_mid_ranges.len()) > MAX_WORD_LCS_CELLS {
                return capped_result(old_mid_ranges.len() + new_mid_ranges.len());
            }
        }
        if let Some(range) = next_word_range(new, new_cursor, new_end) {
            new_cursor = range.end;
            new_mid_ranges.push(range);
            if old_mid_ranges.len().saturating_mul(new_mid_ranges.len()) > MAX_WORD_LCS_CELLS {
                return capped_result(old_mid_ranges.len() + new_mid_ranges.len());
            }
        }
    }

    let middle_tokens_scanned = old_mid_ranges.len() + new_mid_ranges.len();
    let old_mid: Vec<_> = old_mid_ranges
        .iter()
        .map(|range| &old[range.clone()])
        .collect();
    let new_mid: Vec<_> = new_mid_ranges
        .iter()
        .map(|range| &new[range.clone()])
        .collect();
    let mut common = Vec::new();
    common_words(&old_mid, &new_mid, (0, 0), &mut common);
    let mut old_changed = vec![true; old_mid_ranges.len()];
    let mut new_changed = vec![true; new_mid_ranges.len()];
    for (old_index, new_index) in common {
        old_changed[old_index] = false;
        new_changed[new_index] = false;
    }
    let changes = |ranges: Vec<Range<usize>>, changed: Vec<bool>| {
        let mut result: Vec<Range<usize>> = Vec::new();
        for (range, changed) in ranges.into_iter().zip(changed) {
            if changed {
                if let Some(previous) = result.last_mut().filter(|last| last.end == range.start) {
                    previous.end = range.end;
                } else {
                    result.push(range);
                }
            }
        }
        result
    };
    (
        (
            changes(old_mid_ranges, old_changed),
            changes(new_mid_ranges, new_changed),
        ),
        WordDiffStats {
            middle_tokens_scanned,
            lcs_ran: true,
        },
    )
}

pub fn word_highlights(file: &TextFile) -> Vec<Vec<Range<usize>>> {
    let mut highlights = vec![Vec::new(); file.rows.len()];
    for row in rows(file, true, &[], true) {
        if let VisualRow::Source {
            old: Some((old_index, old)),
            new: Some((new_index, new)),
        } = row
        {
            if file.rows[old_index].kind == RowKind::Context {
                continue;
            }
            let (Ok(old_raw), Ok(new_raw)) = (
                file.old.slice(old.start, old.end),
                file.new.slice(new.start, new.end),
            ) else {
                continue;
            };
            let old_text = old_raw.trim_end_matches(['\r', '\n']);
            let new_text = new_raw.trim_end_matches(['\r', '\n']);
            let (left, right) = changed_words(old_text, new_text);
            highlights[old_index] = left
                .into_iter()
                .map(|range| old.start.0 + range.start..old.start.0 + range.end)
                .collect();
            highlights[new_index] = right
                .into_iter()
                .map(|range| new.start.0 + range.start..new.start.0 + range.end)
                .collect();
        }
    }
    highlights
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyntaxKind {
    Keyword,
    String,
    Number,
    Comment,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub range: Range<usize>,
    pub kind: SyntaxKind,
}

pub fn tokens(path: &str, text: &str) -> Vec<Token> {
    let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let scala = extension == "scala";
    let hash_comment = matches!(
        extension.as_str(),
        "py" | "rb" | "sh" | "toml" | "yaml" | "yml"
    );
    if !matches!(
        extension.as_str(),
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "go"
            | "cs"
            | "c"
            | "cc"
            | "cpp"
            | "cxx"
            | "h"
            | "hpp"
            | "java"
            | "css"
            | "html"
            | "json"
    ) && !hash_comment
        && !scala
    {
        return Vec::new();
    }
    let mut result = Vec::new();
    let mut index = 0;
    while let Some(ch) = text[index..].chars().next() {
        let tail = &text[index..];
        let start = index;
        let kind = if tail.starts_with("//") || hash_comment && ch == '#' {
            index += tail.find('\n').unwrap_or(tail.len());
            SyntaxKind::Comment
        } else if tail.starts_with("/*") {
            index += 2;
            let mut depth = 1;
            while let Some(next) = text[index..].chars().next().filter(|_| depth > 0) {
                if (scala || extension == "rs") && text[index..].starts_with("/*") {
                    depth += 1;
                    index += 2;
                } else if text[index..].starts_with("*/") {
                    depth -= 1;
                    index += 2;
                } else {
                    index += next.len_utf8();
                }
            }
            SyntaxKind::Comment
        } else if ch == '"' || ch == '`' || ch == '\'' && extension != "rs" {
            index += ch.len_utf8();
            let mut escaped = false;
            while let Some(next) = text[index..].chars().next() {
                index += next.len_utf8();
                if !escaped && next == ch {
                    break;
                }
                escaped = !escaped && next == '\\';
            }
            SyntaxKind::String
        } else if ch.is_ascii_digit() {
            index += ch.len_utf8();
            while let Some(next) = text[index..].chars().next() {
                if !next.is_ascii_alphanumeric() && !matches!(next, '.' | '_') {
                    break;
                }
                index += next.len_utf8();
            }
            SyntaxKind::Number
        } else if ch.is_alphabetic() || ch == '_' {
            index += ch.len_utf8();
            while let Some(next) = text[index..].chars().next() {
                if !next.is_alphanumeric() && next != '_' {
                    break;
                }
                index += next.len_utf8();
            }
            if scala {
                if !scala_keyword(&text[start..index]) {
                    continue;
                }
            } else if !matches!(
                &text[start..index],
                "const"
                    | "let"
                    | "var"
                    | "function"
                    | "return"
                    | "export"
                    | "import"
                    | "default"
                    | "class"
                    | "interface"
                    | "type"
                    | "if"
                    | "else"
                    | "for"
                    | "while"
                    | "do"
                    | "switch"
                    | "case"
                    | "break"
                    | "continue"
                    | "new"
                    | "this"
                    | "super"
                    | "null"
                    | "undefined"
                    | "true"
                    | "false"
                    | "void"
                    | "async"
                    | "await"
                    | "extends"
                    | "implements"
                    | "from"
                    | "of"
                    | "in"
                    | "instanceof"
                    | "typeof"
                    | "delete"
                    | "throw"
                    | "try"
                    | "catch"
                    | "finally"
                    | "fn"
                    | "pub"
                    | "use"
                    | "mod"
                    | "struct"
                    | "enum"
                    | "impl"
                    | "trait"
                    | "match"
                    | "self"
                    | "Self"
                    | "mut"
                    | "ref"
                    | "move"
                    | "where"
                    | "as"
                    | "unsafe"
                    | "dyn"
                    | "def"
                    | "elif"
                    | "lambda"
                    | "None"
                    | "True"
                    | "False"
                    | "func"
                    | "package"
            ) {
                continue;
            }
            SyntaxKind::Keyword
        } else {
            index += ch.len_utf8();
            continue;
        };
        result.push(Token {
            range: start..index,
            kind,
        });
    }
    result
}

fn scala_keyword(word: &str) -> bool {
    matches!(
        word,
        "abstract"
            | "case"
            | "catch"
            | "class"
            | "def"
            | "do"
            | "else"
            | "enum"
            | "export"
            | "extends"
            | "false"
            | "final"
            | "finally"
            | "for"
            | "forSome"
            | "given"
            | "if"
            | "implicit"
            | "import"
            | "lazy"
            | "match"
            | "new"
            | "null"
            | "object"
            | "override"
            | "package"
            | "private"
            | "protected"
            | "return"
            | "sealed"
            | "super"
            | "then"
            | "this"
            | "throw"
            | "trait"
            | "true"
            | "try"
            | "type"
            | "val"
            | "var"
            | "while"
            | "with"
            | "yield"
    )
}

#[derive(Clone, Copy, Debug)]
pub struct ChangeBand {
    pub row: usize,
    pub top: f32,
    pub bottom: f32,
    pub kind: RowKind,
}

#[derive(Default)]
pub struct Overview {
    pub left: f32,
    pub top: f32,
    pub bottom: f32,
    pub document_height: f32,
    pub bands: Vec<ChangeBand>,
}

impl Overview {
    pub fn marker(&self, band: &ChangeBand) -> Range<f32> {
        let scale = (self.bottom - self.top).max(0.0) / self.document_height.max(1.0);
        let start = self.top + band.top * scale;
        start..(start + ((band.bottom - band.top) * scale).max(OVERVIEW_MIN_MARK)).min(self.bottom)
    }

    pub fn target(&self, x: f32, y: f32) -> Option<ChangeBand> {
        if x < self.left || x > self.left + OVERVIEW_WIDTH || y < self.top || y > self.bottom {
            return None;
        }
        self.bands
            .iter()
            .min_by(|a, b| {
                let distance = |band: &ChangeBand| {
                    let marker = self.marker(band);
                    (marker.start - y).max(0.0).max(y - marker.end)
                };
                distance(a).total_cmp(&distance(b))
            })
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DisplayRow, TextSnapshot, Utf8Offset};

    fn snapshot(text: &str) -> (TextSnapshot, Vec<SourceLine>) {
        let mut offset = 0;
        let lines = text
            .split_inclusive('\n')
            .enumerate()
            .map(|(index, line)| {
                let start = offset;
                offset += line.len();
                SourceLine {
                    number: index + 1,
                    start: Utf8Offset(start),
                    end: Utf8Offset(offset),
                }
            })
            .collect();
        (TextSnapshot::new(text.into()), lines)
    }

    #[test]
    fn word_marks_preserve_shared_text_between_separate_edits_and_unicode_boundaries() {
        for (old, new, expected_old, expected_new) in [
            (
                "version = \"1.0.17\"",
                "version = \"1.0.12\"",
                vec!["17"],
                vec!["12"],
            ),
            (
                "Human review surfaces stay on their launchers; native controls stay.",
                "Human review UIs stay on their launchers; browser controls stay.",
                vec!["surfaces", "native"],
                vec!["UIs", "browser"],
            ),
            (
                "let cafe\u{301} = \"世界😀\";",
                "let cafe\u{308} = \"世界😀\";",
                vec!["cafe\u{301}"],
                vec!["cafe\u{308}"],
            ),
        ] {
            let (left, right) = changed_words(old, new);
            assert_eq!(
                (
                    left.iter()
                        .map(|range| &old[range.clone()])
                        .collect::<Vec<_>>(),
                    right
                        .iter()
                        .map(|range| &new[range.clone()])
                        .collect::<Vec<_>>(),
                ),
                (expected_old, expected_new)
            );
        }
    }

    #[test]
    fn unified_pairs_replacements_with_their_original_source_rows() {
        let (old, left) = snapshot("version = \"1.0.17\"\nname = \"before\"\n");
        let (new, right) = snapshot("version = \"1.0.12\"\nname = \"after\"\n");
        let file = TextFile {
            path: "Cargo.toml".into(),
            status: None,
            notice: None,
            old,
            new,
            rows: vec![
                DisplayRow {
                    kind: RowKind::Delete,
                    old: Some(left[0]),
                    new: None,
                },
                DisplayRow {
                    kind: RowKind::Delete,
                    old: Some(left[1]),
                    new: None,
                },
                DisplayRow {
                    kind: RowKind::Insert,
                    old: None,
                    new: Some(right[0]),
                },
                DisplayRow {
                    kind: RowKind::Insert,
                    old: None,
                    new: Some(right[1]),
                },
            ],
        };
        assert_eq!(
            rows(&file, true, &[], false),
            vec![
                VisualRow::Source {
                    old: Some((0, left[0])),
                    new: None
                },
                VisualRow::Source {
                    old: None,
                    new: Some((2, right[0]))
                },
                VisualRow::Source {
                    old: Some((1, left[1])),
                    new: None
                },
                VisualRow::Source {
                    old: None,
                    new: Some((3, right[1]))
                },
            ]
        );
    }

    #[test]
    fn split_pairs_replacements_with_their_original_source_rows() {
        let (old, left) = snapshot("head\nold one\nold two\ntail\n");
        let (new, right) = snapshot("head\nnew one\nnew two\nnew three\ntail\n");
        let file = TextFile {
            path: "paired.rs".into(),
            status: None,
            notice: None,
            old,
            new,
            rows: vec![
                DisplayRow {
                    kind: RowKind::Context,
                    old: Some(left[0]),
                    new: Some(right[0]),
                },
                DisplayRow {
                    kind: RowKind::Delete,
                    old: Some(left[1]),
                    new: None,
                },
                DisplayRow {
                    kind: RowKind::Delete,
                    old: Some(left[2]),
                    new: None,
                },
                DisplayRow {
                    kind: RowKind::Insert,
                    old: None,
                    new: Some(right[1]),
                },
                DisplayRow {
                    kind: RowKind::Insert,
                    old: None,
                    new: Some(right[2]),
                },
                DisplayRow {
                    kind: RowKind::Insert,
                    old: None,
                    new: Some(right[3]),
                },
                DisplayRow {
                    kind: RowKind::Context,
                    old: Some(left[3]),
                    new: Some(right[4]),
                },
            ],
        };
        assert_eq!(
            rows(&file, true, &[], true),
            vec![
                VisualRow::Source {
                    old: Some((0, left[0])),
                    new: Some((0, right[0]))
                },
                VisualRow::Source {
                    old: Some((1, left[1])),
                    new: Some((3, right[1]))
                },
                VisualRow::Source {
                    old: Some((2, left[2])),
                    new: Some((4, right[2]))
                },
                VisualRow::Source {
                    old: None,
                    new: Some((5, right[3]))
                },
                VisualRow::Source {
                    old: Some((6, left[3])),
                    new: Some((6, right[4]))
                },
            ]
        );
    }

    #[test]
    fn expanding_a_fold_reveals_exact_original_unicode_and_tabs() {
        let original: String = (1..=80)
            .map(|line| format!("\t世界 e\u{301}😀 {line}\r\n"))
            .collect();
        let (source, spans) = snapshot(&original);
        let file = TextFile {
            path: "context.rs".into(),
            status: None,
            notice: None,
            old: source.clone(),
            new: source,
            rows: spans
                .iter()
                .enumerate()
                .map(|(index, span)| DisplayRow {
                    kind: if index == 39 {
                        RowKind::Insert
                    } else {
                        RowKind::Context
                    },
                    old: Some(*span),
                    new: Some(*span),
                })
                .collect(),
        };
        let compact = rows(&file, false, &[], false);
        assert_eq!(compact.first(), Some(&VisualRow::Fold(0..29)));
        let expanded = rows(&file, false, std::slice::from_ref(&(0..29)), false);
        let revealed: String = expanded
            .iter()
            .filter_map(|row| match row {
                VisualRow::Source {
                    new: Some((_, span)),
                    ..
                } if span.number <= 29 => Some(&file.new.text()[span.start.0..span.end.0]),
                _ => None,
            })
            .collect();
        assert_eq!(
            revealed,
            original.split_inclusive('\n').take(29).collect::<String>()
        );
        assert_eq!(file.new.text(), original);
    }

    #[test]
    fn lexical_categories_follow_source_boundaries_not_diff_colours() {
        let source = "pub fn greet() { \"世界\\t\"; 42; /* const\nlet */ } // return\n";
        let actual: Vec<_> = tokens("greet.rs", source)
            .into_iter()
            .map(|token| (source[token.range].to_owned(), token.kind))
            .collect();
        assert_eq!(
            actual,
            vec![
                ("pub".into(), SyntaxKind::Keyword),
                ("fn".into(), SyntaxKind::Keyword),
                ("\"世界\\t\"".into(), SyntaxKind::String),
                ("42".into(), SyntaxKind::Number),
                ("/* const\nlet */".into(), SyntaxKind::Comment),
                ("// return".into(), SyntaxKind::Comment),
            ]
        );
    }

    #[test]
    fn scala_highlights_keywords_and_keeps_nested_comments_together() {
        let source = concat!(
            "object Example:\n",
            "  /* outer\n     /* inner */ val hidden */\n",
            "  given String = \"value\"\n",
            "  val function = 42\n",
        );
        let actual: Vec<_> = tokens("Example.scala", source)
            .into_iter()
            .map(|token| (&source[token.range], token.kind))
            .collect();
        assert_eq!(
            actual,
            [
                ("object", SyntaxKind::Keyword),
                (
                    "/* outer\n     /* inner */ val hidden */",
                    SyntaxKind::Comment
                ),
                ("given", SyntaxKind::Keyword),
                ("\"value\"", SyntaxKind::String),
                ("val", SyntaxKind::Keyword),
                ("42", SyntaxKind::Number),
            ]
        );
    }

    #[test]
    fn cpp_source_and_header_aliases_highlight_keywords() {
        let source = "inline void reset() { return; }";
        let paths = ["widget.cc", "widget.cxx", "widget.hpp"];
        let highlighted: Vec<_> = paths
            .into_iter()
            .filter(|path| {
                tokens(path, source).into_iter().any(|token| {
                    token.kind == SyntaxKind::Keyword && &source[token.range] == "return"
                })
            })
            .collect();
        assert_eq!(highlighted, paths);
    }

    #[test]
    fn overview_track_selects_actual_change_bands_with_unequal_row_heights() {
        let overview = Overview {
            left: 600.0,
            top: 12.0,
            bottom: 190.0,
            document_height: 1000.0,
            bands: vec![
                ChangeBand {
                    row: 7,
                    top: 200.0,
                    bottom: 220.0,
                    kind: RowKind::Delete,
                },
                ChangeBand {
                    row: 91,
                    top: 900.0,
                    bottom: 960.0,
                    kind: RowKind::Insert,
                },
            ],
        };
        assert!((overview.marker(&overview.bands[0]).start - 47.6).abs() <= 47.6 * f32::EPSILON);
        assert_eq!(overview.target(604.0, 60.0).unwrap().row, 7);
        assert_eq!(overview.target(604.0, 185.0).unwrap().row, 91);
        assert_eq!(overview.target(604.0, 185.0).unwrap().top, 900.0);
    }

    #[test]
    fn word_highlights_handles_invalid_and_mid_utf8_offsets_without_panicking() {
        use crate::{TextSnapshot, Utf8Offset};

        let old = TextSnapshot::new("世界\n".to_owned());
        let new = TextSnapshot::new("世界!\n".to_owned());
        let file = TextFile {
            path: "utf8.txt".to_owned(),
            status: None,
            notice: None,
            old,
            new,
            rows: vec![
                DisplayRow {
                    kind: RowKind::Delete,
                    old: Some(SourceLine {
                        number: 1,
                        start: Utf8Offset(1),
                        end: Utf8Offset(4),
                    }),
                    new: None,
                },
                DisplayRow {
                    kind: RowKind::Insert,
                    old: None,
                    new: Some(SourceLine {
                        number: 1,
                        start: Utf8Offset(0),
                        end: Utf8Offset(999),
                    }),
                },
            ],
        };
        let highlights = word_highlights(&file);
        assert_eq!(highlights.len(), 2);
        assert!(highlights[0].is_empty());
        assert!(highlights[1].is_empty());
    }

    #[test]
    fn word_lcs_caps_large_lines_within_interactive_frame_budget() {
        let make_line = |prefix: &str, count: usize, tag: &str, suffix: &str| {
            let mut out = String::from(prefix);
            for i in 0..count {
                out.push_str(&format!("{tag}{i} "));
            }
            out.push_str(suffix);
            out
        };

        // WHY: Guards against Windows CI run 46997276080, where full-line tokenization of
        // 20,000-token lines passed a 50 ms wall-clock test on fast local CPUs (~10 ms)
        // but took 71.6 ms under contended 4-vCPU CI load. Assert the deterministic work
        // bound directly so unbounded tokenization fails on every machine.
        let old = make_line("keep_head ", 10_000, "a", "keep_tail");
        let new = make_line("keep_head ", 10_000, "b", "keep_tail");
        let ((left, right), stats) = changed_words_measured(&old, &new);
        assert!(
            !stats.lcs_ran,
            "20,000-token middle must skip quadratic word LCS"
        );
        assert!(
            stats.middle_tokens_scanned <= 2 * 513,
            "20,000-token word diff must stop scanning at the cell cap, scanned {} tokens",
            stats.middle_tokens_scanned
        );
        assert_eq!(left.len(), 1);
        assert_eq!(right.len(), 1);
        assert_eq!(&old[..left[0].start], "keep_head ");
        assert_eq!(&old[left[0].end..], " keep_tail");
        assert_eq!(&new[..right[0].start], "keep_head ");
        assert_eq!(&new[right[0].end..], " keep_tail");
    }

    #[test]
    fn bounded_word_diff_matches_full_tokenization_and_cap_boundary() {
        let reference = |old: &str, new: &str| {
            let tokenize = |text: &str| {
                let mut ranges: Vec<Range<usize>> = Vec::new();
                let mut previous = None;
                for (offset, character) in text.char_indices() {
                    let category = word_char_category(character);
                    if previous == Some(category) && (category.0 || category.1) {
                        if let Some(last) = ranges.last_mut() {
                            last.end = offset + character.len_utf8();
                        }
                    } else {
                        ranges.push(offset..offset + character.len_utf8());
                    }
                    previous = Some(category);
                }
                ranges
            };
            let old_ranges = tokenize(old);
            let new_ranges = tokenize(new);
            let old_words: Vec<_> = old_ranges.iter().map(|r| &old[r.clone()]).collect();
            let new_words: Vec<_> = new_ranges.iter().map(|r| &new[r.clone()]).collect();
            let prefix = old_words
                .iter()
                .zip(&new_words)
                .take_while(|(a, b)| a == b)
                .count();
            let suffix = old_words[prefix..]
                .iter()
                .rev()
                .zip(new_words[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            let old_mid = &old_words[prefix..old_words.len() - suffix];
            let new_mid = &new_words[prefix..new_words.len() - suffix];
            let mut common = Vec::new();
            if old_mid.len().saturating_mul(new_mid.len()) <= MAX_WORD_LCS_CELLS {
                common_words(old_mid, new_mid, (prefix, prefix), &mut common);
            }
            let mut old_changed = vec![true; old_ranges.len()];
            let mut new_changed = vec![true; new_ranges.len()];
            old_changed[..prefix].fill(false);
            new_changed[..prefix].fill(false);
            old_changed[old_ranges.len() - suffix..].fill(false);
            new_changed[new_ranges.len() - suffix..].fill(false);
            for (o, n) in common {
                old_changed[o] = false;
                new_changed[n] = false;
            }
            let coalesce = |ranges: Vec<Range<usize>>, changed: Vec<bool>| {
                let mut out: Vec<Range<usize>> = Vec::new();
                for (range, is_changed) in ranges.into_iter().zip(changed) {
                    if is_changed {
                        if let Some(prev) = out.last_mut().filter(|last| last.end == range.start) {
                            prev.end = range.end;
                        } else {
                            out.push(range);
                        }
                    }
                }
                out
            };
            (
                coalesce(old_ranges, old_changed),
                coalesce(new_ranges, new_changed),
            )
        };

        let cases = [
            ("", ""),
            ("same line", "same line"),
            ("foo bar", "foo baz bar"),
            ("foo baz bar", "foo bar"),
            ("a b a", "a a"),
            ("x x x", "x x"),
            ("a++b--c", "a+-b==c"),
            ("αβγ  \u{00A0}δ", "αβ\t \u{00A0}ε"),
            (
                "fn alpha(x: usize) -> bool {",
                "fn beta(y: usize) -> Result<()> {",
            ),
        ];
        for (old, new) in cases {
            assert_eq!(
                changed_words(old, new),
                reference(old, new),
                "mismatch for {old:?} vs {new:?}"
            );
        }

        let make_tokens = |count: usize, tag: &str, sep: char| {
            let mut out = String::new();
            for index in 0..count {
                out.push_str(&format!("{tag}{index}{sep}"));
            }
            out
        };
        let exact_old = make_tokens(256, "a", '+');
        let exact_new = make_tokens(256, "b", '-');
        let (exact_diff, exact_stats) = changed_words_measured(&exact_old, &exact_new);
        assert!(exact_stats.lcs_ran);
        assert_eq!(exact_stats.middle_tokens_scanned, 1024);
        assert_eq!(exact_diff, reference(&exact_old, &exact_new));

        let over_old = format!("{exact_old}extra");
        let (over_diff, over_stats) = changed_words_measured(&over_old, &exact_new);
        assert!(!over_stats.lcs_ran);
        assert_eq!(over_stats.middle_tokens_scanned, 1025);
        assert_eq!(over_diff, reference(&over_old, &exact_new));
    }
}
