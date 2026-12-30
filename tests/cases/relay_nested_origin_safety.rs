use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, IndexAddOption, Oid, Repository, Signature};
use serde_json::json;
use sha2::{Digest, Sha256};
use soda_rs::git_engine::GitRepository;
use soda_rs::sidequest_fold;
use soda_rs::sidequest_registry::{mutate_global_sidequests, SidequestEntry};
use soda_rs::workspace_init;
use uuid::Uuid;

struct OwnedRoot {
    path: PathBuf,
    cleaned: bool,
}

impl OwnedRoot {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soda-nested-origin-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).expect("create owned fixture root");
        Self {
            path,
            cleaned: false,
        }
    }

    fn cleanup(&mut self) -> io::Result<()> {
        if self.cleaned {
            return Ok(());
        }
        match fs::remove_dir_all(&self.path) {
            Ok(()) => self.cleaned = true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => self.cleaned = true,
            Err(error) => return Err(error),
        }
        Ok(())
    }
}

impl Drop for OwnedRoot {
    fn drop(&mut self) {
        if let Err(error) = self.cleanup() {
            eprintln!("fixture cleanup failed at {}: {error}", self.path.display());
        }
    }
}

struct Fixture {
    owned: OwnedRoot,
    main: PathBuf,
    photon: PathBuf,
    teams: PathBuf,
    home: PathBuf,
    photon_oid: Oid,
    teams_oid: Oid,
}

impl Fixture {
    fn new() -> Self {
        let owned = OwnedRoot::new();
        let root = owned.path.clone();
        let main = root.join("main");
        let photon = root.join("photon");
        let teams = root.join("teams");
        let home = root.join("home");
        fs::create_dir_all(&home).expect("create disposable home");
        let root_oid = initial_commit(&main);
        let fixture_uuid = Uuid::new_v4();
        fs::create_dir_all(main.join(".sd")).expect("create fixture identity directory");
        fs::write(
            main.join(".sd/repo-id"),
            fixture_uuid.to_string().as_bytes(),
        )
        .expect("write fixture UUID");
        fs::write(main.join(".git/info/exclude"), b"/.sd/\n")
            .expect("exclude fixture workspace identity");
        let identity = workspace_init::ensure_repo_identity(&main)
            .expect("ensure shared repository identity")
            .into_inner();
        assert_eq!(identity, fixture_uuid.to_string());

        let photon_oid = child_commit(&main, root_oid, "photon.txt", b"photon\n", "photon");
        let teams_oid = child_commit(&main, photon_oid, "teams.txt", b"teams\n", "teams");
        {
            let repository = Repository::open(&main).expect("open fixture repository");
            repository
                .reference("refs/sd/streams/photon", photon_oid, true, "seed photon")
                .expect("create photon stream ref");
            repository
                .reference("refs/sd/streams/teams", teams_oid, true, "seed teams")
                .expect("create teams stream ref");
        }
        let repository = GitRepository::discover(&main).expect("discover fixture repository");
        repository
            .worktree_add_detached(&photon, photon_oid)
            .expect("create Photon worktree");
        repository
            .worktree_add_detached(&teams, teams_oid)
            .expect("create Teams worktree");
        for path in [&main, &photon, &teams] {
            Repository::open(path)
                .expect("open fixture worktree")
                .index()
                .expect("read fixture worktree index")
                .write()
                .expect("persist fixture worktree index");
        }

        let parent = sidequest_entry(
            "photon",
            &photon,
            &main,
            &identity,
            "main",
            "refs/heads/main",
            root_oid,
        );
        let child = sidequest_entry(
            "teams",
            &teams,
            &main,
            &identity,
            "photon",
            "refs/sd/streams/photon",
            photon_oid,
        );
        mutate_global_sidequests(&home, |registry| {
            registry.sidequests.insert("photon".to_owned(), parent);
            registry.sidequests.insert("teams".to_owned(), child);
        })
        .expect("persist parent and child registry entries");

        assert_ne!(root_oid, photon_oid);
        assert_ne!(photon_oid, teams_oid);
        assert_ne!(root_oid, teams_oid);
        Self {
            owned,
            main,
            photon,
            teams,
            home,
            photon_oid,
            teams_oid,
        }
    }

