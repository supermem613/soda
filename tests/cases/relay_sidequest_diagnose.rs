use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use git2::build::CheckoutBuilder;
use git2::{Oid, Repository, Signature};
use serde_json::{json, Value};
use soda_rs::git_engine::GitRepository;
use soda_rs::sidequest_query;
use soda_rs::sidequest_registry::{
    mutate_global_sidequests, read_global_sidequests, SidequestEntry, SidequestRegistry,
};
use soda_rs::workspace_init::{ensure_repo_identity, try_repo_identity};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error>>;
type FileSnapshot = BTreeMap<PathBuf, Vec<u8>>;
type ReferenceSnapshot = BTreeMap<String, Option<String>>;

#[derive(Debug, Eq, PartialEq)]
struct SemanticSnapshot {
    files: FileSnapshot,
    references: ReferenceSnapshot,
    registry: SidequestRegistry,
    indexes: BTreeMap<PathBuf, Vec<u8>>,
}

struct OwnedFixtureDirectory {
    path: PathBuf,
}

impl OwnedFixtureDirectory {
    fn cleanup(self) -> io::Result<()> {
        fs::remove_dir_all(&self.path)
    }
}

impl Drop for OwnedFixtureDirectory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.path) {
            if error.kind() != io::ErrorKind::NotFound {
                eprintln!(
                    "fixture cleanup failed for {}: {error}",
                    self.path.display()
                );
            }
        }
    }
}

struct Fixture {
    _owned: OwnedFixtureDirectory,
    root: PathBuf,
    home: PathBuf,
    repository_root: PathBuf,
    photon_worktree: PathBuf,
    teams_worktree: PathBuf,
    origin_ref: String,
    base_sha: Oid,
    origin_tip: Oid,
    stream_tip: Oid,
    merge_base: Oid,
}

impl Fixture {
    fn create(stale_origin: bool) -> TestResult<Self> {
        let root = std::env::temp_dir().join(format!("relay5-diagnose-{}", Uuid::new_v4()));
        fs::create_dir(&root)?;
        let owned = OwnedFixtureDirectory { path: root.clone() };
        let home = root.join("home");
        let repository_root = root.join("repository");
        let worktrees_root = root.join("worktrees");
        let photon_worktree = worktrees_root.join("photon");
        let teams_worktree = worktrees_root.join("teams");
        fs::create_dir_all(&home)?;
        fs::create_dir_all(&repository_root)?;
        fs::create_dir_all(&worktrees_root)?;

        let repository = Repository::init(&repository_root)?;
        let main_tip = commit_with_file(
            &repository,
            None,
            "root.txt",
            b"main root\n",
            "main root commit",
        )?;
        let photon_tip = commit_with_file(
            &repository,
            Some(main_tip),
            "photon.txt",
            b"photon original\n",
            "photon child commit",
        )?;
        let stream_tip = commit_with_file(
            &repository,
            Some(photon_tip),
            "teams.txt",
            b"teams child\n",
            "teams child commit",
        )?;
        let origin_ref = "refs/sd/streams/photon".to_owned();
        set_reference(&repository, &origin_ref, photon_tip)?;
        set_reference(&repository, "refs/sd/streams/teams", stream_tip)?;

        checkout_commit(&repository, main_tip, false)?;
        GitRepository::discover(&repository_root)?
            .worktree_add_detached(&photon_worktree, photon_tip)?;
        GitRepository::discover(&repository_root)?
            .worktree_add_detached(&teams_worktree, stream_tip)?;

        let origin_tip = if stale_origin {
            let later = commit_with_file(
                &repository,
                Some(photon_tip),
                "photon.txt",
                b"photon advanced independently\n",
                "later photon commit",
            )?;
            set_reference(&repository, &origin_ref, later)?;
            let photon_repository = Repository::open(&photon_worktree)?;
            checkout_commit(&photon_repository, later, true)?;
            later
        } else {
            photon_tip
        };

        let identity = ensure_repo_identity(&repository_root)?;
        let photon_identity = try_repo_identity(&photon_worktree)?
            .ok_or_else(|| io::Error::other("photon worktree has no shared repository identity"))?;
        let teams_identity = try_repo_identity(&teams_worktree)?
            .ok_or_else(|| io::Error::other("teams worktree has no shared repository identity"))?;
        assert_eq!(
            identity.as_str(),
            photon_identity.as_str(),
            "fixture worktrees must share the repository UUID identity"
        );
        assert_eq!(
            identity.as_str(),
            teams_identity.as_str(),
            "fixture worktrees must share the repository UUID identity"
        );

        mutate_global_sidequests(&home, |registry| {
            registry.sidequests.insert(
                "teams".to_owned(),
                SidequestEntry {
                    entry_id: None,
                    integration_mode: None,
                    finish_mode: None,
                    landing: None,
                    name: "teams".to_owned(),
                    path: teams_worktree.to_string_lossy().into_owned(),
                    wt_name: "teams".to_owned(),
                    origin_wt_name: "photon".to_owned(),
                    repo_root: repository_root.to_string_lossy().into_owned(),
                    repo_identity: Some(format!("repo:{}", identity.as_str())),
                    stream: "teams".to_owned(),
                    origin_stream: "photon".to_owned(),
                    origin_ref: origin_ref.clone(),
                    base_sha: photon_tip.to_string(),
                    owner: None,
                    state: "active".to_owned(),
                    created_at: "2026-10-07T00:00:00Z".to_owned(),
                    merged_commit: None,
                    setup: None,
                    cow: None,
                    metadata: None,
                },
            );
        })?;

        for path in [&repository_root, &photon_worktree, &teams_worktree] {
            let worktree_repository = Repository::open(path)?;
            let mut index = worktree_repository.index()?;
            index.write()?;
        }

        let main_repository = GitRepository::discover(&repository_root)?;
        assert_eq!(
            main_repository.info().head.as_deref(),
            Some(main_tip.to_string().as_str()),
            "main fixture worktree must point to the root commit"
        );
        let photon_repository = GitRepository::discover(&photon_worktree)?;
        assert!(photon_repository.info().detached);
        assert_eq!(
            photon_repository.info().head.as_deref(),
            Some(origin_tip.to_string().as_str())
        );
        let teams_repository = GitRepository::discover(&teams_worktree)?;
        assert!(teams_repository.info().detached);
        assert_eq!(
            teams_repository.info().head.as_deref(),
            Some(stream_tip.to_string().as_str())
        );
        assert_ne!(main_tip, photon_tip);
        assert_ne!(photon_tip, stream_tip);
        assert_ne!(origin_tip, stream_tip);

        Ok(Self {
            _owned: owned,
            root,
            home,
            repository_root,
            photon_worktree,
            teams_worktree,
            origin_ref,
            base_sha: photon_tip,
            origin_tip,
            stream_tip,
            merge_base: photon_tip,
        })
    }

