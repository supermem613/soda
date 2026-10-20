#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::OwnedDir;
use git2::{build::CheckoutBuilder, Index, IndexEntry, IndexTime, Oid, Repository, Signature};
use soda_rs::git_engine::{GitRepository, GitRepositoryError};
use std::{fs, path::Path};

fn object_ids(repository: &Repository) -> std::collections::BTreeSet<Oid> {
    let mut ids = std::collections::BTreeSet::new();
    repository
        .odb()
        .unwrap()
        .foreach(|oid| {
            ids.insert(*oid);
            true
        })
        .unwrap();
    ids
}

struct Fixture {
    owned: OwnedDir,
    repository: Repository,
    start: Oid,
    target: Oid,
}

impl Fixture {
    fn new(current: &[(&str, &[u8])], target: &[(&str, &[u8])]) -> Self {
        let owned = OwnedDir::new("soda-materialization");
        let repository = Repository::init(owned.path()).unwrap();
        let mut config = repository.config().unwrap();
        for (key, value) in [
            ("core.autocrlf", "false"),
            ("core.filemode", "false"),
            ("core.symlinks", "false"),
        ] {
            config.set_str(key, value).unwrap();
        }
        let empty = owned.path().join("empty-attributes");
        fs::write(&empty, b"").unwrap();
        config
            .set_str("core.attributesfile", empty.to_str().unwrap())
            .unwrap();
        let start = commit(&repository, current, None);
        let target = commit(&repository, target, Some(start));
        repository
            .reference("refs/heads/main", start, true, "fixture")
            .unwrap();
        repository.set_head("refs/heads/main").unwrap();
        let tree = repository.find_commit(start).unwrap().tree().unwrap();
        repository
            .checkout_tree(
                tree.as_object(),
                Some(CheckoutBuilder::new().force().disable_filters(true)),
            )
            .unwrap();
        let mut index = repository.index().unwrap();
        index.read_tree(&tree).unwrap();
        index.write().unwrap();
        drop(tree);
        Self {
            owned,
            repository,
            start,
            target,
        }
    }

    fn root(&self) -> &Path {
        self.owned.path()
    }

    fn driver(&self, name: &str, operation: &str) {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        let mut config = self.repository.config().unwrap();
        config
            .set_str(
                &format!("filter.{name}.smudge"),
                &format!("node \"{}\" {operation}", script.display()),
            )
            .unwrap();
        config
            .set_bool(&format!("filter.{name}.required"), true)
            .unwrap();
        config
            .set_str(&format!("filter.{name}.process"), "")
            .unwrap();
    }

    fn index_bytes(&self) -> Vec<u8> {
        fs::read(self.repository.path().join("index")).unwrap()
    }

    fn clean_driver(&self, name: &str, operation: &str) {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        self.repository
            .config()
            .unwrap()
            .set_str(
                &format!("filter.{name}.clean"),
                &format!("node \"{}\" {operation}", script.display()),
            )
            .unwrap();
    }

    fn native(&self, path: &str) {
        let tree = self
            .repository
            .find_commit(self.target)
            .unwrap()
            .tree()
            .unwrap();
        self.repository
            .checkout_tree(
                tree.as_object(),
                Some(
                    CheckoutBuilder::new()
                        .force()
                        .disable_filters(true)
                        .path(path),
                ),
            )
            .unwrap();
    }

    fn cleanup(mut self) {
        drop(self.repository);
        self.owned.cleanup().unwrap();
        println!("MATERIALIZATION_CLEANUP=removed-owned-root");
    }
}

fn commit(repository: &Repository, files: &[(&str, &[u8])], parent: Option<Oid>) -> Oid {
    let files: Vec<_> = files
        .iter()
        .map(|(path, bytes)| (*path, *bytes, 0o100644))
        .collect();
    commit_modes(repository, &files, parent)
}