    fn dirty_parent(&self, tracked: bool, staged: bool) -> (Vec<u8>, Option<Oid>) {
        let (path, contents) = if tracked {
            ("photon.txt", b"locally edited Photon\n".to_vec())
        } else {
            ("draft.txt", b"untracked Photon draft\n".to_vec())
        };
        fs::write(self.photon.join(path), &contents).expect("write dirty Photon fixture file");
        let staged_blob = if staged {
            let repository = Repository::open(&self.photon).expect("open Photon worktree");
            let mut index = repository.index().expect("read Photon index");
            index
                .add_path(Path::new(path))
                .expect("stage dirty Photon fixture file");
            index.write().expect("persist dirty Photon index");
            Some(
                index
                    .get_path(Path::new(path), 0)
                    .expect("find staged Photon fixture file")
                    .id,
            )
        } else {
            None
        };
        (contents, staged_blob)
    }

    fn main_snapshot(&self) -> WorktreeSnapshot {
        worktree_snapshot(&self.main, "refs/heads/main")
    }

    fn semantic_snapshot(&self) -> FixtureSnapshot {
        FixtureSnapshot {
            main: worktree_snapshot(&self.main, "refs/heads/main"),
            photon: worktree_snapshot(&self.photon, "refs/sd/streams/photon"),
            teams: worktree_snapshot(&self.teams, "refs/sd/streams/teams"),
            registry: fs::read(self.home.join(".sd/sidequests.json"))
                .expect("read fixture registry"),
        }
    }

    fn cleanup(mut self) {
        self.owned
            .cleanup()
            .unwrap_or_else(|error| panic!("remove fixture root: {error}"));
    }
}

#[derive(Debug, PartialEq, Eq)]
struct HeadSnapshot {
    symbolic: Option<String>,
    target: Option<Oid>,
}

#[derive(Debug, PartialEq, Eq)]
struct WorktreeSnapshot {
    head: HeadSnapshot,
    reference: Option<Oid>,
    index: Vec<u8>,
    products: BTreeMap<PathBuf, Vec<u8>>,
}

#[derive(Debug, PartialEq, Eq)]
struct FixtureSnapshot {
    main: WorktreeSnapshot,
    photon: WorktreeSnapshot,
    teams: WorktreeSnapshot,
    registry: Vec<u8>,
}

fn initial_commit(path: &Path) -> Oid {
    let repository = Repository::init(path).expect("initialize main repository");
    let mut config = repository
        .config()
        .expect("read local repository config")
        .open_level(git2::ConfigLevel::Local)
        .expect("open fixture local config");
    config
        .set_str("user.name", "Soda Test")
        .expect("set fixture user.name");
    config
        .set_str("user.email", "soda-test@example.invalid")
        .expect("set fixture user.email");
    config
        .set_bool("core.autocrlf", false)
        .expect("disable line-ending conversion in fixture");
    fs::write(path.join("main.txt"), b"main\n").expect("write main product");
    let mut index = repository.index().expect("read main index");
    index
        .add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
        .expect("stage main product");
    index.write().expect("persist main index");
    let tree_id = index.write_tree().expect("write main tree");
    let tree = repository.find_tree(tree_id).expect("find main tree");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").expect("create fixture signature");
    let oid = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "main root",
            &tree,
            &[],
        )
        .expect("create main root commit");
    repository
        .reference("refs/heads/main", oid, true, "seed main")
        .expect("create main branch ref");
    repository
        .set_head("refs/heads/main")
        .expect("attach main HEAD");
    oid
}