    fn snapshot(&self) -> TestResult<SemanticSnapshot> {
        let repository = Repository::open(&self.repository_root)?;
        let mut references = BTreeMap::new();
        for reference in repository.references()? {
            let reference = reference?;
            let name = reference.name()?.to_owned();
            let target = match reference.target() {
                Some(oid) => Some(oid.to_string()),
                None => reference.symbolic_target()?.map(str::to_owned),
            };
            references.insert(name, target);
        }

        let mut files = BTreeMap::new();
        collect_files(&self.root, &self.root, &mut files)?;
        let mut indexes = BTreeMap::new();
        for path in [
            &self.repository_root,
            &self.photon_worktree,
            &self.teams_worktree,
        ] {
            let worktree_repository = Repository::open(path)?;
            let index = worktree_repository.index()?;
            let index_path = index.path().ok_or_else(|| {
                io::Error::other(format!("fixture index for {} has no path", path.display()))
            })?;
            indexes.insert(index_path.to_path_buf(), fs::read(index_path)?);
        }

        Ok(SemanticSnapshot {
            files,
            references,
            registry: read_global_sidequests(&self.home)?,
            indexes,
        })
    }
}

impl Fixture {
    fn cleanup(self) -> io::Result<()> {
        self._owned.cleanup()
    }
}

fn commit_with_file(
    repository: &Repository,
    parent: Option<Oid>,
    path: &str,
    contents: &[u8],
    message: &str,
) -> TestResult<Oid> {
    let parent_commit = parent.map(|oid| repository.find_commit(oid)).transpose()?;
    let parent_tree = parent_commit
        .as_ref()
        .map(|commit| commit.tree())
        .transpose()?;
    let mut builder = repository.treebuilder(parent_tree.as_ref())?;
    let blob = repository.blob(contents)?;
    builder.insert(path, blob, 0o100644)?;
    let tree_id = builder.write()?;
    let tree = repository.find_tree(tree_id)?;
    let signature = Signature::now("Relay fixture", "relay-fixture@example.invalid")?;
    let oid = match parent_commit.as_ref() {
        Some(parent_commit) => repository.commit(
            None,
            &signature,
            &signature,
            message,
            &tree,
            &[parent_commit],
        )?,
        None => repository.commit(
            Some("refs/heads/main"),
            &signature,
            &signature,
            message,
            &tree,
            &[],
        )?,
    };
    Ok(oid)
}