fn commit_modes(repository: &Repository, files: &[(&str, &[u8], u32)], parent: Option<Oid>) -> Oid {
    let mut index = Index::new().unwrap();
    for (path, bytes, mode) in files {
        index
            .add(&IndexEntry {
                ctime: IndexTime::new(0, 0),
                mtime: IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: *mode,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: repository.blob(bytes).unwrap(),
                flags: 0,
                flags_extended: 0,
                path: path.as_bytes().to_vec(),
            })
            .unwrap();
    }
    let tree = repository
        .find_tree(index.write_tree_to(repository).unwrap())
        .unwrap();
    let signature = Signature::now("Marcus Markiewicz", "audit@example.invalid").unwrap();
    let parent = parent.map(|oid| repository.find_commit(oid).unwrap());
    repository
        .commit(
            None,
            &signature,
            &signature,
            "owned materialization fixture",
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .unwrap()
}

#[test]
fn sdk_path_at_missing_target_deletion_and_noop() {
    let fixture = Fixture::new(
        &[("selected.txt", b"old\n"), ("keep.txt", b"keep\n")],
        &[("keep.txt", b"keep\n")],
    );
    let sdk = GitRepository::discover(fixture.root()).unwrap();
    sdk.checkout_path_at(fixture.target, "selected.txt")
        .unwrap();
    let index = Repository::open(fixture.root()).unwrap().index().unwrap();
    let paths: Vec<_> = index.iter().map(|entry| entry.path).collect();
    assert_eq!(paths, [b"keep.txt".to_vec()]);
    assert_eq!(
        fs::read(fixture.root().join("keep.txt")).unwrap(),
        b"keep\n"
    );
    let before = fixture.index_bytes();
    let second = sdk.checkout_path_at(fixture.target, "selected.txt");
    let after = fixture.index_bytes();
    let head = sdk.head_commit().unwrap();
    let start = fixture.start;
    drop(index);
    drop(sdk);
    fixture.cleanup();
    assert!(second.is_ok(), "ADAPTER_PATH_AT_ABSENT_NOOP: {second:?}");
    assert_eq!(after, before, "ADAPTER_PATH_AT_ABSENT_INDEX_BYTES");
    assert_eq!(head, start);
}

#[test]
fn sdk_path_at_current_source_failure_and_retry() {
    let current_attrs = b"scope/*.txt filter=owned\nscope/mm.txt filter=broken\n";
    let target_attrs = b"scope/*.txt -filter\n";
    let fixture = Fixture::new(
        &[
            (".gitattributes", current_attrs),
            ("scope/aa.txt", b"old aa\n"),
            ("scope/mm.txt", b"old mm\n"),
            ("scope/zz.txt", b"old zz\n"),
        ],
        &[
            (".gitattributes", target_attrs),
            ("scope/aa.txt", b"new aa\n"),
            ("scope/mm.txt", b"new mm\n"),
            ("scope/zz.txt", b"new zz\n"),
        ],
    );
    fixture.driver("owned", "smudge");
    fixture.driver("broken", "fail");
    let sdk = GitRepository::discover(fixture.root()).unwrap();
    let before = fixture.index_bytes();
    let objects = object_ids(&fixture.repository);
    let failure = sdk.checkout_path_at(fixture.target, "scope");
    let state = (
        fs::read(fixture.root().join("scope/aa.txt")).unwrap(),
        removed(&fixture.root().join("scope/mm.txt")),
        fs::read(fixture.root().join("scope/zz.txt")).unwrap(),
        fixture.index_bytes(),
        sdk.head_commit().unwrap(),
    );
    fixture.driver("broken", "smudge");
    let retry = sdk.checkout_path_at(fixture.target, "scope");
    let bytes = ["aa", "mm", "zz"]
        .map(|name| fs::read(fixture.root().join(format!("scope/{name}.txt"))).unwrap());
    let attrs = fs::read(fixture.root().join(".gitattributes")).unwrap();
    let after = Repository::open(fixture.root()).unwrap();
    let index = after.index().unwrap();
    let tree = after.find_commit(fixture.target).unwrap().tree().unwrap();
    let canonical = ["aa", "mm", "zz"].map(|name| {
        let path = format!("scope/{name}.txt");
        index.get_path(Path::new(&path), 0).unwrap().id
            == tree.get_path(Path::new(&path)).unwrap().id()
    });
    let unchanged_objects = object_ids(&after) == objects;
    drop(tree);
    drop(index);
    drop(after);
    drop(sdk);
    let start = fixture.start;
    fixture.cleanup();
    assert!(
        matches!(failure, Err(GitRepositoryError::CheckoutForm(
            soda_rs::checkout_form::CheckoutFormError::FilterFailed { ref operation, .. }
        )) if operation == "smudge"),
        "ADAPTER_PATH_AT_REQUIRED_SMUDGE: {failure:?}"
    );
    assert_eq!(
        state,
        (
            b"WORK:new aa\n".to_vec(),
            true,
            b"old zz\n".to_vec(),
            before,
            start
        )
    );
    assert!(retry.is_ok(), "{retry:?}");
    assert_eq!(
        bytes,
        [
            b"WORK:new aa\n".to_vec(),
            b"WORK:new mm\n".to_vec(),
            b"WORK:new zz\n".to_vec()
        ]
    );
    assert_eq!(attrs, current_attrs);
    assert_eq!(canonical, [true; 3]);
    assert!(unchanged_objects);
}

#[test]
fn sdk_native_unborn_head_force_control() {
    for native in [true, false] {
        let fixture = Fixture::new(&[("tracked.txt", b"old\n")], &[("tracked.txt", b"new\n")]);
        fixture.repository.set_head("refs/heads/unborn").unwrap();
        let result = if native {
            fixture.native("tracked.txt");
            Ok(())
        } else {
            GitRepository::discover(fixture.root())
                .unwrap()
                .checkout_path(fixture.target, "tracked.txt")
        };
        let bytes = fs::read(fixture.root().join("tracked.txt")).unwrap();
        let unborn = Repository::open(fixture.root())
            .unwrap()
            .head()
            .err()
            .unwrap()
            .code();
        fixture.cleanup();
        assert!(result.is_ok(), "MATERIALIZATION_NATIVE_UNBORN: {result:?}");
        assert_eq!(bytes, b"new\n");
        assert_eq!(unborn, git2::ErrorCode::UnbornBranch);
    }
}

#[derive(Clone, Copy, Debug)]
enum WholeAdapter {
    Branch,
    Detached,
    Reset,
    Merge,
    Restore,
}

impl WholeAdapter {
    fn run(self, sdk: &GitRepository, target: Oid) -> Result<(), GitRepositoryError> {
        match self {
            Self::Branch => sdk.checkout_branch("target"),
            Self::Detached => sdk.checkout_detached(target),
            Self::Reset => sdk.reset_hard(target),
            Self::Merge => sdk.merge_ff_only(target),
            Self::Restore => sdk.restore_head(&target.to_string(), Some("refs/heads/restored")),
        }
    }
}

fn whole_adapter_failure_and_retry(adapter: WholeAdapter) {
    let current_attrs = b"*.txt -filter\n";
    let target_attrs = b"*.txt filter=owned\nmm.txt filter=broken\n";
    let fixture = Fixture::new(
        &[
            (".gitattributes", current_attrs),
            ("aa.txt", b"old aa\n"),
            ("mm.txt", b"old mm\n"),
            ("zz.txt", b"old zz\n"),
        ],
        &[
            (".gitattributes", target_attrs),
            ("aa.txt", b"new aa\n"),
            ("mm.txt", b"new mm\n"),
            ("zz.txt", b"new zz\n"),
        ],
    );
    fixture
        .repository
        .branch(
            "target",
            &fixture.repository.find_commit(fixture.target).unwrap(),
            false,
        )
        .unwrap();
    fixture.driver("owned", "smudge");
    fixture.driver("broken", "fail");
    fixture.clean_driver("owned", "clean");
    fixture.clean_driver("broken", "clean");
    let refs = |repository: &Repository| {
        repository
            .references()
            .unwrap()
            .map(|reference| {
                let reference = reference.unwrap();
                (
                    reference.name().unwrap().to_owned(),
                    reference.target(),
                    reference.symbolic_target().unwrap().map(str::to_owned),
                )
            })
            .collect::<Vec<_>>()
    };
    let before_refs = refs(&fixture.repository);
    let before = fixture.index_bytes();
    let objects = object_ids(&fixture.repository);
    let sdk = GitRepository::discover(fixture.root()).unwrap();
    let failure = adapter.run(&sdk, fixture.target);
    let state = (
        fs::read(fixture.root().join("aa.txt")).unwrap(),
        removed(&fixture.root().join("mm.txt")),
        fs::read(fixture.root().join("zz.txt")).unwrap(),
        fixture.index_bytes(),
        sdk.head_commit().unwrap(),
    );
    let failure_refs = refs(&Repository::open(fixture.root()).unwrap());
    fixture.driver("broken", "smudge");
    let retry = adapter.run(&sdk, fixture.target);
    println!("ADAPTER_RETRY={adapter:?}: {retry:?}");
    let after = Repository::open(fixture.root()).unwrap();
    let bytes = ["aa", "mm", "zz"]
        .map(|name| fs::read(fixture.root().join(format!("{name}.txt"))).unwrap());
    let head = after.head().unwrap();
    let head_state = (head.target(), head.name().unwrap().to_owned());
    let index = after.index().unwrap();
    let target_tree = after.find_commit(fixture.target).unwrap().tree().unwrap();
    let canonical = ["aa", "mm", "zz"].map(|name| {
        let path = format!("{name}.txt");
        index.get_path(Path::new(&path), 0).unwrap().id
            == target_tree.get_path(Path::new(&path)).unwrap().id()
    });
    let unchanged_objects = object_ids(&after) == objects;
    let expected_ref = match adapter {
        WholeAdapter::Branch => "refs/heads/target",
        WholeAdapter::Detached => "HEAD",
        WholeAdapter::Restore => "refs/heads/restored",
        WholeAdapter::Reset | WholeAdapter::Merge => "refs/heads/main",
    };
    let start = fixture.start;
    let target = fixture.target;
    drop(target_tree);
    drop(index);
    drop(head);
    drop(after);
    drop(sdk);
    fixture.cleanup();
    assert!(
        matches!(failure, Err(GitRepositoryError::CheckoutForm(
                soda_rs::checkout_form::CheckoutFormError::FilterFailed { ref operation, .. }
            )) if operation == "smudge"),
        "ADAPTER_{adapter:?}_REQUIRED_SMUDGE: {failure:?}"
    );
    assert_eq!(
        state,
        (
            b"WORK:new aa\n".to_vec(),
            true,
            b"old zz\n".to_vec(),
            before,
            start
        )
    );
    assert_eq!(failure_refs, before_refs);
    assert!(retry.is_ok(), "{adapter:?}: {retry:?}");
    assert_eq!(
        bytes,
        [
            b"WORK:new aa\n".to_vec(),
            b"WORK:new mm\n".to_vec(),
            b"WORK:new zz\n".to_vec()
        ]
    );
    assert_eq!(head_state, (Some(target), expected_ref.to_owned()));
    assert_eq!(canonical, [true; 3]);
    assert!(unchanged_objects);
}

#[test]
fn sdk_adapter_branch_failure_and_retry() {
    whole_adapter_failure_and_retry(WholeAdapter::Branch);
}

#[test]
fn sdk_adapter_detached_failure_and_retry() {
    whole_adapter_failure_and_retry(WholeAdapter::Detached);
}

#[test]
fn sdk_adapter_reset_failure_and_retry() {
    whole_adapter_failure_and_retry(WholeAdapter::Reset);
}

#[test]
fn sdk_adapter_merge_failure_and_retry() {
    whole_adapter_failure_and_retry(WholeAdapter::Merge);
}

#[test]
fn sdk_adapter_restore_failure_and_retry() {
    whole_adapter_failure_and_retry(WholeAdapter::Restore);
}

#[test]
fn sdk_adapter_required_clean_admission() {
    for adapter in [
        WholeAdapter::Branch,
        WholeAdapter::Detached,
        WholeAdapter::Reset,
        WholeAdapter::Merge,
        WholeAdapter::Restore,
    ] {
        let fixture = Fixture::new(
            &[
                (".gitattributes", b"*.txt filter=admit\n"),
                ("tracked.txt", b"old\n"),
            ],
            &[
                (".gitattributes", b"*.txt -filter\n"),
                ("tracked.txt", b"new\n"),
            ],
        );
        fixture
            .repository
            .branch(
                "target",
                &fixture.repository.find_commit(fixture.target).unwrap(),
                false,
            )
            .unwrap();
        fixture.driver("admit", "smudge");
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("checkout_filter_fixture.mjs");
        fixture
            .repository
            .config()
            .unwrap()
            .set_str(
                "filter.admit.clean",
                &format!("node \"{}\" fail", script.display()),
            )
            .unwrap();
        fs::write(fixture.root().join("tracked.txt"), b"WORK:dirty old\n").unwrap();
        let sdk = GitRepository::discover(fixture.root()).unwrap();
        let before = fixture.index_bytes();
        let result = adapter.run(&sdk, fixture.target);
        let state = (
            fs::read(fixture.root().join("tracked.txt")).unwrap(),
            fs::read(fixture.root().join(".gitattributes")).unwrap(),
            fixture.index_bytes(),
            sdk.head_commit().unwrap(),
        );
        let start = fixture.start;
        let target = fixture.target;
        drop(sdk);
        fixture.cleanup();
        if matches!(
            adapter,
            WholeAdapter::Branch | WholeAdapter::Detached | WholeAdapter::Merge
        ) {
            assert!(
                matches!(result, Err(GitRepositoryError::CheckoutForm(
                soda_rs::checkout_form::CheckoutFormError::FilterFailed { ref operation, .. }
            )) if operation == "clean"),
                "ADAPTER_CLEAN_ADMISSION_{adapter:?}: {result:?}"
            );
            assert_eq!(
                state,
                (
                    b"WORK:dirty old\n".to_vec(),
                    b"*.txt filter=admit\n".to_vec(),
                    before,
                    start
                )
            );
        } else {
            assert!(result.is_ok(), "{adapter:?}: {result:?}");
            assert_eq!(state.0, b"new\n");
            assert_eq!(state.1, b"*.txt -filter\n");
            assert_eq!(state.3, target);
        }
    }
}

#[test]
fn sdk_native_symlink_placeholder_bypasses_conversion_after_df() {
    for native in [true, false] {
        let attrs = b"scope/link filter=broken working-tree-encoding=UTF-16LE\n";
        let mut fixture = Fixture::new(
            &[(".gitattributes", attrs), ("scope/link/leaf.txt", b"old\n")],
            &[(".gitattributes", attrs), ("scope/link", b"destination")],
        );
        fixture.target = commit_modes(
            &fixture.repository,
            &[
                (".gitattributes", attrs, 0o100644),
                ("scope/link", b"destination", 0o120000),
            ],
            Some(fixture.start),
        );
        fixture.driver("broken", "fail");
        let result = if native {
            fixture.native("scope");
            Ok(())
        } else {
            GitRepository::discover(fixture.root())
                .unwrap()
                .checkout_path(fixture.target, "scope")
        };
        let bytes = fs::read(fixture.root().join("scope/link"));
        let entry = Repository::open(fixture.root())
            .unwrap()
            .index()
            .unwrap()
            .get_path(Path::new("scope/link"), 0);
        let state = entry.map(|entry| (entry.id, entry.mode, entry.file_size));
        let canonical = fixture.repository.blob(b"destination").unwrap();
        fixture.cleanup();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            bytes.unwrap(),
            b"destination",
            "MATERIALIZATION_NATIVE_LINK"
        );
        assert_eq!(
            state,
            Some((canonical, 0o120000, b"destination".len() as u32))
        );
    }
}

fn index_identity(repository: &Repository) -> Vec<(Vec<u8>, Oid, u32, u16, u16)> {
    repository
        .index()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry.path,
                entry.id,
                entry.mode,
                entry.flags,
                entry.flags_extended,
            )
        })
        .collect()
}