fn child_commit(repo: &Path, parent: Oid, path: &str, data: &[u8], message: &str) -> Oid {
    let repository = Repository::open(repo).expect("open repository for fixture commit");
    let parent_commit = repository.find_commit(parent).expect("find fixture parent");
    let parent_tree = parent_commit.tree().expect("read fixture parent tree");
    let blob = repository.blob(data).expect("write fixture blob");
    let mut builder = repository
        .treebuilder(Some(&parent_tree))
        .expect("create fixture tree builder");
    builder
        .insert(path, blob, 0o100644)
        .expect("insert fixture file");
    let tree_id = builder.write().expect("write fixture tree");
    let tree = repository.find_tree(tree_id).expect("find fixture tree");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").expect("create fixture signature");
    repository
        .commit(
            None,
            &signature,
            &signature,
            message,
            &tree,
            &[&parent_commit],
        )
        .expect("create fixture child commit")
}

fn sidequest_entry(
    name: &str,
    path: &Path,
    root: &Path,
    identity: &str,
    origin_name: &str,
    origin_ref: &str,
    base: Oid,
) -> SidequestEntry {
    SidequestEntry {
        entry_id: None,
        integration_mode: None,
        finish_mode: None,
        landing: None,
        name: name.to_owned(),
        path: path.to_string_lossy().into_owned(),
        wt_name: name.to_owned(),
        origin_wt_name: origin_name.to_owned(),
        repo_root: root.to_string_lossy().into_owned(),
        repo_identity: Some(identity.to_owned()),
        stream: name.to_owned(),
        origin_stream: origin_name.to_owned(),
        origin_ref: origin_ref.to_owned(),
        base_sha: base.to_string(),
        owner: None,
        state: "active".to_owned(),
        created_at: "2026-10-07T00:00:00Z".to_owned(),
        merged_commit: None,
        setup: None,
        cow: None,
        metadata: None,
    }
}

fn worktree_snapshot(path: &Path, reference: &str) -> WorktreeSnapshot {
    let repository = Repository::open(path).expect("open fixture worktree");
    let head = repository.head().expect("read fixture HEAD");
    let index = repository.index().expect("read fixture index");
    WorktreeSnapshot {
        head: HeadSnapshot {
            symbolic: head
                .symbolic_target()
                .expect("read fixture HEAD symbolic target")
                .map(str::to_owned),
            target: head.target(),
        },
        reference: direct_ref(&repository, reference),
        index: fs::read(index.path().expect("fixture index path")).expect("read index bytes"),
        products: product_files(path).expect("snapshot fixture products"),
    }
}

fn direct_ref(repository: &Repository, name: &str) -> Option<Oid> {
    match repository.find_reference(name) {
        Ok(reference) => reference.target(),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => panic!("read fixture ref {name}: {error}"),
    }
}

fn product_files(root: &Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>> {
    let mut files = BTreeMap::new();
    product_files_below(root, root, &mut files)?;
    Ok(files)
}

fn product_files_below(
    root: &Path,
    directory: &Path,
    files: &mut BTreeMap<PathBuf, Vec<u8>>,
) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let relative = path.strip_prefix(root).expect("fixture relative path");
        if relative == Path::new(".git") || relative == Path::new(".sd") {
            continue;
        }
        if entry.file_type()?.is_dir() {
            product_files_below(root, &path, files)?;
        } else if entry.file_type()?.is_file() {
            files.insert(relative.to_path_buf(), fs::read(path)?);
        }
    }
    Ok(())
}

fn merge_has_expected_parents(repo: &Path, merged: Oid, photon: Oid, teams: Oid) -> bool {
    Repository::open(repo)
        .expect("open repository for ancestry")
        .find_commit(merged)
        .expect("find merged commit")
        .parent_ids()
        .collect::<Vec<_>>()
        .as_slice()
        == [photon, teams]
}

fn run_finish(name: &str, caller: &Path, home: &Path) -> Result<serde_json::Value, String> {
    sidequest_fold::run(
        &[String::from("finish"), name.to_owned()],
        Some(caller),
        home,
    )
    .map_err(|error| error.to_string())
}

