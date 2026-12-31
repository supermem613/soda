use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::chunks::{join_lines, split_lines};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ChunkDecision {
    pub kind: String,
    #[serde(rename = "ref")]
    pub r#ref: String,
}

pub fn conflict_chunk_id(
    base: Option<&[u8]>,
    ours: Option<&[u8]>,
    theirs: Option<&[u8]>,
) -> String {
    let mut digest = Sha1::new();
    for side in [base, ours, theirs] {
        match side {
            Some(bytes) => {
                digest.update([1]);
                digest.update(bytes);
            }
            None => digest.update([0]),
        }
        digest.update([0]);
    }
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

const MARKER_BYTES: [u8; 4] = *b"<|=>";

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ConflictChunk {
    Stable {
        bytes: Vec<u8>,
    },
    Conflict {
        id: String,
        base: Option<Vec<u8>>,
        ours: Option<Vec<u8>>,
        theirs: Option<Vec<u8>>,
    },
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ConflictChunks {
    pub(crate) chunks: Vec<ConflictChunk>,
    pub(crate) marker_size: u16,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ChunkProjection {
    Pending(Vec<u8>),
    Content(Vec<u8>),
    Deleted,
}

impl ConflictChunks {
    pub(crate) fn project(
        &self,
        decisions: &BTreeMap<String, ChunkDecision>,
        ours_label: Option<&str>,
        theirs_label: Option<&str>,
    ) -> Result<ChunkProjection, String> {
        let mut bytes = Vec::new();
        let mut unresolved = false;
        let mut deleted = false;
        for chunk in &self.chunks {
            match chunk {
                ConflictChunk::Stable { bytes: stable } => bytes.extend_from_slice(stable),
                ConflictChunk::Conflict {
                    id,
                    base,
                    ours,
                    theirs,
                } => {
                    if let Some(decision) = decisions.get(id) {
                        if decision.kind != "take-ref" {
                            return Err(format!("invalid conflict chunk decision kind for {id}"));
                        }
                        let side = match decision.r#ref.as_str() {
                            "base" => base,
                            "ours" => ours,
                            "theirs" => theirs,
                            other => {
                                return Err(format!(
                                    "invalid conflict chunk ref {other:?} for {id}"
                                ))
                            }
                        };
                        if let Some(side) = side {
                            bytes.extend_from_slice(side);
                        } else {
                            deleted = true;
                        }
                    } else {
                        unresolved = true;
                        append_fence(&mut bytes, b'<', self.marker_size, ours_label);
                        if let Some(ours) = ours {
                            bytes.extend_from_slice(ours);
                        }
                        append_fence(&mut bytes, b'=', self.marker_size, None);
                        if let Some(theirs) = theirs {
                            bytes.extend_from_slice(theirs);
                        }
                        append_fence(&mut bytes, b'>', self.marker_size, theirs_label);
                    }
                }
            }
        }
        if unresolved {
            Ok(ChunkProjection::Pending(bytes))
        } else if deleted {
            Ok(ChunkProjection::Deleted)
        } else {
            Ok(ChunkProjection::Content(bytes))
        }
    }
}

fn append_fence(bytes: &mut Vec<u8>, marker: u8, size: u16, label: Option<&str>) {
    if bytes.last().is_some_and(|byte| *byte != b'\n') {
        bytes.push(b'\n');
    }
    bytes.extend(std::iter::repeat_n(marker, size as usize));
    if let Some(label) = label.filter(|label| !label.is_empty()) {
        bytes.push(b' ');
        bytes.extend_from_slice(label.as_bytes());
    }
    bytes.push(b'\n');
}

pub(crate) fn chunks_of(
    base: Option<&[u8]>,
    ours: Option<&[u8]>,
    theirs: Option<&[u8]>,
) -> Result<ConflictChunks, String> {
    let marker_size = marker_size_for([base, ours, theirs])?;
    if ours.is_none() || theirs.is_none() {
        return Ok(ConflictChunks {
            chunks: vec![ConflictChunk::Conflict {
                id: conflict_chunk_id(base, ours, theirs),
                base: base.map(ToOwned::to_owned),
                ours: ours.map(ToOwned::to_owned),
                theirs: theirs.map(ToOwned::to_owned),
            }],
            marker_size,
        });
    }

    let base_bytes = base.unwrap_or(&[]);
    let (Some(ours_bytes), Some(theirs_bytes)) = (ours, theirs) else {
        return Err("present-side merge received an absent side".to_owned());
    };
    // git2::merge_file does not initialize libgit2 before its first call.
    git2::Config::new().map_err(|error| error.to_string())?;
    let mut ancestor = git2::MergeFileInput::new();
    ancestor.content(base_bytes);
    let mut ours_input = git2::MergeFileInput::new();
    ours_input.content(ours_bytes);
    let mut theirs_input = git2::MergeFileInput::new();
    theirs_input.content(theirs_bytes);
    let mut options = git2::MergeFileOptions::new();
    options.style_diff3(true).marker_size(marker_size);
    let result = git2::merge_file(&ancestor, &ours_input, &theirs_input, Some(&mut options))
        .map_err(|error| error.to_string())?;
    if !result.is_automergeable() && result.content().is_empty() {
        // A binary side has no chunks to compare, so the whole file is the conflict.
        return Ok(ConflictChunks {
            chunks: vec![ConflictChunk::Conflict {
                id: conflict_chunk_id(base, ours, theirs),
                base: base.map(ToOwned::to_owned),
                ours: ours.map(ToOwned::to_owned),
                theirs: theirs.map(ToOwned::to_owned),
            }],
            marker_size,
        });
    }

    parse_diff3(result.content(), marker_size).map(|chunks| ConflictChunks {
        chunks,
        marker_size,
    })
}

fn marker_size_for(blobs: [Option<&[u8]>; 3]) -> Result<u16, String> {
    let mut longest = 0usize;
    for blob in blobs.into_iter().flatten() {
        for line in split_lines(blob) {
            let Some(&first) = line.first() else {
                continue;
            };
            if !MARKER_BYTES.contains(&first) {
                continue;
            }
            let run = line.iter().take_while(|byte| **byte == first).count();
            longest = longest.max(run);
        }
    }

    let marker_size = longest
        .checked_add(1)
        .ok_or_else(|| "marker size overflow".to_owned())?
        .max(7);
    u16::try_from(marker_size).map_err(|_| format!("marker size {marker_size} exceeds u16::MAX"))
}

fn is_fence(line: &[u8], marker: u8, marker_size: u16) -> bool {
    let size = marker_size as usize;
    line.len() >= size
        && line[..size].iter().all(|byte| *byte == marker)
        && line.get(size).copied() != Some(marker)
}

fn is_any_fence(line: &[u8], marker_size: u16) -> bool {
    MARKER_BYTES
        .iter()
        .copied()
        .any(|marker| is_fence(line, marker, marker_size))
}

fn parse_diff3(bytes: &[u8], marker_size: u16) -> Result<Vec<ConflictChunk>, String> {
    let lines = split_lines(bytes);
    let mut chunks = Vec::new();
    let mut stable = Vec::new();
    let mut index = 0;

    while index < lines.len() {
        if !is_fence(&lines[index], b'<', marker_size) {
            if is_any_fence(&lines[index], marker_size) {
                return Err("malformed diff3 output: unexpected fence".to_owned());
            }
            stable.push(lines[index].clone());
            index += 1;
            continue;
        }

        if !stable.is_empty() {
            chunks.push(ConflictChunk::Stable {
                bytes: join_lines(&stable),
            });
            stable.clear();
        }
        index += 1;

        let ours_start = index;
        while index < lines.len() && !is_fence(&lines[index], b'|', marker_size) {
            if is_any_fence(&lines[index], marker_size) {
                return Err("malformed diff3 output: missing base fence".to_owned());
            }
            index += 1;
        }
        if index == lines.len() {
            return Err("malformed diff3 output: missing base fence".to_owned());
        }
        let ours = join_lines(&lines[ours_start..index]);
        index += 1;

        let base_start = index;
        while index < lines.len() && !is_fence(&lines[index], b'=', marker_size) {
            if is_any_fence(&lines[index], marker_size) {
                return Err("malformed diff3 output: missing separator fence".to_owned());
            }
            index += 1;
        }
        if index == lines.len() {
            return Err("malformed diff3 output: missing separator fence".to_owned());
        }
        let base = join_lines(&lines[base_start..index]);
        index += 1;

        let theirs_start = index;
        while index < lines.len() && !is_fence(&lines[index], b'>', marker_size) {
            if is_any_fence(&lines[index], marker_size) {
                return Err("malformed diff3 output: missing closing fence".to_owned());
            }
            index += 1;
        }
        if index == lines.len() {
            return Err("malformed diff3 output: missing closing fence".to_owned());
        }
        let theirs = join_lines(&lines[theirs_start..index]);
        index += 1;

        chunks.push(ConflictChunk::Conflict {
            id: conflict_chunk_id(Some(&base), Some(&ours), Some(&theirs)),
            base: Some(base),
            ours: Some(ours),
            theirs: Some(theirs),
        });
    }

    if !stable.is_empty() {
        chunks.push(ConflictChunk::Stable {
            bytes: join_lines(&stable),
        });
    }
    Ok(chunks)
}

#[cfg(test)]
mod tests {
    use super::{chunks_of, ConflictChunk};
    use super::{conflict_chunk_id, ChunkDecision};
    use std::collections::BTreeMap;

    fn stable_bytes(chunk: &ConflictChunk) -> &[u8] {
        match chunk {
            ConflictChunk::Stable { bytes } => bytes,
            ConflictChunk::Conflict { .. } => panic!("expected stable chunk"),
        }
    }

    #[test]
    fn derives_two_conflicts_with_stable_bytes_and_content_ids() -> Result<(), String> {
        let result = chunks_of(
            Some(b"top\nORIG\nmid\nORIG2\nbot\n"),
            Some(b"top\nAAA\nmid\nXXX\nbot\n"),
            Some(b"top\nBBB\nmid\nYYY\nbot\n"),
        )?;

        assert_eq!(result.marker_size, 7);
        assert_eq!(result.chunks.len(), 5);
        assert_eq!(stable_bytes(&result.chunks[0]), b"top\n");
        assert_eq!(stable_bytes(&result.chunks[2]), b"mid\n");
        assert_eq!(stable_bytes(&result.chunks[4]), b"bot\n");

        match &result.chunks[1] {
            ConflictChunk::Conflict {
                id,
                base,
                ours,
                theirs,
            } => {
                assert_eq!(id, "2aa5a044316fef5200fea83f8712c2fd358fef2d");
                assert_eq!(base.as_deref(), Some(b"ORIG\n".as_slice()));
                assert_eq!(ours.as_deref(), Some(b"AAA\n".as_slice()));
                assert_eq!(theirs.as_deref(), Some(b"BBB\n".as_slice()));
            }
            ConflictChunk::Stable { .. } => panic!("expected first conflict"),
        }

        match &result.chunks[3] {
            ConflictChunk::Conflict {
                id,
                base,
                ours,
                theirs,
            } => {
                assert_eq!(id, "60b29b5dd7f80b16c4211c8ea70fddfaa575d105");
                assert_eq!(base.as_deref(), Some(b"ORIG2\n".as_slice()));
                assert_eq!(ours.as_deref(), Some(b"XXX\n".as_slice()));
                assert_eq!(theirs.as_deref(), Some(b"YYY\n".as_slice()));
            }
            ConflictChunk::Stable { .. } => panic!("expected second conflict"),
        }
        Ok(())
    }

    #[test]
    fn preserves_absent_side_and_distinguishes_it_from_empty_present_side() -> Result<(), String> {
        let absent = chunks_of(Some(b"base\n"), None, Some(b"theirs\n"))?;
        let empty = chunks_of(Some(b"base\n"), Some(b""), Some(b"theirs\n"))?;

        assert_eq!(absent.chunks.len(), 1);
        assert_eq!(empty.chunks.len(), 1);

        let absent_id = match &absent.chunks[0] {
            ConflictChunk::Conflict {
                id,
                base,
                ours,
                theirs,
            } => {
                assert_eq!(base.as_deref(), Some(b"base\n".as_slice()));
                assert_eq!(*ours, None);
                assert_eq!(theirs.as_deref(), Some(b"theirs\n".as_slice()));
                id
            }
            ConflictChunk::Stable { .. } => panic!("expected absent-side conflict"),
        };
        assert_eq!(
            absent_id,
            &conflict_chunk_id(Some(b"base\n"), None, Some(b"theirs\n"))
        );

        let empty_id = match &empty.chunks[0] {
            ConflictChunk::Conflict { id, ours, .. } => {
                assert_eq!(ours.as_deref(), Some(b"".as_slice()));
                id
            }
            ConflictChunk::Stable { .. } => panic!("expected empty-side conflict"),
        };
        assert_ne!(absent_id, empty_id);
        Ok(())
    }

    #[test]
    fn grows_marker_size_past_marker_like_content() -> Result<(), String> {
        let result = chunks_of(
            Some(b"top\nBASE\n"),
            Some(b"top\n========\nAAA\n"),
            Some(b"top\n========\nBBB\n"),
        )?;

        assert_eq!(result.marker_size, 9);
        assert!(result.chunks.iter().any(|chunk| {
            matches!(
                chunk,
                ConflictChunk::Conflict {
                    ours: Some(ours),
                    theirs: Some(theirs),
                    ..
                } if ours == b"========\nAAA\n" && theirs == b"========\nBBB\n"
            )
        }));
        Ok(())
    }

    #[test]
    fn preserves_clean_bytes_without_a_final_newline() -> Result<(), String> {
        let result = chunks_of(Some(b"same"), Some(b"same"), Some(b"same"))?;

        assert_eq!(
            result.chunks,
            vec![ConflictChunk::Stable {
                bytes: b"same".to_vec()
            }]
        );
        Ok(())
    }

    #[test]
    fn rejects_marker_sizes_that_do_not_fit_u16() -> Result<(), String> {
        let content = vec![b'='; u16::MAX as usize];
        let error = match chunks_of(Some(&content), Some(b"ours\n"), Some(b"theirs\n")) {
            Ok(_) => return Err("oversized marker was unexpectedly accepted".to_owned()),
            Err(error) => error,
        };

        assert!(error.contains("marker size"));
        assert!(error.contains("u16"));
        Ok(())
    }

    #[test]
    fn partial_and_final_projections_preserve_stable_bytes() -> Result<(), String> {
        let chunks = chunks_of(
            Some(b"top\nORIG\nmid\nORIG2\nbot\n"),
            Some(b"top\nAAA\nmid\nXXX\nbot\n"),
            Some(b"top\nBBB\nmid\nYYY\nbot\n"),
        )?;
        let mut decisions = BTreeMap::from([(
            "2aa5a044316fef5200fea83f8712c2fd358fef2d".to_owned(),
            ChunkDecision {
                kind: "take-ref".to_owned(),
                r#ref: "ours".to_owned(),
            },
        )]);
        assert_eq!(
            chunks.project(&decisions, Some("main"), Some("topic"))?,
            super::ChunkProjection::Pending(
                b"top\nAAA\nmid\n<<<<<<< main\nXXX\n=======\nYYY\n>>>>>>> topic\nbot\n".to_vec()
            )
        );
        decisions.insert(
            "60b29b5dd7f80b16c4211c8ea70fddfaa575d105".to_owned(),
            ChunkDecision {
                kind: "take-ref".to_owned(),
                r#ref: "theirs".to_owned(),
            },
        );
        assert_eq!(
            chunks.project(&decisions, None, None)?,
            super::ChunkProjection::Content(b"top\nAAA\nmid\nYYY\nbot\n".to_vec())
        );
        Ok(())
    }

    #[test]
    fn accepting_an_absent_side_deletes_the_file() -> Result<(), String> {
        let chunks = chunks_of(Some(b"base\n"), None, Some(b"incoming\n"))?;
        let id = match &chunks.chunks[0] {
            ConflictChunk::Conflict { id, .. } => id.clone(),
            _ => panic!("expected one whole-file conflict"),
        };
        let decisions = BTreeMap::from([(
            id,
            ChunkDecision {
                kind: "take-ref".to_owned(),
                r#ref: "ours".to_owned(),
            },
        )]);
        assert_eq!(
            chunks.project(&decisions, None, None)?,
            super::ChunkProjection::Deleted
        );
        Ok(())
    }
}