#[test]
fn sdk_adapter_partial_preserves_unrelated_conflicts_and_extended_flags() {
    let mut states = Vec::new();
    for native in [true, false] {
        let fixture = Fixture::new(
            &[("selected.txt", b"old\n"), ("keep.txt", b"keep\n")],
            &[("selected.txt", b"new\n"), ("keep.txt", b"keep\n")],
        );
        let mut index = fixture.repository.index().unwrap();
        let mut keep = index.get_path(Path::new("keep.txt"), 0).unwrap();
        keep.flags |= 0x8000 | 0x4000;
        keep.flags_extended |= 0x4000;
        index.add(&keep).unwrap();
        for stage in 1..=3 {
            let mut entry = index.get_path(Path::new("selected.txt"), 0).unwrap();
            entry.path = b"conflict.txt".to_vec();
            entry.flags = (entry.flags & !0x3000) | (stage << 12);
            index.add(&entry).unwrap();
        }
        index.write().unwrap();
        assert!(index.has_conflicts());
        drop(index);
        if native {
            fixture.native("selected.txt");
        } else {
            GitRepository::discover(fixture.root())
                .unwrap()
                .checkout_path_at(fixture.target, "selected.txt")
                .unwrap();
        }
        let selected = fs::read(fixture.root().join("selected.txt")).unwrap();
        let state = index_identity(&Repository::open(fixture.root()).unwrap());
        fixture.cleanup();
        assert_eq!(selected, b"new\n");
        states.push(state);
    }
    assert_eq!(states[1], states[0], "ADAPTER_PARTIAL_CONFLICT_FLAGS");
}

#[test]
fn sdk_adapter_whole_index_matches_native_branch_reset() {
    let mut states = Vec::new();
    for native in [true, false] {
        let fixture = Fixture::new(
            &[("selected.txt", b"old\n"), ("keep.txt", b"keep\n")],
            &[("selected.txt", b"new\n"), ("keep.txt", b"keep\n")],
        );
        fixture
            .repository
            .branch(
                "target",
                &fixture.repository.find_commit(fixture.target).unwrap(),
                false,
            )
            .unwrap();
        let mut index = fixture.repository.index().unwrap();
        let mut keep = index.get_path(Path::new("keep.txt"), 0).unwrap();
        keep.flags |= 0x8000 | 0x4000;
        keep.flags_extended |= 0x4000;
        index.add(&keep).unwrap();
        index.write().unwrap();
        drop(index);
        if native {
            let tree = fixture
                .repository
                .find_commit(fixture.target)
                .unwrap()
                .tree()
                .unwrap();
            fixture
                .repository
                .checkout_tree(
                    tree.as_object(),
                    Some(CheckoutBuilder::new().force().disable_filters(true)),
                )
                .unwrap();
            let mut index = fixture.repository.index().unwrap();
            index.clear().unwrap();
            index.read_tree(&tree).unwrap();
            index.write().unwrap();
            fixture.repository.set_head("refs/heads/target").unwrap();
        } else {
            GitRepository::discover(fixture.root())
                .unwrap()
                .checkout_branch("target")
                .unwrap();
        }
        let selected = fs::read(fixture.root().join("selected.txt")).unwrap();
        let state = index_identity(&Repository::open(fixture.root()).unwrap());
        fixture.cleanup();
        assert_eq!(selected, b"new\n");
        states.push(state);
    }
    assert_eq!(states[1], states[0], "ADAPTER_WHOLE_NATIVE_INDEX_FLAGS");
}

#[test]
fn sdk_adapter_native_ident_forms() {
    let mut outputs = Vec::new();
    for native in [true, false] {
        let fixture = Fixture::new(
            &[
                (".gitattributes", b"tracked.txt ident\n"),
                ("tracked.txt", b"old\n"),
            ],
            &[
                (".gitattributes", b"tracked.txt ident\n"),
                (
                    "tracked.txt",
                    b"$Id$\n$Id: old $\n$Id: $\n$Id: multi\nline $\n$Identity$\n",
                ),
            ],
        );
        if native {
            let tree = fixture
                .repository
                .find_commit(fixture.target)
                .unwrap()
                .tree()
                .unwrap();
            fixture
                .repository
                .checkout_tree(
                    tree.as_object(),
                    Some(CheckoutBuilder::new().force().path("tracked.txt")),
                )
                .unwrap();
        } else {
            GitRepository::discover(fixture.root())
                .unwrap()
                .checkout_path_at(fixture.target, "tracked.txt")
                .unwrap();
        }
        let output = fs::read(fixture.root().join("tracked.txt")).unwrap();
        println!(
            "ADAPTER_IDENT_NATIVE={native}: {}",
            String::from_utf8_lossy(&output)
        );
        fixture.cleanup();
        outputs.push(output);
    }
    assert_eq!(outputs[1], outputs[0], "ADAPTER_NATIVE_IDENT_FORMS");
}

#[test]
fn sdk_adapter_dirty_force_clean_success_keeps_odb_canonical() {
    for adapter in [
        WholeAdapter::Branch,
        WholeAdapter::Detached,
        WholeAdapter::Merge,
    ] {
        let fixture = Fixture::new(
            &[
                (".gitattributes", b"*.txt filter=owned\n"),
                ("tracked.txt", b"old\n"),
            ],
            &[
                (".gitattributes", b"*.txt filter=owned\n"),
                ("tracked.txt", b"new\n"),
            ],
        );
        fixture
            .repository
            .branch(
                "target",
                &fixture.repository.find_commit(fixture.target).unwrap(),
                false,
            )
            .unwrap();
        fixture.driver("owned", "smudge");
        fixture.clean_driver("owned", "clean");
        fs::write(
            fixture.root().join("tracked.txt"),
            b"WORK:dirty content never committed\n",
        )
        .unwrap();
        let objects = object_ids(&fixture.repository);
        let sdk = GitRepository::discover(fixture.root()).unwrap();
        let result = adapter.run(&sdk, fixture.target);
        let bytes = fs::read(fixture.root().join("tracked.txt")).unwrap();
        let canonical_objects = object_ids(&Repository::open(fixture.root()).unwrap());
        drop(sdk);
        fixture.cleanup();
        assert!(result.is_ok(), "{adapter:?}: {result:?}");
        assert_eq!(bytes, b"WORK:new\n");
        assert_eq!(
            canonical_objects, objects,
            "ADAPTER_ADMISSION_ODB_{adapter:?}"
        );
    }
}

#[test]
fn sdk_adapter_nested_current_attributes_are_frozen_when_selected() {
    for partial in [true, false] {
        let current_attrs = b"*.txt filter=owned\n";
        let target_attrs = b"*.txt -filter\n";
        let fixture = Fixture::new(
            &[
                ("scope/deep/.gitattributes", current_attrs),
                ("scope/deep/more/tracked.txt", b"old\n"),
                ("keep.txt", b"keep\n"),
            ],
            &[
                ("scope/deep/.gitattributes", target_attrs),
                ("scope/deep/more/tracked.txt", b"new\n"),
                ("keep.txt", b"keep\n"),
            ],
        );
        fixture.driver("owned", "smudge");
        if partial {
            fs::remove_file(fixture.root().join("scope/deep/.gitattributes")).unwrap();
        }
        let sdk = GitRepository::discover(fixture.root()).unwrap();
        let result = if partial {
            sdk.checkout_path_at(fixture.target, "scope")
        } else {
            sdk.reset_hard(fixture.target)
        };
        let bytes = fs::read(fixture.root().join("scope/deep/more/tracked.txt")).unwrap();
        let attrs = fs::read(fixture.root().join("scope/deep/.gitattributes")).unwrap();
        drop(sdk);
        fixture.cleanup();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(attrs, target_attrs);
        assert_eq!(
            bytes,
            if partial {
                b"WORK:new\n".as_slice()
            } else {
                b"new\n"
            }
        );
    }
}

#[test]
fn sdk_adapter_native_mixed_df_and_sparse_index() {
    let current = [
        ("aa.txt", b"old\n".as_slice()),
        ("to-dir", b"blocker\n".as_slice()),
        ("to-file/leaf.txt", b"old leaf\n".as_slice()),
        ("sparse.txt", b"old sparse\n".as_slice()),
        ("deleted.txt", b"delete\n".as_slice()),
    ];
    let target = [
        ("aa.txt", b"new\n".as_slice()),
        ("to-dir/leaf.txt", b"new leaf\n".as_slice()),
        ("to-file", b"new file\n".as_slice()),
        ("sparse.txt", b"new sparse\n".as_slice()),
    ];
    let mut states = Vec::new();
    for native in [true, false] {
        let fixture = Fixture::new(&current, &target);
        let mut index = fixture.repository.index().unwrap();
        let mut sparse = index.get_path(Path::new("sparse.txt"), 0).unwrap();
        sparse.flags |= 0x4000;
        sparse.flags_extended |= 0x4000;
        index.add(&sparse).unwrap();
        index.write().unwrap();
        fs::remove_file(fixture.root().join("sparse.txt")).unwrap();
        drop(index);
        let result = if native {
            let commit = fixture.repository.find_commit(fixture.target).unwrap();
            fixture
                .repository
                .reset(commit.as_object(), git2::ResetType::Hard, None)
                .map_err(|error| error.to_string())
        } else {
            GitRepository::discover(fixture.root())
                .unwrap()
                .reset_hard(fixture.target)
                .map_err(|error| error.to_string())
        };
        let bytes = ["aa.txt", "to-dir/leaf.txt", "to-file"]
            .map(|path| fs::read(fixture.root().join(path)).unwrap());
        let sparse = match fs::read(fixture.root().join("sparse.txt")) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("{error}"),
        };
        let state = index_identity(&Repository::open(fixture.root()).unwrap());
        let deleted = removed(&fixture.root().join("deleted.txt"));
        fixture.cleanup();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            bytes,
            [
                b"new\n".to_vec(),
                b"new leaf\n".to_vec(),
                b"new file\n".to_vec()
            ]
        );
        states.push((state, sparse, deleted));
    }
    assert_eq!(states[1], states[0], "ADAPTER_NATIVE_SPARSE_MIXED_DF");
}

#[test]
fn sdk_adapter_reset_and_restore_clear_native_merge_state() {
    for adapter in [WholeAdapter::Reset, WholeAdapter::Restore] {
        let fixture = Fixture::new(&[("tracked.txt", b"old\n")], &[("tracked.txt", b"new\n")]);
        fs::write(
            fixture.repository.path().join("MERGE_HEAD"),
            format!("{}\n", fixture.target),
        )
        .unwrap();
        fs::write(
            fixture.repository.path().join("MERGE_MSG"),
            b"owned merge\n",
        )
        .unwrap();
        assert_eq!(fixture.repository.state(), git2::RepositoryState::Merge);
        let sdk = GitRepository::discover(fixture.root()).unwrap();
        let result = adapter.run(&sdk, fixture.target);
        let after = Repository::open(fixture.root()).unwrap();
        let state = after.state();
        let head = after.head().unwrap().target();
        let bytes = fs::read(fixture.root().join("tracked.txt")).unwrap();
        drop(after);
        drop(sdk);
        let target = fixture.target;
        fixture.cleanup();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(state, git2::RepositoryState::Clean);
        assert_eq!(head, Some(target));
        assert_eq!(bytes, b"new\n");
    }
}