#[test]
fn runs_combined_legacy_hook_diff_diagnose_and_finish_workflow() {
    let fixture = Fixture::new();
    let workspace = soda_rs::workspace_paths::WorkspacePaths::from_repo_root(&fixture.main);
    fs::write(
        workspace.config_path(),
        json!({"profileDir": fixture.home}).to_string(),
    )
    .expect("isolate the combined workflow profile");
    workspace_init::initialize(&fixture.main, "combined-proof")
        .expect("initialize combined workspace");
    let prior = fixture.owned.path.join("prior-hooks");
    fs::create_dir_all(&prior).expect("create combined prior hook directory");
    let prior_hook = prior.join("post-merge");
    fs::write(&prior_hook, "fixture hook\n").expect("write combined prior hook");
    let prior_config = prior.to_string_lossy().into_owned();
    let managed_config = workspace
        .git_interlock_hooks_dir()
        .to_string_lossy()
        .into_owned();
    let captured_at = "2026-10-07T00:00:00Z";
    let fields = [
        &prior_config,
        &prior_config,
        "install-adopt-prior-hooks",
        "1",
        captured_at,
        &managed_config,
    ];
    let token: String = Sha256::digest(fields.join("\0").as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let metadata = serde_json::to_vec(&json!({
        "version": 1, "priorHooksPath": prior_config, "resolvedHooksPath": prior_config,
        "scope": "install-adopt-prior-hooks", "generation": 1,
        "capturedAt": captured_at, "currentConfig": managed_config, "restorationToken": token,
    }))
    .expect("serialize combined legacy provenance");
    fs::write(workspace.git_interlock_meta_path(), &metadata)
        .expect("write combined legacy provenance");
    fs::create_dir_all(workspace.git_interlock_hooks_dir())
        .expect("create combined managed hook directory");
    fs::write(
        workspace.git_interlock_hooks_dir().join("prior.path"),
        format!("{prior_config}\n"),
    )
    .expect("write matching combined prior-hook pointer");
    GitRepository::discover(&fixture.main)
        .expect("discover combined root")
        .set_local_config_value("core.hooksPath", &prior_config)
        .expect("select original hooks");
    let Err(legacy_err) = workspace_init::cli_workspace(&fixture.main, "combined-proof") else {
        panic!(
            "Principle #8: normal cli_workspace must reject legacy provenance before doctor fix"
        );
    };
    assert!(
        legacy_err.to_string().contains("sd doctor fix"),
        "expected sd doctor fix hint: {legacy_err}"
    );
    let repaired = soda_rs::render_at(&fixture.main, ["doctor", "fix"]);
    assert_eq!(repaired.exit_code, 0, "{}", repaired.stdout);
    let migrated_metadata =
        fs::read(workspace.git_interlock_meta_path()).expect("read migrated provenance");
    workspace_init::cli_workspace(&fixture.main, "combined-proof")
        .expect("admit migrated provenance after doctor fix");
    assert_eq!(
        soda_rs::hook_protocol::lifecycle_hook_path(&fixture.main, "post-merge")
            .expect("resolve migrated hook"),
        Some(prior_hook),
    );

    fs::write(fixture.main.join("main.txt"), "owned main edit\n")
        .expect("edit combined named file");
    fs::write(fixture.main.join(".fallowrc.json"), "{\"fixture\":1}\n")
        .expect("create automatic dotfile");
    let assigned = soda_rs::render_at(&fixture.main, ["assign", "-c", "proof-owner", "main.txt"]);
    assert_eq!(assigned.exit_code, 0, "{}", assigned.stdout);
    let before = fixture.semantic_snapshot();
    let pending_before = fs::read(workspace.pending_path("main")).expect("read combined pending");
    let automatic = soda_rs::diff::run(&[".fallowrc.json".to_owned()], &fixture.main)
        .expect("select combined automatic dotfile");
    assert_eq!(automatic[1]["cl"], "default");
    assert_eq!(automatic[1]["readOnly"], true);
    assert_eq!(automatic[1]["newContent"], "{\"fixture\":1}\n");
    assert!(
        automatic[1]["diff"]
            .as_str()
            .is_some_and(|patch| patch.contains("+{\"fixture\":1}")),
        "combined automatic add must include its content hunk: {automatic}"
    );
    let selected = soda_rs::diff::run(&["main.txt".to_owned()], &fixture.main)
        .expect("select combined named file");
    let chunks: Vec<_> = selected
        .as_array()
        .expect("combined diff array")
        .iter()
        .filter(|record| record["kind"] == "chunk")
        .collect();
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0]["cl"], "proof-owner");
    let diagnosis = soda_rs::sidequest_query::run(
        &["diagnose".to_owned(), "teams".to_owned()],
        Some(&fixture.photon),
        &fixture.home,
    )
    .expect("diagnose combined nested child");
    assert_eq!(diagnosis[0]["originTip"], fixture.photon_oid.to_string());
    assert_eq!(diagnosis[0]["streamTip"], fixture.teams_oid.to_string());
    assert_eq!(diagnosis[0]["evidenceStatus"], "available");
    let preview = sidequest_fold::run(
        &["finish".to_owned(), "teams".to_owned(), "-n".to_owned()],
        Some(&fixture.photon),
        &fixture.home,
    )
    .expect("preview combined nested finish");
    assert_eq!(preview[0]["status"], "planned");
    assert_eq!(preview[0]["stale"], false);
    assert_eq!(fixture.semantic_snapshot(), before);
    assert_eq!(
        fs::read(workspace.pending_path("main")).expect("read unchanged pending"),
        pending_before
    );
    assert_eq!(
        fs::read(workspace.git_interlock_meta_path()).expect("read unchanged provenance"),
        migrated_metadata
    );
    let main_before = fixture.main_snapshot();
    let receipt =
        run_finish("teams", &fixture.photon, &fixture.home).expect("finish combined nested child");
    assert_eq!(receipt[0]["status"], "finished");
    assert_eq!(fixture.main_snapshot(), main_before);
    assert_eq!(
        fs::read(fixture.photon.join("teams.txt")).expect("read combined folded content"),
        b"teams\n"
    );
    let hooks = soda_rs::interlock::inspect_git_interlock(&fixture.photon)
        .expect("inspect surviving origin hooks");
    assert!(hooks.healthy && hooks.is_managed, "{hooks:?}");
    soda_rs::interlock::uninstall_git_interlock(&fixture.photon)
        .expect("restore main managed hooks");
    soda_rs::interlock::uninstall_git_interlock(&fixture.main)
        .expect("restore combined prior hooks");
    assert_eq!(
        GitRepository::discover(&fixture.main)
            .expect("rediscover combined root")
            .local_config_value("core.hooksPath")
            .expect("read combined restored config"),
        Some(prior_config),
    );
    assert_eq!(
        fs::read(workspace.git_interlock_meta_path()).expect("read retained migrated bytes"),
        migrated_metadata
    );
    fixture.cleanup();
}