fn set_reference(repository: &Repository, name: &str, oid: Oid) -> TestResult<()> {
    repository.reference(name, oid, true, "seed real fixture stream tip")?;
    Ok(())
}

fn checkout_commit(repository: &Repository, oid: Oid, detached: bool) -> TestResult<()> {
    if detached {
        repository.set_head_detached(oid)?;
    } else {
        repository.set_head("refs/heads/main")?;
    }
    let commit = repository.find_commit(oid)?;
    let mut checkout = CheckoutBuilder::new();
    checkout.force().remove_untracked(true).update_index(true);
    repository.checkout_tree(commit.as_object(), Some(&mut checkout))?;
    let mut index = repository.index()?;
    index.write()?;
    Ok(())
}

fn collect_files(root: &Path, directory: &Path, snapshot: &mut FileSnapshot) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_files(root, &path, snapshot)?;
        } else {
            let relative_path = path.strip_prefix(root).map_err(io::Error::other)?;
            let contents = if file_type.is_symlink() {
                fs::read_link(&path)?.to_string_lossy().as_bytes().to_vec()
            } else {
                fs::read(&path)?
            };
            snapshot.insert(relative_path.to_path_buf(), contents);
        }
    }
    Ok(())
}

fn diagnose(fixture: &Fixture) -> TestResult<Value> {
    let args = [String::from("diagnose"), String::from("teams")];
    Ok(sidequest_query::run(
        &args,
        Some(&fixture.photon_worktree),
        &fixture.home,
    )?)
}

#[test]
fn diagnoses_actual_nested_origin_and_stream_tips() -> TestResult<()> {
    let fixture = Fixture::create(false)?;
    let before = fixture.snapshot()?;
    let response = diagnose(&fixture)?;
    let after = fixture.snapshot()?;
    let record = response
        .as_array()
        .and_then(|records| records.first())
        .ok_or_else(|| io::Error::other("diagnose must return the seeded teams record"))?;

    assert_eq!(
        record["originTip"],
        json!(fixture.origin_tip.to_string()),
        "REAL_DIAGNOSE_CONTRACT: originTip must be the independently recorded photon ref OID"
    );
    assert_eq!(record["streamTip"], json!(fixture.stream_tip.to_string()));
    assert_eq!(record["mergeBase"], json!(fixture.merge_base.to_string()));
    assert_eq!(record["originRef"], json!(fixture.origin_ref));
    assert_eq!(record["baseSha"], json!(fixture.base_sha.to_string()));
    assert_eq!(record["worktreeExists"], json!(true));
    assert_eq!(record["staleBase"], json!(false));
    assert_eq!(record["originAhead"], json!(false));
    assert_eq!(
        before, after,
        "diagnose must preserve all fixture files, refs, registry data, and indexes"
    );
    fixture.cleanup()?;
    Ok(())
}

#[test]
fn diagnoses_stale_nested_origin_from_real_refs() -> TestResult<()> {
    let fixture = Fixture::create(true)?;
    let before = fixture.snapshot()?;
    let response = diagnose(&fixture)?;
    let after = fixture.snapshot()?;
    let record = response
        .as_array()
        .and_then(|records| records.first())
        .ok_or_else(|| io::Error::other("diagnose must return the seeded teams record"))?;

    assert_eq!(
        record["staleBase"],
        json!(true),
        "STALE_DIAGNOSE_CONTRACT: a base at the original photon commit must be stale"
    );
    assert_eq!(record["originAhead"], json!(true));
    assert_eq!(record["originTip"], json!(fixture.origin_tip.to_string()));
    assert_eq!(record["streamTip"], json!(fixture.stream_tip.to_string()));
    assert_eq!(record["mergeBase"], json!(fixture.merge_base.to_string()));
    assert_eq!(record["baseSha"], json!(fixture.base_sha.to_string()));
    assert_eq!(record["originRef"], json!(fixture.origin_ref));
    assert_eq!(record["worktreeExists"], json!(true));
    assert_eq!(
        before, after,
        "diagnose must preserve all fixture files, refs, registry data, and indexes"
    );
    fixture.cleanup()?;
    Ok(())
}