fn sparse_git(fixture: &Fixture, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(fixture.root())
        .env("GIT_CONFIG_GLOBAL", fixture.root().join("empty.gitconfig"))
        .env("GIT_CONFIG_SYSTEM", fixture.root().join("empty.gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn sparse_reset_snapshot(
    root: &Path,
    directory: &Path,
    files: &mut std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>,
) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path == root.join(".git") {
            continue;
        }
        if path.is_dir() {
            sparse_reset_snapshot(root, &path, files);
        } else {
            files.insert(
                path.strip_prefix(root).unwrap().to_owned(),
                fs::read(path).unwrap(),
            );
        }
    }
}

#[test]
fn sdk_sparse_reset_matches_git_patterns_and_target_entries() {
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    for cone in [false, true] {
        for (materialized, directories) in [(false, false), (true, false), (true, true)] {
            for native in [true, false] {
                let fixture = Fixture::new(
                    &[
                        ("root.txt", b"root old\n"),
                        ("src/selected.txt", b"selected old\n"),
                        ("src/excluded.txt", b"excluded old\n"),
                        ("docs/guide.txt", b"guide old\n"),
                        ("src/removed.txt", b"selected removed\n"),
                        ("docs/removed.txt", b"excluded removed\n"),
                    ],
                    &[
                        ("root.txt", b"root new\n"),
                        ("src/selected.txt", b"selected new\n"),
                        ("src/excluded.txt", b"excluded new\n"),
                        ("docs/guide.txt", b"guide new\n"),
                        ("src/new.txt", b"selected added\n"),
                        ("docs/new.txt", b"excluded added\n"),
                    ],
                );
                fs::write(fixture.root().join("empty.gitconfig"), b"").unwrap();
                sparse_git(
                    &fixture,
                    if cone {
                        &[
                            "sparse-checkout",
                            "set",
                            "--cone",
                            "--no-sparse-index",
                            "src",
                        ]
                    } else {
                        &[
                            "sparse-checkout",
                            "set",
                            "--no-cone",
                            "--no-sparse-index",
                            "/src/*",
                            "!/src/excluded.txt",
                        ]
                    },
                );
                let patterns_path = fixture
                    .repository
                    .path()
                    .join("info")
                    .join("sparse-checkout");
                let patterns = fs::read(&patterns_path).unwrap();
                assert_eq!(
                    patterns,
                    if cone {
                        b"/*\n!/*/\n/src/\n".as_slice()
                    } else {
                        b"/src/*\n!/src/excluded.txt\n".as_slice()
                    }
                );
                let sparse_repository = Repository::open(fixture.root()).unwrap();
                let index = sparse_repository.index().unwrap();
                for (path, skipped) in [
                    ("root.txt", !cone),
                    ("src/selected.txt", false),
                    ("src/excluded.txt", !cone),
                    ("docs/guide.txt", true),
                ] {
                    let entry = index.get_path(Path::new(path), 0).unwrap();
                    assert_eq!(
                        entry.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
                        if skipped {
                            git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits()
                        } else {
                            0
                        },
                        "initial {path}, cone={cone}"
                    );
                }
                drop(index);
                fs::write(fixture.root().join("protected.txt"), b"protected local\n").unwrap();
                fs::write(fixture.root().join("src/selected.txt"), b"selected dirty\n").unwrap();
                if materialized {
                    fs::create_dir_all(fixture.root().join("docs")).unwrap();
                    if directories {
                        for path in ["docs/guide.txt", "docs/removed.txt"] {
                            fs::create_dir_all(fixture.root().join(path)).unwrap();
                            fs::write(
                                fixture.root().join(path).join("keep.txt"),
                                b"directory local\n",
                            )
                            .unwrap();
                        }
                    } else {
                        fs::write(fixture.root().join("docs/guide.txt"), b"guide local\n").unwrap();
                        fs::write(fixture.root().join("docs/removed.txt"), b"removed local\n")
                            .unwrap();
                    }
                    fs::write(fixture.root().join("docs/new.txt"), b"new local\n").unwrap();
                    fs::write(fixture.root().join("docs/keep.txt"), b"untracked local\n").unwrap();
                }
                if native {
                    sparse_git(&fixture, &["reset", "--hard", &fixture.target.to_string()]);
                } else {
                    GitRepository::discover(fixture.root())
                        .unwrap()
                        .reset_hard(fixture.target)
                        .unwrap();
                }
                assert_eq!(fs::read(patterns_path).unwrap(), patterns);
                assert_eq!(
                    fixture.repository.head().unwrap().target(),
                    Some(fixture.target)
                );
                let index = index_identity(&Repository::open(fixture.root()).unwrap());
                let mut files = std::collections::BTreeMap::new();
                sparse_reset_snapshot(fixture.root(), fixture.root(), &mut files);
                println!("SPARSE_RESET_STATE cone={cone} materialized={materialized} directories={directories} native={native} entries={index:?} files={files:?}");
                let state = (cone, materialized, directories, index, files);
                if native {
                    expected.push(state);
                } else {
                    actual.push(state);
                }
                drop(sparse_repository);
                fixture.cleanup();
            }
        }
    }
    assert_eq!(
        actual, expected,
        "sparse reset must match Git's complete state"
    );
}

#[test]
fn sdk_sparse_reset_pattern_forms_match_git() {
    let forms: &[Option<&[u8]>] = &[
        Some(b"/src/**\n!/src/private/**\n/src/private/keep.txt\n"),
        Some(b"*.txt\n!/docs/\n"),
        Some(b"/src/*\n!/src/\n"),
        Some(b"!/src/\n/src/*\n"),
        Some(b"/*\n!/*/\n/src/\n!/src/*/\n/src/private/\n"),
        Some(b"\\!literal.txt\n\\#literal.txt\n# comment\n"),
        Some(b"\xef\xbb\xbf/src/keep.txt   \r\n/space name.txt\r\n"),
        Some(b"/src/**/keep.[t]xt\n"),
        Some(b"/src/???p.txt\n"),
        Some(b"/SRC/KEEP.TXT\n"),
        Some(b"foo\\ \n"),
        Some(b""),
        None,
    ];
    for (form, patterns) in forms.iter().enumerate() {
        for ignore_case in [false, true] {
            let mut outcomes = Vec::new();
            for native in [true, false] {
                let fixture = Fixture::new(
                    &[
                        ("root.txt", b"old root\n"),
                        ("src/keep.txt", b"old selected\n"),
                    ],
                    &[
                        ("root.txt", b"new root\n"),
                        ("src/keep.txt", b"new selected\n"),
                        ("src/private/keep.txt", b"nested included\n"),
                        ("src/private/drop.bin", b"nested excluded\n"),
                        ("docs/keep.txt", b"other directory\n"),
                        ("!literal.txt", b"exclamation\n"),
                        ("#literal.txt", b"hash\n"),
                        ("space name.txt", b"space\n"),
                        ("foo", b"unescaped space control\n"),
                    ],
                );
                fs::write(fixture.root().join("empty.gitconfig"), b"").unwrap();
                fs::write(fixture.root().join("protected.txt"), b"untracked\n").unwrap();
                let mut config = fixture.repository.config().unwrap();
                config.set_bool("core.sparseCheckout", true).unwrap();
                config.set_bool("core.sparseCheckoutCone", false).unwrap();
                config.set_bool("core.ignoreCase", ignore_case).unwrap();
                if let Some(patterns) = patterns {
                    fs::write(
                        fixture
                            .repository
                            .path()
                            .join("info")
                            .join("sparse-checkout"),
                        patterns,
                    )
                    .unwrap();
                }
                if native {
                    sparse_git(&fixture, &["reset", "--hard", &fixture.target.to_string()]);
                } else {
                    GitRepository::discover(fixture.root())
                        .unwrap()
                        .reset_hard(fixture.target)
                        .unwrap();
                }
                let index = index_identity(&Repository::open(fixture.root()).unwrap());
                let mut files = std::collections::BTreeMap::new();
                sparse_reset_snapshot(fixture.root(), fixture.root(), &mut files);
                outcomes.push((index, files));
                drop(config);
                fixture.cleanup();
            }
            assert_eq!(
                outcomes[1], outcomes[0],
                "form={form}, ignore_case={ignore_case}, patterns={patterns:?}"
            );
        }
    }
}

#[test]
fn sdk_sparse_reset_skips_excluded_conversion_policies() {
    let mut outcomes = Vec::new();
    for native in [true, false] {
        let fixture = Fixture::new(
            &[
                ("src/selected.txt", b"old\n"),
                ("docs/excluded.txt", b"old\n"),
            ],
            &[
                ("src/selected.txt", b"new\n"),
                ("docs/excluded.txt", b"new\n"),
                (
                    ".gitattributes",
                    b"docs/* filter=missing working-tree-encoding=UNKNOWN-ENCODING\n",
                ),
            ],
        );
        fs::write(fixture.root().join("empty.gitconfig"), b"").unwrap();
        let mut config = fixture.repository.config().unwrap();
        config.set_bool("core.sparseCheckout", true).unwrap();
        config.set_bool("core.sparseCheckoutCone", false).unwrap();
        config.set_bool("filter.missing.required", true).unwrap();
        fs::write(
            fixture
                .repository
                .path()
                .join("info")
                .join("sparse-checkout"),
            b"/src/\n",
        )
        .unwrap();
        if native {
            sparse_git(&fixture, &["reset", "--hard", &fixture.target.to_string()]);
        } else {
            GitRepository::discover(fixture.root())
                .unwrap()
                .reset_hard(fixture.target)
                .unwrap();
        }
        let index = index_identity(&Repository::open(fixture.root()).unwrap());
        let mut files = std::collections::BTreeMap::new();
        sparse_reset_snapshot(fixture.root(), fixture.root(), &mut files);
        outcomes.push((index, files));
        drop(config);
        fixture.cleanup();
    }
    assert_eq!(outcomes[1], outcomes[0]);
}