fn configure_ordinary_origin(fixture: &Fixture) {
    let main = Repository::open(&fixture.main).expect("open main");
    let root_oid = main
        .head()
        .expect("read main HEAD")
        .target()
        .expect("root tip");
    main.reference("refs/heads/photon", root_oid, true, "seed colliding branch")
        .expect("create main branch alias");
    main.reference(
        "refs/heads/other",
        fixture.photon_oid,
        true,
        "seed ordinary origin",
    )
    .expect("create ordinary origin branch");
    main.set_head("refs/heads/photon")
        .expect("attach main branch");
    Repository::open(&fixture.photon)
        .expect("open ordinary origin")
        .set_head("refs/heads/other")
        .expect("attach ordinary origin branch");
    mutate_global_sidequests(&fixture.home, |registry| {
        registry.sidequests.remove("photon");
        let entry = registry.sidequests.get_mut("teams").expect("Teams entry");
        entry.origin_ref = "refs/heads/other".to_owned();
        entry.origin_stream = "default".to_owned();
    })
    .expect("record ordinary origin without a parent sidequest");
}

#[test]
fn finishes_registered_origin_before_matching_main_branch() {
    let fixture = Fixture::new();
    configure_ordinary_origin(&fixture);
    let main_before = fixture.main_snapshot();

    let receipt = run_finish("teams", &fixture.teams, &fixture.home).expect("finish Teams");

    assert!(
        fixture.main_snapshot() == main_before,
        "REGISTERED_ORIGIN_PRECEDENCE: finish must preserve main"
    );
    let merged = Oid::from_str(receipt[0]["commit"].as_str().expect("merged commit"))
        .expect("parse merged commit");
    assert_eq!(
        fs::read(fixture.photon.join("teams.txt")).expect("folded Teams"),
        b"teams\n"
    );
    assert_eq!(
        Repository::open(&fixture.photon)
            .expect("open Photon")
            .head()
            .expect("Photon HEAD")
            .target(),
        Some(merged)
    );
    assert!(merge_has_expected_parents(
        &fixture.main,
        merged,
        fixture.photon_oid,
        fixture.teams_oid
    ));
    fixture.cleanup();
}

