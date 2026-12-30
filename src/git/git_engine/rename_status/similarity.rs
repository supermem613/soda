//! Similarity of two files, scored as libgit2 scores a rename.
//!
//! WHY: libgit2 does not export its comparison. It also starts the comparison of all pairs again
//! each time a better pair replaces an earlier one, which takes seconds for files that share a
//! template.

/// The number of smallest and of largest line hashes that describe a file, as in libgit2.
const SAMPLE: usize = 127;
/// libgit2 divides a longer line into runs of this length.
const MAX_RUN: usize = 80;
/// Files of this size or less are compared even when their sizes are very different.
const SMALL_FILE: u64 = 127;

pub(super) struct Signature {
    smallest: Vec<u32>,
    largest: Vec<u32>,
    has_lines: bool,
}

impl Signature {
    pub(super) fn new(bytes: &[u8]) -> Self {
        let mut hashes = Vec::new();
        let mut has_lines = false;
        for line in bytes.split_inclusive(|byte| matches!(byte, b'\n' | 0)) {
            let text = match line.split_last() {
                Some((b'\n' | 0, text)) => {
                    has_lines = true;
                    text
                }
                _ => line,
            };
            let indent = text
                .iter()
                .take_while(|byte| matches!(byte, b' ' | b'\t' | b'\r' | 0x0b | 0x0c))
                .count();
            let mut length = 0;
            let mut hash = HASH_START;
            for byte in text[indent..].iter().filter(|byte| **byte != b'\r') {
                hash = (hash << 5)
                    .wrapping_sub(hash)
                    .wrapping_add(u64::from(*byte));
                length += 1;
                if length == MAX_RUN {
                    hashes.push(low_half(hash));
                    length = 0;
                    hash = HASH_START;
                }
            }
            if length > 0 {
                hashes.push(low_half(hash));
            }
        }
        hashes.sort_unstable();
        let largest = if hashes.len() > SAMPLE {
            hashes[hashes.len() - SAMPLE..].to_vec()
        } else {
            Vec::new()
        };
        hashes.truncate(SAMPLE);
        Self {
            smallest: hashes,
            largest,
            has_lines,
        }
    }

    /// Returns 0 for files with nothing in common and 100 for equal files.
    pub(super) fn score(&self, other: &Self) -> u8 {
        if self.smallest.is_empty() && other.smallest.is_empty() {
            return if self.has_lines || other.has_lines {
                0
            } else {
                100
            };
        }
        let smallest = overlap(&self.smallest, &other.smallest);
        if self.largest.is_empty() || other.largest.is_empty() {
            smallest
        } else {
            smallest.midpoint(overlap(&self.largest, &other.largest))
        }
    }
}

const HASH_START: u64 = 0x0123_4567_8ABC_DEF0;

fn low_half(hash: u64) -> u32 {
    let [a, b, c, d, ..] = hash.to_le_bytes();
    u32::from_le_bytes([a, b, c, d])
}

fn overlap(left: &[u32], right: &[u32]) -> u8 {
    let (mut i, mut j, mut equal) = (0, 0, 0);
    while i < left.len() && j < right.len() {
        let (a, b) = (left[i], right[j]);
        equal += usize::from(a == b);
        i += usize::from(a <= b);
        j += usize::from(b <= a);
    }
    u8::try_from(200 * equal / (left.len() + right.len())).unwrap_or(100)
}

/// Returns false when one file is more than eight times as large as the other file.
pub(super) fn sizes_are_near(left: u64, right: u64) -> bool {
    left <= SMALL_FILE || right <= SMALL_FILE || (left <= right * 8 && right <= left * 8)
}

#[cfg(test)]
mod tests {
    use super::{sizes_are_near, Signature};

    fn score(left: &str, right: &str) -> u8 {
        Signature::new(left.as_bytes()).score(&Signature::new(right.as_bytes()))
    }

    #[test]
    fn a_score_counts_the_common_lines() {
        assert_eq!(score("a\nb\nc\nd\n", "a\nb\nc\nd\n"), 100);
        assert_eq!(score("a\nb\nc\nd\n", "a\nb\nx\ny\n"), 50);
        assert_eq!(score("a\nb\n", "x\ny\n"), 0);
    }

    #[test]
    fn line_endings_indent_and_empty_lines_do_not_change_a_score() {
        assert_eq!(score("a\nb\n", "  a\r\n\r\n\tb\r\n"), 100);
        assert_eq!(score("", ""), 100);
        assert_eq!(score("", "\n"), 0);
    }

    #[test]
    fn a_large_file_is_compared_by_samples_from_both_ends() {
        let text = |from: usize| {
            (from..from + 2_000)
                .map(|line| format!("line {line} {}\n", line * 7919))
                .collect::<String>()
        };
        assert_eq!(score(&text(0), &text(0)), 100);
        assert!(score(&text(0), &text(100)) > 80);
        assert!(score(&text(0), &text(1_800)) < 30);
    }

    #[test]
    fn sizes_are_near_up_to_eight_times() {
        assert!(sizes_are_near(1_000, 8_000));
        assert!(!sizes_are_near(1_000, 8_001));
        assert!(sizes_are_near(1, 1_000_000));
    }
}