#[test]
fn sdk_sparse_directory_index_refusal_preserves_state() {
    let fixture = Fixture::new(
        &[
            ("src/selected.txt", b"old\n"),
            ("docs/guide.txt", b"guide\n"),
        ],
        &[
            ("src/selected.txt", b"new\n"),
            ("docs/guide.txt", b"guide\n"),
        ],
    );
    fs::write(fixture.root().join("empty.gitconfig"), b"").unwrap();
    sparse_git(
        &fixture,
        &["sparse-checkout", "set", "--cone", "--sparse-index", "src"],
    );
    let listing = sparse_git(&fixture, &["ls-files", "--sparse", "--stage"]);
    assert!(
        listing
            .lines()
            .any(|line| line.starts_with("040000 ") && line.ends_with("\tdocs/")),
        "{listing}"
    );
    fs::write(fixture.root().join("protected.txt"), b"protected local\n").unwrap();
    let index = fixture.index_bytes();
    let config = fs::read(fixture.repository.path().join("config")).unwrap();
    let patterns = fs::read(
        fixture
            .repository
            .path()
            .join("info")
            .join("sparse-checkout"),
    )
    .unwrap();
    let head = fs::read(fixture.repository.path().join("HEAD")).unwrap();
    let main = fs::read(
        fixture
            .repository
            .path()
            .join("refs")
            .join("heads")
            .join("main"),
    )
    .unwrap();
    let sparse_repository = Repository::open(fixture.root()).unwrap();
    let native_error = match sparse_repository.index() {
        Err(error) => error.message().to_owned(),
        Ok(_) => panic!("native libgit2 unexpectedly accepted a sparse directory index"),
    };
    assert!(
        native_error.contains("unsupported mandatory extension: 'sdir'"),
        "{native_error}"
    );
    let result = GitRepository::discover(fixture.root())
        .and_then(|repository| repository.reset_hard(fixture.target));
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("unsupported mandatory extension: 'sdir'"),
        "{error}"
    );
    assert_eq!(fixture.index_bytes(), index);
    assert_eq!(
        fs::read(fixture.repository.path().join("config")).unwrap(),
        config
    );
    assert_eq!(
        fs::read(
            fixture
                .repository
                .path()
                .join("info")
                .join("sparse-checkout")
        )
        .unwrap(),
        patterns
    );
    assert_eq!(
        fs::read(fixture.repository.path().join("HEAD")).unwrap(),
        head
    );
    assert_eq!(
        fs::read(
            fixture
                .repository
                .path()
                .join("refs")
                .join("heads")
                .join("main")
        )
        .unwrap(),
        main
    );
    assert_eq!(
        fs::read(fixture.root().join("src/selected.txt")).unwrap(),
        b"old\n"
    );
    assert_eq!(
        fs::read(fixture.root().join("protected.txt")).unwrap(),
        b"protected local\n"
    );
    assert_eq!(
        sparse_git(&fixture, &["ls-files", "--sparse", "--stage"]),
        listing
    );
    drop(sparse_repository);
    fixture.cleanup();
}

#[test]
fn sdk_adapter_protected_git_path_matches_native_refusal() {
    for native in [true, false] {
        let fixture = Fixture::new(&[("tracked.txt", b"old\n")], &[("tracked.txt", b"new\n")]);
        let blob = fixture.repository.blob(b"unsafe target\n").unwrap();
        let mut tree_bytes = b"100644 .git\0".to_vec();
        tree_bytes.extend_from_slice(blob.as_bytes());
        let tree_id = fixture
            .repository
            .odb()
            .unwrap()
            .write(git2::ObjectType::Tree, &tree_bytes)
            .unwrap();
        let tree = fixture.repository.find_tree(tree_id).unwrap();
        let signature = Signature::now("Marcus Markiewicz", "audit@example.invalid").unwrap();
        let target = fixture
            .repository
            .commit(
                None,
                &signature,
                &signature,
                "owned protected tree",
                &tree,
                &[&fixture.repository.find_commit(fixture.start).unwrap()],
            )
            .unwrap();
        let before = fixture.index_bytes();
        let config = fs::read(fixture.repository.path().join("config")).unwrap();
        let error = if native {
            fixture
                .repository
                .checkout_tree(tree.as_object(), Some(CheckoutBuilder::new().force()))
                .unwrap_err()
                .message()
                .to_owned()
        } else {
            GitRepository::discover(fixture.root())
                .unwrap()
                .checkout_detached(target)
                .unwrap_err()
                .to_string()
        };
        let after = Repository::open(fixture.root()).unwrap();
        assert_eq!(after.head().unwrap().target(), Some(fixture.start));
        assert_eq!(fixture.index_bytes(), before);
        assert_eq!(fs::read(after.path().join("config")).unwrap(), config);
        assert_eq!(
            fs::read(fixture.root().join("tracked.txt")).unwrap(),
            b"old\n"
        );
        drop(after);
        drop(tree);
        fixture.cleanup();
        assert!(error.contains(".git"), "ADAPTER_NATIVE_PROTECTED: {error}");
    }
}

#[test]
fn sdk_adapter_real_gitlink_matches_native_without_filtering() {
    for native in [true, false] {
        let modules = b"[submodule \"module\"]\n\tpath = module\n\turl = module\n";
        let mut fixture = Fixture::new(
            &[
                (
                    ".gitattributes",
                    b"module filter=broken working-tree-encoding=UTF-16LE\n",
                ),
                (".gitmodules", modules),
                ("tracked.txt", b"old\n"),
            ],
            &[
                (
                    ".gitattributes",
                    b"module filter=broken working-tree-encoding=UTF-16LE\n",
                ),
                (".gitmodules", modules),
                ("tracked.txt", b"new\n"),
            ],
        );
        let module = fixture.root().join("module");
        let nested = Repository::init(&module).unwrap();
        let nested_start = commit(&nested, &[("nested.txt", b"owned subrepo\n")], None);
        let nested_target = commit(
            &nested,
            &[("nested.txt", b"target subrepo\n")],
            Some(nested_start),
        );
        nested.set_head_detached(nested_start).unwrap();
        fs::write(module.join("nested.txt"), b"owned subrepo\n").unwrap();
        let original_start_tree = fixture
            .repository
            .find_commit(fixture.start)
            .unwrap()
            .tree()
            .unwrap();
        let mut start_builder = fixture
            .repository
            .treebuilder(Some(&original_start_tree))
            .unwrap();
        start_builder
            .insert("module", nested_start, 0o160000)
            .unwrap();
        let start_tree = fixture
            .repository
            .find_tree(start_builder.write().unwrap())
            .unwrap();
        let signature = Signature::now("Marcus Markiewicz", "audit@example.invalid").unwrap();
        fixture.start = fixture
            .repository
            .commit(
                None,
                &signature,
                &signature,
                "owned tracked gitlink",
                &start_tree,
                &[&fixture.repository.find_commit(fixture.start).unwrap()],
            )
            .unwrap();
        fixture
            .repository
            .reference(
                "refs/heads/main",
                fixture.start,
                true,
                "fixture tracked gitlink",
            )
            .unwrap();
        let mut start_index = fixture.repository.index().unwrap();
        start_index.read_tree(&start_tree).unwrap();
        start_index.write().unwrap();
        drop(start_index);
        let target_tree = fixture
            .repository
            .find_commit(fixture.target)
            .unwrap()
            .tree()
            .unwrap();
        let mut builder = fixture.repository.treebuilder(Some(&target_tree)).unwrap();
        builder.insert("module", nested_target, 0o160000).unwrap();
        let tree = fixture
            .repository
            .find_tree(builder.write().unwrap())
            .unwrap();
        let target = fixture
            .repository
            .commit(
                None,
                &signature,
                &signature,
                "owned gitlink",
                &tree,
                &[&fixture.repository.find_commit(fixture.start).unwrap()],
            )
            .unwrap();
        fixture.driver("broken", "fail");
        let result = if native {
            fixture
                .repository
                .reset(
                    fixture.repository.find_commit(target).unwrap().as_object(),
                    git2::ResetType::Hard,
                    None,
                )
                .map_err(|error| error.to_string())
        } else {
            GitRepository::discover(fixture.root())
                .unwrap()
                .reset_hard(target)
                .map_err(|error| error.to_string())
        };
        let index = Repository::open(fixture.root()).unwrap().index().unwrap();
        let entry = index.get_path(Path::new("module"), 0).unwrap();
        let reopened_head = Repository::open(&module)
            .and_then(|repository| repository.head().map(|head| head.target()));
        let nested_bytes = fs::read(module.join("nested.txt"));
        println!(
            "ADAPTER_GITLINK_NATIVE={native}; cached_head={:?}; reopened_head={reopened_head:?}; nested_bytes={nested_bytes:?}",
            nested.head().map(|head| head.target())
        );
        let entry_identity = (entry.id, entry.mode);
        let nested_head = nested.head().unwrap().target();
        let nested_content = fs::read(module.join("nested.txt")).unwrap();
        let tracked_content = fs::read(fixture.root().join("tracked.txt")).unwrap();
        println!("ADAPTER_GITLINK_RESULT_NATIVE={native}: {result:?}; index={entry_identity:?}; tracked={tracked_content:?}");
        drop(index);
        drop(tree);
        drop(builder);
        drop(target_tree);
        drop(start_builder);
        drop(start_tree);
        drop(original_start_tree);
        drop(nested);
        fixture.cleanup();
        assert!(
            result.is_ok(),
            "ADAPTER_REAL_GITLINK_NATIVE_SUCCESS: {result:?}"
        );
        assert_eq!(entry_identity, (nested_target, 0o160000));
        assert_eq!(nested_head, Some(nested_start));
        assert_eq!(nested_content, b"owned subrepo\n");
        assert_eq!(tracked_content, b"new\n");
    }
}