#[test]
fn finishes_refuse_missing_registered_origin_with_preserved_state() {
    let fixture = Fixture::new();
    configure_ordinary_origin(&fixture);
    fs::remove_dir_all(&fixture.photon).expect("remove owned parent checkout");
    let before = product_files(&fixture.owned.path).expect("snapshot owned fixture");

    let result = run_finish("teams", &fixture.teams, &fixture.home);

    assert!(
        product_files(&fixture.owned.path).expect("snapshot refusal") == before,
        "REGISTERED_MISSING_ORIGIN_REFUSAL: missing parent must preserve fixture state"
    );
    let error = result.expect_err("registered missing origin must refuse");
    assert!(
        error.contains("photon") && error.contains("missing"),
        "{error}"
    );
    fixture.cleanup();
}

#[test]
fn finishes_nested_origin_preserving_unrelated_work() {
    let cases = [
        ("unstaged tracked", true, false),
        ("staged tracked", true, true),
        ("untracked", false, false),
    ];
    let mut failures = Vec::new();
    for (label, tracked, staged) in cases {
        let fixture = Fixture::new();
        let (dirty_bytes, staged_blob) = fixture.dirty_parent(tracked, staged);
        let main_before = fixture.main_snapshot();
        let result = run_finish("teams", &fixture.photon, &fixture.home);
        match result {
            Err(error) => failures.push(format!("{label}: finish failed: {error}")),
            Ok(receipt) => {
                if receipt[0]["status"] != "finished" {
                    failures.push(format!("{label}: unexpected receipt {receipt}"));
                }
                let merged = receipt[0]["commit"]
                    .as_str()
                    .and_then(|value| Oid::from_str(value).ok());
                if let Some(merged) = merged {
                    let repository = Repository::open(&fixture.photon).expect("open Photon");
                    if repository.head().expect("read Photon HEAD").target() != Some(merged)
                        || direct_ref(&repository, "refs/sd/streams/photon") != Some(merged)
                    {
                        failures.push(format!("{label}: Photon HEAD or stream ref was not merged"));
                    }
                    if !merge_has_expected_parents(
                        &fixture.main,
                        merged,
                        fixture.photon_oid,
                        fixture.teams_oid,
                    ) {
                        failures.push(format!("{label}: merged commit ancestry is incorrect"));
                    }
                    if let Some(blob) = staged_blob {
                        let index = repository.index().expect("read Photon index");
                        if index
                            .get_path(Path::new("photon.txt"), 0)
                            .map(|entry| entry.id)
                            != Some(blob)
                        {
                            failures.push(format!("{label}: staged Photon blob was not retained"));
                        }
                    }
                } else {
                    failures.push(format!("{label}: receipt omitted a valid mergedCommit"));
                }
                let folded_teams = fs::read(fixture.photon.join("teams.txt")).ok();
                if folded_teams.as_deref() != Some(b"teams\n") {
                    failures.push(format!(
                        "{label}: folded Teams content is incorrect: {folded_teams:?}"
                    ));
                }
                let dirty_path = if tracked { "photon.txt" } else { "draft.txt" };
                if fs::read(fixture.photon.join(dirty_path)).ok().as_deref()
                    != Some(dirty_bytes.as_slice())
                {
                    failures.push(format!("{label}: dirty Photon bytes changed"));
                }
            }
        }
        if fixture.main_snapshot() != main_before {
            failures.push(format!("{label}: main checkout changed"));
        }
        fixture.cleanup();
    }
    assert!(
        failures.is_empty(),
        "NESTED_PARENT_SAFETY: {}",
        failures.join("; ")
    );
}

