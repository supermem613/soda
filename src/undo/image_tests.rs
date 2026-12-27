use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use git2::{Repository, Signature};

use super::{
    blob_id, cleanup_snapshot_roots, read_snapshot_manifest, write_recovery_image, ImageEntry,
    RecoveryPayload, SnapshotManifest, SNAPSHOT_KIND, SNAPSHOT_VERSION,
};
use crate::sidecar::PendingState;
use crate::snapshot::{
    capture_snapshot_reusing, capture_snapshot_scoped, CaptureReuse, KnownFile,
    SnapshotCaptureInput,
};
use crate::test_support::{Required, RequiredErr};

struct Fixture {
    directory: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("soda-recovery-image-{}", uuid::Uuid::new_v4()));
        let fixture = Self { directory };
        Repository::init(fixture.repo()).required("initialize fixture repository");
        fs::create_dir_all(fixture.snapshots()).required("create snapshot root");
        fixture
    }

    fn repo(&self) -> PathBuf {
        self.directory.join("repo")
    }

    fn workspace(&self) -> PathBuf {
        self.repo().join(".sd")
    }

    fn snapshots(&self) -> PathBuf {
        super::snapshot_root(self.workspace())
    }

    fn commit(&self, path: &str, bytes: &[u8]) -> String {
        fs::write(self.repo().join(path), bytes).required("write committed file");
        let repository = Repository::open(self.repo()).required("open fixture repository");
        let mut index = repository.index().required("open fixture index");
        index.add_path(Path::new(path)).required("stage file");
        let tree = index.write_tree().required("write tree");
        index.write().required("write index");
        let tree = repository.find_tree(tree).required("find tree");
        let author = Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
        let parent = repository
            .head()
            .ok()
            .and_then(|head| head.peel_to_commit().ok());
        let parents = parent.iter().collect::<Vec<_>>();
        repository
            .commit(Some("HEAD"), &author, &author, "commit", &tree, &parents)
            .required("commit file")
            .to_string()
    }

    fn capture(&self, name: &str, head: &str, reuse: &CaptureReuse<'_>) -> SnapshotManifest {
        let pending = PendingState {
            version: 2,
            changelists: indexmap::IndexMap::new(),
            chunk_ownership: None,
            ownership: None,
            transition: None,
        };
        capture_snapshot_reusing(
            &self.snapshots().join(name),
            &SnapshotCaptureInput {
                workspace_root: &self.workspace(),
                repo_root: &self.repo(),
                worktree: "main",
                head: Some(head),
                ref_name: None,
                created_at: "1",
                pending: &pending,
                sidequests_json: b"",
                state_info: Some("state"),
            },
            Some(&["file.txt".to_owned()]),
            reuse,
        )
        .required("capture image")
    }

    fn has_pin(&self, name: &str) -> bool {
        Repository::open(self.repo())
            .required("open fixture repository")
            .find_reference(&format!("refs/sd/ops/{name}"))
            .is_ok()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn manifest() -> SnapshotManifest {
    SnapshotManifest {
        version: SNAPSHOT_VERSION,
        kind: SNAPSHOT_KIND.to_owned(),
        created_at: "1".to_owned(),
        repo_root: "repo".to_owned(),
        worktree: "main".to_owned(),
        head: None,
        ref_name: None,
        state_hash: "state".to_owned(),
        workspace_files: Vec::new(),
        worktree_files: Vec::new(),
        deleted_worktree_files: Vec::new(),
        sidequests: Vec::new(),
    }
}

fn entry(rel: &str, bytes: &'static [u8]) -> ImageEntry<'static> {
    ImageEntry::new(rel.to_owned(), Cow::Borrowed(bytes)).required("create image entry")
}

fn read(image: &Path, rel: &str) -> std::io::Result<Vec<u8>> {
    RecoveryPayload::open(image)
        .required("open image")
        .read(rel)
}

#[test]
fn an_image_returns_exact_binary_bytes() {
    let fixture = Fixture::new();
    let image = fixture.snapshots().join("event-before");
    let bytes: &[u8] = b"\0a\r\nb\n\xff\n";
    let entries = [entry("worktree/a", bytes), entry("worktree/b", b"")];
    write_recovery_image(&image, &manifest(), &entries, None, None).required("write image");
    assert_eq!(read(&image, "worktree/a").required("read a"), bytes);
    assert_eq!(read(&image, "worktree/b").required("read b"), b"");
}

#[test]
fn every_single_byte_change_is_detected() {
    let fixture = Fixture::new();
    let image = fixture.snapshots().join("event-before");
    let entries = [entry("worktree/a", b"saved content")];
    write_recovery_image(&image, &manifest(), &entries, None, None).required("write image");
    let good = fs::read(&image).required("read image file");
    assert_eq!(
        read(&image, "worktree/a").required("read saved content"),
        b"saved content"
    );
    for index in 0..good.len() {
        let mut damaged = good.clone();
        damaged[index] ^= 1;
        fs::write(&image, &damaged).required("write damaged image");
        let result = RecoveryPayload::open(&image)
            .map_err(|error| error.to_string())
            .and_then(|payload| {
                payload
                    .read("worktree/a")
                    .map_err(|error| error.to_string())
            });
        assert!(result.is_err(), "byte {index} changed without an error");
    }
    for length in 0..good.len() {
        fs::write(&image, &good[..length]).required("write truncated image");
        let result = RecoveryPayload::open(&image)
            .map_err(|error| error.to_string())
            .and_then(|payload| {
                payload
                    .read("worktree/a")
                    .map_err(|error| error.to_string())
            });
        assert!(result.is_err(), "length {length} passed without an error");
    }
}

#[test]
fn an_after_image_stores_only_the_difference() {
    let fixture = Fixture::new();
    let before = fixture.snapshots().join("event-before");
    let after = fixture.snapshots().join("event-after");
    let entries = [
        entry("worktree/same", b"unchanged content that must not repeat"),
        entry("worktree/edit", b"old"),
        entry("worktree/gone", b"gone"),
    ];
    write_recovery_image(&before, &manifest(), &entries, None, None).required("write before");
    let entries = [
        entry("worktree/same", b"unchanged content that must not repeat"),
        entry("worktree/edit", b"new"),
    ];
    write_recovery_image(&after, &manifest(), &entries, Some(&before), None)
        .required("write after");

    assert_eq!(
        read(&after, "worktree/same").required("read shared content"),
        b"unchanged content that must not repeat"
    );
    assert_eq!(read(&after, "worktree/edit").required("read edit"), b"new");
    assert_eq!(read(&before, "worktree/edit").required("read old"), b"old");
    assert!(read(&after, "worktree/gone").is_err());
    let rels = read_snapshot_manifest(&after)
        .required("read after manifest")
        .worktree_files
        .into_iter()
        .map(|reference| reference.rel)
        .collect::<Vec<_>>();
    assert_eq!(rels, ["worktree/edit", "worktree/same"]);
    let stored = fs::read(&after).required("read after file");
    assert!(!String::from_utf8_lossy(&stored).contains("must not repeat"));
}

#[test]
fn unsafe_payload_paths_are_refused() {
    for rel in ["", "../outside", "worktree/../../outside", "/absolute"] {
        ImageEntry::new(rel.to_owned(), Cow::Borrowed(b"x"))
            .map(|entry| entry.rel().to_owned())
            .required_err("an unsafe payload path must be refused");
    }
}

#[test]
fn committed_content_is_reused_and_its_commit_is_pinned_until_cleanup() {
    let fixture = Fixture::new();
    let head = fixture.commit("file.txt", b"committed\n");
    fixture.capture("event-after", &head, &CaptureReuse::default());
    let image = fixture.snapshots().join("event-after");
    assert_eq!(
        read(&image, "worktree/file.txt").required("read committed content"),
        b"committed\n"
    );
    let stored = fs::read(&image).required("read image file");
    assert!(!String::from_utf8_lossy(&stored).contains("committed\n"));
    assert!(fixture.has_pin("event-after"));

    cleanup_snapshot_roots(fixture.snapshots(), std::slice::from_ref(&image))
        .required("remove image");
    assert!(!image.exists());
    assert!(!fixture.has_pin("event-after"));
}

#[test]
fn uncommitted_content_is_stored_even_when_git_has_a_loose_copy() {
    let fixture = Fixture::new();
    let head = fixture.commit("file.txt", b"committed\n");
    fs::write(fixture.repo().join("file.txt"), b"uncommitted\n").required("edit file");
    // An unreachable object can disappear at any time, so the image must not depend on it.
    Repository::open(fixture.repo())
        .required("open fixture repository")
        .blob(b"uncommitted\n")
        .required("write unreachable object");
    fixture.capture("event-before", &head, &CaptureReuse::default());
    let stored = fs::read(fixture.snapshots().join("event-before")).required("read image file");
    assert!(String::from_utf8_lossy(&stored).contains("uncommitted\n"));
    // Undo returns to this commit, so it needs a ref even when it supplies no content.
    assert!(fixture.has_pin("event-before"));
}

#[test]
fn a_file_that_changed_after_the_read_is_read_again() {
    let fixture = Fixture::new();
    let head = fixture.commit("file.txt", b"first\n");
    let path = fixture.repo().join("file.txt");
    let known = BTreeMap::from([(
        "file.txt".to_owned(),
        KnownFile {
            bytes: b"first\n".to_vec(),
            metadata: fs::symlink_metadata(&path).required("read metadata"),
            committed: blob_id(b"first\n").required("hash content"),
        },
    )]);
    fs::write(&path, b"changed later\n").required("change file");
    let reuse = CaptureReuse {
        files: Some(&known),
        base: None,
        also: &[],
    };
    fixture.capture("event-before", &head, &reuse);
    assert_eq!(
        read(
            &fixture.snapshots().join("event-before"),
            "worktree/file.txt"
        )
        .required("read changed content"),
        b"changed later\n"
    );
}

#[test]
fn a_missing_git_object_stops_the_read() {
    let fixture = Fixture::new();
    let image = fixture.snapshots().join("event-after");
    let mut missing = entry("worktree/file.txt", b"never written to Git");
    missing.in_git = true;
    write_recovery_image(&image, &manifest(), &[missing], None, None).required("write image");
    let payload = RecoveryPayload::open(&image).required("open image");
    let error = payload
        .require("worktree/file.txt")
        .required_err("a missing object must stop the restore");
    assert!(error.to_string().contains("is damaged"), "{error}");
}

#[test]
fn scoped_capture_writes_one_file() {
    let fixture = Fixture::new();
    let head = fixture.commit("file.txt", b"committed\n");
    let pending = PendingState {
        version: 2,
        changelists: indexmap::IndexMap::new(),
        chunk_ownership: None,
        ownership: None,
        transition: None,
    };
    let image = fixture.snapshots().join("event-before");
    let captured = capture_snapshot_scoped(
        &image,
        &SnapshotCaptureInput {
            workspace_root: &fixture.workspace(),
            repo_root: &fixture.repo(),
            worktree: "main",
            head: Some(&head),
            ref_name: None,
            created_at: "1",
            pending: &pending,
            sidequests_json: b"",
            state_info: Some("state"),
        },
        &["file.txt".to_owned()],
    )
    .required("capture image");
    assert!(image.is_file());
    assert_eq!(
        read_snapshot_manifest(&image).required("read manifest"),
        captured
    );
}