#[test]
fn sdk_adapter_gitlink_kind_transitions_match_native() {
    fn snapshot(root: &Path, directory: &Path, output: &mut Vec<(String, Vec<u8>)>) {
        let mut entries: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if entry.file_name() == ".git" {
                continue;
            }
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            if entry.file_type().unwrap().is_dir() {
                output.push((format!("{name}\\"), Vec::new()));
                snapshot(root, &path, output);
            } else {
                output.push((name, fs::read(path).unwrap()));
            }
        }
    }
    fn gitlink_commit(repository: &Repository, base: Oid, nested: Oid) -> Oid {
        let parent = repository.find_commit(base).unwrap();
        let tree = parent.tree().unwrap();
        let mut builder = repository.treebuilder(Some(&tree)).unwrap();
        builder.insert("slot", nested, 0o160000).unwrap();
        let tree = repository.find_tree(builder.write().unwrap()).unwrap();
        let signature = Signature::now("Marcus Markiewicz", "audit@example.invalid").unwrap();
        repository
            .commit(
                None,
                &signature,
                &signature,
                "gitlink transition",
                &tree,
                &[&parent],
            )
            .unwrap()
    }
    let mut comparisons = Vec::new();
    for (from, to) in [
        ("regular", "gitlink"),
        ("directory", "gitlink"),
        ("empty", "gitlink"),
        ("nested", "gitlink"),
        ("gitlink", "regular"),
        ("gitlink", "directory"),
        ("directory", "regular"),
        ("regular", "directory"),
    ] {
        for registered in [false, true] {
            let mut results = Vec::new();
            for native in [true, false] {
                let modules = b"[submodule \"slot\"]\n\tpath = slot\n\turl = slot\n";
                let mut current: Vec<(&str, &[u8])> = vec![("tracked.txt", b"old\n")];
                let mut target: Vec<(&str, &[u8])> = vec![("tracked.txt", b"new\n")];
                if registered {
                    current.push((".gitmodules", modules));
                    target.push((".gitmodules", modules));
                }
                if from == "regular" {
                    current.push(("slot", b"old slot\n"));
                }
                if from == "directory" {
                    current.push(("slot/old.txt", b"old child\n"));
                }
                if to == "regular" {
                    target.push(("slot", b"new slot\n"));
                }
                if to == "directory" {
                    target.push(("slot/next.txt", b"new child\n"));
                }
                let mut fixture = Fixture::new(&current, &target);
                let nested_owner = OwnedDir::new("soda-transition-commit");
                let nested = if matches!(from, "gitlink" | "nested") {
                    Repository::init(fixture.root().join("slot")).unwrap()
                } else {
                    Repository::init(nested_owner.path()).unwrap()
                };
                let nested_start = commit(&nested, &[("nested.txt", b"owned nested\n")], None);
                let nested_target = commit(
                    &nested,
                    &[("nested.txt", b"target nested\n")],
                    Some(nested_start),
                );
                nested.set_head_detached(nested_start).unwrap();
                if matches!(from, "gitlink" | "nested") {
                    fs::write(
                        fixture.root().join("slot").join("nested.txt"),
                        b"owned nested\n",
                    )
                    .unwrap();
                }
                if from == "empty" {
                    fs::create_dir(fixture.root().join("slot")).unwrap();
                }
                if from == "gitlink" {
                    fixture.start =
                        gitlink_commit(&fixture.repository, fixture.start, nested_start);
                    fixture
                        .repository
                        .reference("refs/heads/main", fixture.start, true, "tracked gitlink")
                        .unwrap();
                    let tree = fixture
                        .repository
                        .find_commit(fixture.start)
                        .unwrap()
                        .tree()
                        .unwrap();
                    let mut index = fixture.repository.index().unwrap();
                    index.read_tree(&tree).unwrap();
                    index.write().unwrap();
                }
                if to == "gitlink" {
                    fixture.target =
                        gitlink_commit(&fixture.repository, fixture.target, nested_target);
                }
                let original_index = fixture.index_bytes();
                let result = if native {
                    fixture
                        .repository
                        .reset(
                            fixture
                                .repository
                                .find_commit(fixture.target)
                                .unwrap()
                                .as_object(),
                            git2::ResetType::Hard,
                            None,
                        )
                        .map_err(|error| error.to_string())
                } else {
                    GitRepository::discover(fixture.root())
                        .unwrap()
                        .reset_hard(fixture.target)
                        .map_err(|error| error.to_string())
                };
                let reopened = Repository::open(fixture.root()).unwrap();
                let head = reopened.head().unwrap().target().unwrap();
                let head_state = if head == fixture.target {
                    "target"
                } else {
                    assert_eq!(head, fixture.start);
                    "start"
                };
                let index = reopened.index().unwrap();
                let entries: Vec<_> = index
                    .iter()
                    .map(|entry| {
                        let id = if entry.mode == 0o160000 {
                            if entry.id == nested_target {
                                "nested-target".to_owned()
                            } else if entry.id == nested_start {
                                "nested-start".to_owned()
                            } else {
                                entry.id.to_string()
                            }
                        } else {
                            entry.id.to_string()
                        };
                        (
                            entry.path,
                            entry.mode,
                            id,
                            entry.flags,
                            entry.flags_extended,
                        )
                    })
                    .collect();
                let mut files = Vec::new();
                snapshot(fixture.root(), fixture.root(), &mut files);
                let nested_head = if fixture.root().join("slot").join(".git").is_dir() {
                    let repository = Repository::open(fixture.root().join("slot")).unwrap();
                    let head = repository.head().unwrap().target();
                    Some(head == Some(nested_start))
                } else {
                    None
                };
                let publication = if result.is_ok() {
                    "target"
                } else {
                    assert_eq!(fixture.index_bytes(), original_index);
                    "original"
                };
                println!("ADAPTER_KIND_TRANSITION={from}->{to}; registered={registered}; native={native}; result={result:?}; head={head_state}; nested_head={nested_head:?}; files={files:?}");
                results.push((
                    result.is_ok(),
                    head_state,
                    entries,
                    files,
                    nested_head,
                    result.err(),
                    publication,
                ));
                drop(index);
                drop(reopened);
                drop(nested);
                fixture.cleanup();
                let mut nested_owner = nested_owner;
                nested_owner.cleanup().unwrap();
            }
            comparisons.push((from, to, registered, results));
        }
    }
    for (from, to, registered, results) in comparisons {
        assert_eq!(
            results[1], results[0],
            "native transition {from}->{to}, registered={registered}"
        );
    }
}

#[test]
fn sdk_adapter_restore_invalid_ref_matches_native_preflight() {
    for name in [
        "refs/heads/bad..name",
        "refs/heads/trailing.",
        "refs/heads/bad name",
    ] {
        let fixture = Fixture::new(&[("tracked.txt", b"old\n")], &[("tracked.txt", b"new\n")]);
        let index_before = fixture.index_bytes();
        let native =
            match fixture
                .repository
                .reference(name, fixture.target, true, "restore snapshot HEAD")
            {
                Err(error) => error,
                Ok(_) => panic!("native must refuse invalid ref {name}"),
            };
        let sdk = GitRepository::discover(fixture.root()).unwrap();
        let result = sdk.restore_head(&fixture.target.to_string(), Some(name));
        let head = sdk.head_commit().unwrap();
        let index_after = fixture.index_bytes();
        let bytes = fs::read(fixture.root().join("tracked.txt")).unwrap();
        let start = fixture.start;
        drop(sdk);
        fixture.cleanup();
        assert_eq!(head, start);
        assert_eq!(index_after, index_before);
        assert_eq!(bytes, b"old\n");
        match result {
            Err(GitRepositoryError::Head(details)) => {
                assert_eq!(details.code, format!("{:?}", native.code()));
                assert_eq!(details.message, native.message());
            }
            other => panic!("native restore ref preflight: {other:?}"),
        }
    }
}

#[test]
fn sdk_adapter_restore_native_refs_and_reflogs() {
    for name in [
        Some("refs/heads/main"),
        Some("refs/heads/restored"),
        None,
        Some("refs/remotes/label"),
    ] {
        let mut outcomes = Vec::new();
        for native in [true, false] {
            let fixture = Fixture::new(&[("tracked.txt", b"old\n")], &[("tracked.txt", b"new\n")]);
            if native {
                match name {
                    Some(name) if name.starts_with("refs/heads/") => {
                        fixture
                            .repository
                            .reference(name, fixture.target, true, "restore snapshot HEAD")
                            .unwrap();
                        fixture.repository.set_head(name).unwrap();
                    }
                    _ => fixture
                        .repository
                        .set_head_detached(fixture.target)
                        .unwrap(),
                }
                fixture
                    .repository
                    .reset(
                        fixture
                            .repository
                            .find_commit(fixture.target)
                            .unwrap()
                            .as_object(),
                        git2::ResetType::Hard,
                        None,
                    )
                    .unwrap();
            } else {
                GitRepository::discover(fixture.root())
                    .unwrap()
                    .restore_head(&fixture.target.to_string(), name)
                    .unwrap();
            }
            let reopened = Repository::open(fixture.root()).unwrap();
            let head = reopened
                .find_reference("HEAD")
                .unwrap()
                .symbolic_target()
                .unwrap()
                .map(str::to_owned);
            assert_eq!(reopened.head().unwrap().target(), Some(fixture.target));
            let refs: Vec<_> = reopened
                .references()
                .unwrap()
                .map(|reference| {
                    let reference = reference.unwrap();
                    let target = reference.target().unwrap();
                    let role = if target == fixture.target {
                        "target"
                    } else {
                        assert_eq!(target, fixture.start);
                        "start"
                    };
                    (reference.name().unwrap().to_owned(), role)
                })
                .collect();
            let role = |id: Oid| {
                if id == fixture.target {
                    "target".to_owned()
                } else if id == fixture.start {
                    "start".to_owned()
                } else {
                    id.to_string()
                }
            };
            let reflog = reopened.reflog("HEAD").unwrap();
            let logs: Vec<_> = reflog
                .iter()
                .map(|entry| {
                    (
                        role(entry.id_old()),
                        role(entry.id_new()),
                        entry
                            .message()
                            .unwrap()
                            .unwrap()
                            .replace(&fixture.target.to_string(), "target")
                            .replace(&fixture.start.to_string(), "start"),
                    )
                })
                .collect();
            let mut index = reopened.index().unwrap();
            let tree = reopened
                .find_commit(fixture.target)
                .unwrap()
                .tree()
                .unwrap();
            assert_eq!(index.write_tree_to(&reopened).unwrap(), tree.id());
            let bytes = fs::read(fixture.root().join("tracked.txt")).unwrap();
            assert_eq!(bytes, b"new\n");
            outcomes.push((head, refs, logs, bytes));
            drop(tree);
            drop(index);
            drop(reflog);
            drop(reopened);
            fixture.cleanup();
        }
        assert_eq!(outcomes[1], outcomes[0], "restore attachment {name:?}");
    }
}