#[test]
fn finishes_from_inside_synchronously_materializing_parent() {
    let fixture = Fixture::new();
    let main_before = fixture.main_snapshot();
    let result = run_finish("teams", &fixture.teams, &fixture.home);
    let mut failures = Vec::new();
    let merged = match result {
        Ok(receipt) => receipt[0]["commit"]
            .as_str()
            .and_then(|value| Oid::from_str(value).ok()),
        Err(error) => {
            failures.push(format!("inside finish failed: {error}"));
            None
        }
    };
    if let Some(merged) = merged {
        let photon = Repository::open(&fixture.photon).expect("open Photon worktree");
        if photon.head().expect("read Photon HEAD").target() != Some(merged)
            || direct_ref(&photon, "refs/sd/streams/photon") != Some(merged)
        {
            failures.push("Photon HEAD or ref was not synchronously updated".to_owned());
        }
        if photon
            .index()
            .expect("read Photon index")
            .write_tree()
            .expect("write expected Photon index tree")
            != photon
                .find_commit(merged)
                .expect("find merged commit")
                .tree_id()
        {
            failures.push("Photon index does not match merged tree".to_owned());
        }
        if !merge_has_expected_parents(&fixture.main, merged, fixture.photon_oid, fixture.teams_oid)
        {
            failures.push("inside merge ancestry is incorrect".to_owned());
        }
    }
    let folded_teams = fs::read(fixture.photon.join("teams.txt")).ok();
    if folded_teams.as_deref() != Some(b"teams\n") {
        failures.push(format!(
            "Photon did not contain exact folded Teams content on return: {folded_teams:?}"
        ));
    }
    if fixture.main_snapshot() != main_before {
        failures.push("inside finish changed main checkout".to_owned());
    }
    fixture.cleanup();
    assert!(
        failures.is_empty(),
        "NESTED_INSIDE_MATERIALIZATION: {}",
        failures.join("; ")
    );
}

#[test]
fn finishes_from_inside_preserving_dirty_parent_on_refusal() {
    let fixture = Fixture::new();
    fixture.dirty_parent(true, false);
    let before = fixture.semantic_snapshot();
    let result = run_finish("teams", &fixture.teams, &fixture.home);
    let mut failures = Vec::new();
    match result {
        Err(error) if error.contains("uncommitted changes") => {}
        Err(error) => failures.push(format!("wrong refusal error: {error}")),
        Ok(receipt) => failures.push(format!("dirty Photon finish was not refused: {receipt}")),
    }
    if fixture.semantic_snapshot() != before {
        failures.push("refusal changed semantic fixture state".to_owned());
    }
    fixture.cleanup();
    assert!(
        failures.is_empty(),
        "NESTED_DIRTY_PARENT_REFUSAL: {}",
        failures.join("; ")
    );
}
