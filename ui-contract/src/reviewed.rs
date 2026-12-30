//! Content-keyed Reviewed state for native diff files.

use std::collections::HashSet;

use crate::TextFile;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum SourceIdentity {
    WorkingSet,
    Sidequest { name: String },
    History { oid: String },
    Unspecified,
}

impl SourceIdentity {
    pub fn from_catalogue_id(id: &str) -> Self {
        match id.strip_prefix("sidequest:") {
            Some(name) => Self::Sidequest {
                name: name.to_owned(),
            },
            None => Self::History { oid: id.to_owned() },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ReviewedDiffOptions {
    pub all_lines: bool,
    pub ignore_whitespace: bool,
    pub show_whitespace: bool,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ReviewedKey {
    source_identity: SourceIdentity,
    changelist: String,
    path: String,
    old_sha256: [u8; 32],
    new_sha256: [u8; 32],
    options: ReviewedDiffOptions,
}

fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

#[derive(Default)]
pub struct ReviewedTracker {
    reviewed: HashSet<ReviewedKey>,
}

impl ReviewedTracker {
    pub fn key_for(
        source_identity: &SourceIdentity,
        changelist: &str,
        file: &TextFile,
        options: ReviewedDiffOptions,
    ) -> ReviewedKey {
        ReviewedKey {
            source_identity: source_identity.clone(),
            changelist: changelist.to_owned(),
            path: file.normalized_path(),
            old_sha256: sha256_bytes(file.old.text().as_bytes()),
            new_sha256: sha256_bytes(file.new.text().as_bytes()),
            options,
        }
    }

    pub fn is_reviewed(&self, key: &ReviewedKey) -> bool {
        self.reviewed.contains(key)
    }

    pub fn toggle(&mut self, key: ReviewedKey) -> bool {
        if self.reviewed.remove(&key) {
            false
        } else {
            self.reviewed.insert(key);
            true
        }
    }

    pub fn file_flags(
        &self,
        source_identity: &SourceIdentity,
        files: &[TextFile],
        identities: &[(String, String)],
        options: ReviewedDiffOptions,
    ) -> Vec<bool> {
        files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let cl = identities.get(index).map_or("", |(_, cl)| cl.as_str());
                let key = Self::key_for(source_identity, cl, file, options);
                self.is_reviewed(&key)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::{DisplayRow, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset};

    use super::*;

    fn file(path: &str, old: &str, new: &str) -> TextFile {
        let old_span = SourceLine {
            number: 1,
            start: Utf8Offset(0),
            end: Utf8Offset(old.len()),
        };
        let new_span = SourceLine {
            number: 1,
            start: Utf8Offset(0),
            end: Utf8Offset(new.len()),
        };
        TextFile {
            path: path.to_owned(),
            status: None,
            notice: None,
            old: TextSnapshot::new(old.to_owned()),
            new: TextSnapshot::new(new.to_owned()),
            rows: vec![DisplayRow {
                kind: RowKind::Context,
                old: Some(old_span),
                new: Some(new_span),
            }],
        }
    }

    fn default_opts() -> ReviewedDiffOptions {
        ReviewedDiffOptions {
            all_lines: true,
            ignore_whitespace: false,
            show_whitespace: false,
        }
    }

    #[test]
    fn toggle_tracks_files_independently_and_invalidates_on_content_change() {
        let mut tracker = ReviewedTracker::default();
        let src = SourceIdentity::WorkingSet;
        let a_v1 = file("src/a.rs", "old\n", "new\n");
        let b_v1 = file("src/b.rs", "old\n", "new\n");
        let opts = default_opts();

        let key_a1 = ReviewedTracker::key_for(&src, "default", &a_v1, opts);
        assert!(tracker.toggle(key_a1.clone()));
        assert!(tracker.is_reviewed(&key_a1));
        assert!(!tracker.is_reviewed(&ReviewedTracker::key_for(&src, "default", &b_v1, opts)));

        // A 1-byte content change invalidates Reviewed state.
        let a_v2 = file("src/a.rs", "old\n", "new!\n");
        let key_a2 = ReviewedTracker::key_for(&src, "default", &a_v2, opts);
        assert!(!tracker.is_reviewed(&key_a2));

        // Returning to exact prior bytes restores Reviewed state.
        assert!(tracker.is_reviewed(&key_a1));
        assert!(!tracker.toggle(key_a1.clone()));
        assert!(!tracker.is_reviewed(&key_a1));
    }

    #[test]
    fn invalidates_on_source_identity_changelist_and_diff_options_change() {
        let mut tracker = ReviewedTracker::default();
        let working = SourceIdentity::WorkingSet;
        let history = SourceIdentity::History {
            oid: "1111111111111111111111111111111111111111".to_owned(),
        };
        let f = file("src/a.rs", "old\n", "new\n");
        let base_opts = default_opts();

        let key_working = ReviewedTracker::key_for(&working, "default", &f, base_opts);
        assert!(tracker.toggle(key_working.clone()));

        // Different comparison source invalidates reviewed state.
        assert!(!tracker.is_reviewed(&ReviewedTracker::key_for(
            &history, "default", &f, base_opts
        )));
        // Different changelist invalidates reviewed state.
        assert!(!tracker.is_reviewed(&ReviewedTracker::key_for(
            &working,
            "feature-cl",
            &f,
            base_opts
        )));
        // Each diff option change invalidates reviewed state.
        assert!(!tracker.is_reviewed(&ReviewedTracker::key_for(
            &working,
            "default",
            &f,
            ReviewedDiffOptions {
                all_lines: false,
                ..base_opts
            }
        )));
        assert!(!tracker.is_reviewed(&ReviewedTracker::key_for(
            &working,
            "default",
            &f,
            ReviewedDiffOptions {
                ignore_whitespace: true,
                ..base_opts
            }
        )));
        assert!(!tracker.is_reviewed(&ReviewedTracker::key_for(
            &working,
            "default",
            &f,
            ReviewedDiffOptions {
                show_whitespace: true,
                ..base_opts
            }
        )));
        // Exact original key remains reviewed.
        assert!(tracker.is_reviewed(&key_working));
    }
}