#[test]
#[ignore = "measures whole materialization against native at repository-scale tree counts"]
fn sdk_adapter_whole_scaling_measurement() {
    // 13,543 is the measured source-tree count at the C6 boundary.
    for (total, selected) in [(512, 64), (2048, 64), (2048, 256), (13_543, 256)] {
        for native in [true, false] {
            let mut current = vec![(
                ".gitattributes".to_owned(),
                b"*.txt text eol=crlf\n".to_vec(),
            )];
            let mut target = current.clone();
            for index in 0..total {
                let name = format!("source/{index:05}.txt");
                current.push((name.clone(), b"old\n".to_vec()));
                target.push((
                    name,
                    if index < selected {
                        b"new\n".to_vec()
                    } else {
                        b"old\n".to_vec()
                    },
                ));
            }
            let current: Vec<_> = current
                .iter()
                .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
                .collect();
            let target: Vec<_> = target
                .iter()
                .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
                .collect();
            let fixture = Fixture::new(&current, &target);
            let before_ids = object_ids(&fixture.repository);
            let sdk = GitRepository::discover(fixture.root()).unwrap();
            let started = std::time::Instant::now();
            let result = if native {
                fixture
                    .repository
                    .reset(
                        fixture
                            .repository
                            .find_commit(fixture.target)
                            .unwrap()
                            .as_object(),
                        git2::ResetType::Hard,
                        None,
                    )
                    .map_err(|error| error.to_string())
            } else {
                sdk.reset_hard(fixture.target)
                    .map_err(|error| error.to_string())
            };
            let elapsed = started.elapsed();
            println!("ADAPTER_SCALING native={native} entries={} selected={selected} elapsed_us={} result={result:?}",
                total + 1, elapsed.as_micros());
            result.unwrap();
            let repository = Repository::open(fixture.root()).unwrap();
            let mut index = repository.index().unwrap();
            let tree = repository
                .find_commit(fixture.target)
                .unwrap()
                .tree()
                .unwrap();
            assert_eq!(index.write_tree_to(&repository).unwrap(), tree.id());
            assert_eq!(index.len(), total + 1);
            assert_eq!(repository.head().unwrap().target(), Some(fixture.target));
            for entry in 0..total {
                let name = Path::new("source").join(format!("{entry:05}.txt"));
                let expected: &[u8] = if entry < selected {
                    b"new\r\n"
                } else {
                    b"old\n"
                };
                assert_eq!(fs::read(fixture.root().join(name)).unwrap(), expected);
            }
            assert_eq!(object_ids(&repository), before_ids);
            drop(tree);
            drop(index);
            drop(repository);
            drop(sdk);
            fixture.cleanup();
        }
    }
}

#[test]
fn sdk_adapter_measure_native_platform_capabilities() {
    let mut owned = OwnedDir::new("soda-adapter-capabilities");
    let repository = Repository::init(owned.path()).unwrap();
    let filemode = repository
        .config()
        .unwrap()
        .get_bool("core.filemode")
        .unwrap();
    println!("ADAPTER_CAPABILITY_FILEMODE={filemode}");
    #[cfg(windows)]
    {
        fs::write(
            owned.path().join("destination"),
            b"owned link destination\n",
        )
        .unwrap();
        match std::os::windows::fs::symlink_file("destination", owned.path().join("real-link")) {
            Ok(()) => {
                assert!(fs::symlink_metadata(owned.path().join("real-link"))
                    .unwrap()
                    .file_type()
                    .is_symlink());
                assert_eq!(
                    fs::read_link(owned.path().join("real-link")).unwrap(),
                    Path::new("destination")
                );
                println!("ADAPTER_CAPABILITY_REAL_WINDOWS_SYMLINK=available");
            }
            Err(error) => {
                assert_eq!(
                    error.raw_os_error(),
                    Some(1314),
                    "unexpected link-capability error: {error}"
                );
                println!("ADAPTER_CAPABILITY_REAL_WINDOWS_SYMLINK=unavailable; Win32=1314; real-link-checkout-proof=pending-capable-host");
            }
        }
    }
    drop(repository);
    owned.cleanup().unwrap();
}

#[test]
fn sdk_subtree_real_second_smudge_failure_and_retry() {
    let attrs = b"scope/*.txt filter=owned\nscope/tracked.txt filter=broken\n";
    let current = [
        (".gitattributes", attrs.as_slice()),
        ("scope/aa.txt", b"old aa\n".as_slice()),
        ("scope/tracked.txt", b"old tracked\n".as_slice()),
        ("scope/zz.txt", b"old zz\n".as_slice()),
        ("scope/deleted.txt", b"delete\n".as_slice()),
        ("protected.keep", b"keep\n".as_slice()),
    ];
    let target = [
        (".gitattributes", attrs.as_slice()),
        ("scope/aa.txt", b"new aa\n".as_slice()),
        ("scope/tracked.txt", b"new tracked\n".as_slice()),
        ("scope/zz.txt", b"new zz\n".as_slice()),
        ("protected.keep", b"keep\n".as_slice()),
    ];
    let control = Fixture::new(&current, &target);
    control.native("scope");
    assert_eq!(
        fs::read(control.root().join("scope/aa.txt")).unwrap(),
        b"new aa\n"
    );
    assert_eq!(
        fs::read(control.root().join("scope/tracked.txt")).unwrap(),
        b"new tracked\n"
    );
    assert_eq!(
        fs::read(control.root().join("scope/zz.txt")).unwrap(),
        b"new zz\n"
    );
    control.cleanup();

    let fixture = Fixture::new(&current, &target);
    fixture.driver("owned", "smudge");
    fixture.driver("broken", "fail");
    let sdk = GitRepository::discover(fixture.root()).unwrap();
    let before = fixture.index_bytes();
    let objects_before = object_ids(&fixture.repository);
    let result = sdk.checkout_path(fixture.target, "scope");
    let error = matches!(&result, Err(GitRepositoryError::CheckoutForm(
        soda_rs::checkout_form::CheckoutFormError::FilterFailed { operation, reason, .. }
    )) if operation == "smudge" && reason.contains("owned required filter failed"));
    let failed_path = removed(&fixture.root().join("scope/tracked.txt"));
    let state = (
        fs::read(fixture.root().join("scope/aa.txt")).unwrap(),
        failed_path,
        fs::read(fixture.root().join("scope/zz.txt")).unwrap(),
        fixture.index_bytes() == before,
        fixture.repository.head().unwrap().target() == Some(fixture.start),
    );
    println!("MATERIALIZATION_FAILURE={result:?}; state={state:?}");
    fixture.driver("broken", "smudge");
    let retry = sdk.checkout_path(fixture.target, "scope");
    let after = Repository::open(fixture.root()).unwrap();
    let index = after.index().unwrap();
    let target_tree = after.find_commit(fixture.target).unwrap().tree().unwrap();
    let canonical = index.get_path(Path::new("scope/aa.txt"), 0).unwrap();
    let retry_good = retry.is_ok()
        && fs::read(fixture.root().join("scope/aa.txt")).unwrap() == b"WORK:new aa\n"
        && fs::read(fixture.root().join("scope/tracked.txt")).unwrap() == b"WORK:new tracked\n"
        && fs::read(fixture.root().join("scope/zz.txt")).unwrap() == b"WORK:new zz\n"
        && canonical.id
            == target_tree
                .get_path(Path::new("scope/aa.txt"))
                .unwrap()
                .id()
        && canonical.file_size == b"WORK:new aa\n".len() as u32
        && object_ids(&after) == objects_before
        && fs::read(fixture.root().join("protected.keep")).unwrap() == b"keep\n";
    drop(target_tree);
    drop(index);
    drop(after);
    let next = commit(
        &fixture.repository,
        &[
            (".gitattributes", attrs),
            ("scope/aa.txt", b"new aa\n"),
            ("scope/zz.txt", b"new zz\n"),
            ("protected.keep", b"keep\n"),
        ],
        Some(fixture.target),
    );
    let deletion = sdk.checkout_path(next, "scope");
    let remaining: Vec<_> = Repository::open(fixture.root())
        .unwrap()
        .index()
        .unwrap()
        .iter()
        .map(|entry| entry.path)
        .collect();
    drop(sdk);
    fixture.cleanup();
    assert!(
        error
            && state == (b"WORK:new aa\n".to_vec(), true, b"old zz\n".to_vec(), true, true)
            && retry_good
            && deletion.is_ok()
            && remaining
                == [
                    b".gitattributes".to_vec(),
                    b"protected.keep".to_vec(),
                    b"scope/aa.txt".to_vec(),
                    b"scope/zz.txt".to_vec(),
                ],
        "MATERIALIZATION_ORDER_SOURCE_MEMORY: exact real-driver partial failure and same-instance retry"
    );
}

fn removed(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Ok(_) => false,
        Err(error) => panic!("inspect expected native removal: {error}"),
    }
}

#[test]
fn sdk_subtree_freezes_current_attributes_and_original_index_fallback() {
    for missing_worktree_attributes in [false, true] {
        let fixture = Fixture::new(
            &[
                (
                    "scope/.gitattributes",
                    b"*.txt text eol=lf working-tree-encoding=UTF-16BE\n",
                ),
                ("scope/tracked.txt", b"old\n"),
            ],
            &[
                (
                    "scope/.gitattributes",
                    b"*.txt text eol=crlf working-tree-encoding=UTF-16LE\n",
                ),
                ("scope/tracked.txt", b"new\n"),
            ],
        );
        if missing_worktree_attributes {
            fs::remove_file(fixture.root().join("scope/.gitattributes")).unwrap();
        }
        let sdk = GitRepository::discover(fixture.root()).unwrap();
        let result = sdk.checkout_path(fixture.target, "scope");
        let actual = fs::read(fixture.root().join("scope/tracked.txt")).unwrap();
        let attrs = fs::read(fixture.root().join("scope/.gitattributes")).unwrap();
        drop(sdk);
        fixture.cleanup();
        assert!(result.is_ok());
        // Frozen partial-checkout source is CURRENT WT, then ORIGINAL index.
        assert_eq!(actual, b"\0n\0e\0w\0\n", "MATERIALIZATION_FROZEN_SOURCE");
        assert_eq!(
            attrs,
            b"*.txt text eol=crlf working-tree-encoding=UTF-16LE\n"
        );
    }
}

#[test]
fn sdk_composes_ident_eol_encoding_then_smudge() {
    let attrs = b"tracked.txt ident text eol=crlf working-tree-encoding=UTF-16LE filter=owned\n";
    let fixture = Fixture::new(
        &[(".gitattributes", attrs), ("tracked.txt", b"old\n")],
        &[(".gitattributes", attrs), ("tracked.txt", b"$Id$\n")],
    );
    fixture.driver("owned", "smudge");
    let sdk = GitRepository::discover(fixture.root()).unwrap();
    let result = sdk.checkout_path(fixture.target, "tracked.txt");
    let actual = fs::read(fixture.root().join("tracked.txt")).unwrap();
    let canonical = fixture.repository.blob(b"$Id$\n").unwrap();
    let mut expected = b"WORK:".to_vec();
    for unit in format!("$Id: {canonical} $\r\n").encode_utf16() {
        expected.extend(unit.to_le_bytes());
    }
    drop(sdk);
    fixture.cleanup();
    assert!(result.is_ok());
    assert_eq!(actual, expected, "MATERIALIZATION_CONVERSION_ORDER");
}

#[test]
fn sdk_ident_composition_covers_seven_adapters_and_stage() {
    for operation in [
        "path", "path_at", "branch", "detached", "reset", "merge", "restore",
    ] {
        for encoded in [false, true] {
            let attrs = if encoded {
                b"tracked.txt ident text eol=crlf working-tree-encoding=UTF-16LE filter=owned\n"
                    .as_slice()
            } else {
                b"tracked.txt ident text eol=crlf filter=owned\n".as_slice()
            };
            let fixture = Fixture::new(
                &[(".gitattributes", attrs), ("tracked.txt", b"old\n")],
                &[(".gitattributes", attrs), ("tracked.txt", b"$Id$\n")],
            );
            fixture
                .repository
                .branch(
                    "target",
                    &fixture.repository.find_commit(fixture.target).unwrap(),
                    false,
                )
                .unwrap();
            fixture.driver("owned", "smudge");
            fixture.clean_driver("owned", "clean");
            let sdk = GitRepository::discover(fixture.root()).unwrap();
            let canonical = fixture.repository.blob(b"$Id$\n").unwrap();
            let text = format!("$Id: {canonical} $\r\n");
            let mut expected = b"WORK:".to_vec();
            if encoded {
                for unit in text.encode_utf16() {
                    expected.extend(unit.to_le_bytes());
                }
            } else {
                expected.extend(text.as_bytes());
            }
            match operation {
                "path" => sdk.checkout_path(fixture.target, "tracked.txt"),
                "path_at" => sdk.checkout_path_at(fixture.target, "tracked.txt"),
                "branch" => WholeAdapter::Branch.run(&sdk, fixture.target),
                "detached" => WholeAdapter::Detached.run(&sdk, fixture.target),
                "reset" => WholeAdapter::Reset.run(&sdk, fixture.target),
                "merge" => WholeAdapter::Merge.run(&sdk, fixture.target),
                "restore" => WholeAdapter::Restore.run(&sdk, fixture.target),
                _ => unreachable!(),
            }
            .unwrap();
            let actual = fs::read(fixture.root().join("tracked.txt")).unwrap();
            let index_before_stage = index_identity(&Repository::open(fixture.root()).unwrap());
            let rollback = sdk.stage_path("tracked.txt").unwrap();
            let staged = Repository::open(fixture.root())
                .unwrap()
                .index()
                .unwrap()
                .get_path(Path::new("tracked.txt"), 0)
                .unwrap();
            sdk.rollback_stage(rollback).unwrap();
            let restored = index_identity(&Repository::open(fixture.root()).unwrap());
            let after_stage = fs::read(fixture.root().join("tracked.txt")).unwrap();
            drop(sdk);
            fixture.cleanup();
            assert_eq!(actual, expected, "IDENT checkout {operation}/{encoded}");
            assert_eq!(staged.id, canonical, "IDENT stage {operation}/{encoded}");
            assert_eq!(after_stage, expected, "IDENT preserved worktree");
            assert_eq!(restored, index_before_stage, "IDENT rollback index");
            println!(
                "SDK_IDENT_ADAPTER={operation}; encoded={encoded}; cleanup=removed-owned-root"
            );
        }
    }
}

#[test]
fn sdk_native_selection_force_df_and_noop_controls() {
    for native in [true, false] {
        let fixture = Fixture::new(
            &[("scope/dir", b"blocker\n"), ("protected.keep", b"keep\n")],
            &[
                ("scope/dir/leaf.txt", b"target\n"),
                ("protected.keep", b"keep\n"),
            ],
        );
        fs::write(fixture.root().join("scope/dir"), b"dirty blocker\n").unwrap();
        if native {
            fixture.native("scope");
        } else {
            let result = GitRepository::discover(fixture.root())
                .unwrap()
                .checkout_path(fixture.target, "scope");
            assert!(result.is_ok(), "native={native}: {result:?}");
        }
        let actual = fs::read(fixture.root().join("scope/dir/leaf.txt")).unwrap();
        let keep = fs::read(fixture.root().join("protected.keep")).unwrap();
        fixture.cleanup();
        assert_eq!(actual, b"target\n");
        assert_eq!(keep, b"keep\n");
    }
    let attrs = b"tracked.txt filter=broken\n";
    let fixture = Fixture::new(
        &[(".gitattributes", attrs), ("tracked.txt", b"same\n")],
        &[(".gitattributes", attrs), ("tracked.txt", b"same\n")],
    );
    fixture.driver("broken", "fail");
    let before = fixture.index_bytes();
    let sdk = GitRepository::discover(fixture.root()).unwrap();
    let result = sdk.checkout_path(fixture.target, "tracked.txt");
    let state = (
        fs::read(fixture.root().join("tracked.txt")).unwrap(),
        fixture.index_bytes() == before,
    );
    drop(sdk);
    fixture.cleanup();
    assert!(result.is_ok());
    assert_eq!(state, (b"same\n".to_vec(), true));
}

#[test]
fn sdk_native_dirty_force_and_reverse_df_controls() {
    for reverse_df in [false, true] {
        for native in [true, false] {
            let current = if reverse_df {
                vec![("scope/dir/leaf.txt", b"old\n".as_slice())]
            } else {
                vec![("scope/dir", b"old\n".as_slice())]
            };
            let fixture = Fixture::new(&current, &[("scope/dir", b"target\n")]);
            if !reverse_df {
                fs::write(fixture.root().join("scope/dir"), b"staged\n").unwrap();
                let mut index = fixture.repository.index().unwrap();
                index.add_path(Path::new("scope/dir")).unwrap();
                index.write().unwrap();
                fs::write(fixture.root().join("scope/dir"), b"dirty working\n").unwrap();
            }
            if native {
                fixture.native("scope");
            } else {
                let result = GitRepository::discover(fixture.root())
                    .unwrap()
                    .checkout_path(fixture.target, "scope");
                assert!(
                    result.is_ok(),
                    "reverse_df={reverse_df}, native={native}: {result:?}"
                );
            }
            let bytes = fs::read(fixture.root().join("scope/dir")).unwrap();
            let index = Repository::open(fixture.root()).unwrap().index().unwrap();
            let entries: Vec<_> = index
                .iter()
                .map(|entry| (entry.path, entry.id, entry.mode, entry.file_size))
                .collect();
            let canonical = fixture.repository.blob(b"target\n").unwrap();
            fixture.cleanup();
            assert_eq!(bytes, b"target\n");
            assert_eq!(
                entries,
                vec![(b"scope/dir".to_vec(), canonical, 0o100644, 7)]
            );
        }
    }
}

#[test]
fn sdk_auto_binary_and_existing_cr_are_native_controls() {
    for bytes in [b"binary\0\n".as_slice(), b"mixed\r\nline\n".as_slice()] {
        for native in [true, false] {
            let attrs = b"tracked.txt text=auto eol=crlf\n";
            let fixture = Fixture::new(
                &[(".gitattributes", attrs), ("tracked.txt", b"old\n")],
                &[(".gitattributes", attrs), ("tracked.txt", bytes)],
            );
            if native {
                fixture.native("tracked.txt");
            } else {
                GitRepository::discover(fixture.root())
                    .unwrap()
                    .checkout_path(fixture.target, "tracked.txt")
                    .unwrap();
            }
            let actual = fs::read(fixture.root().join("tracked.txt")).unwrap();
            fixture.cleanup();
            assert_eq!(actual, bytes, "MATERIALIZATION_AUTO_BINARY_PRESERVE_CR");
        }
    }
}

#[test]
fn sdk_encoding_warning_continues_real_smudge() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "warning_smudge_child",
            "--ignored",
            "--nocapture",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("failed to encode 'tracked.txt' from UTF-8 to UTF-16LE"),
        "MATERIALIZATION_REAL_STDERR: {stderr}"
    );
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("MATERIALIZATION_CLEANUP=removed-owned-root"));
}

#[test]
#[ignore = "run in an owned child by sdk_encoding_warning_continues_real_smudge"]
fn warning_smudge_child() {
    let attrs = b"tracked.txt working-tree-encoding=UTF-16LE filter=owned\n";
    let fixture = Fixture::new(
        &[(".gitattributes", attrs), ("tracked.txt", b"old\n")],
        &[(".gitattributes", attrs), ("tracked.txt", b"\xff")],
    );
    fixture.driver("owned", "smudge");
    let result = GitRepository::discover(fixture.root())
        .unwrap()
        .checkout_path(fixture.target, "tracked.txt");
    let actual = fs::read(fixture.root().join("tracked.txt")).unwrap();
    fixture.cleanup();
    assert!(result.is_ok());
    // Frozen PAL supplement: warning keeps pre-encoding bytes and still smudges.
    assert_eq!(actual, b"WORK:\xff", "MATERIALIZATION_WARNING_CONTINUATION");
}
