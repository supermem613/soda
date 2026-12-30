use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, IndexAddOption, Oid, Repository, Signature};
use serde_json::{json, Value};
use soda_rs::git_engine::GitRepository;
use soda_rs::sidequest_fold;
use soda_rs::sidequest_registry::{mutate_global_sidequests, SidequestEntry};
use soda_rs::workspace_init;
use uuid::Uuid;

#[test]
fn reserved_metadata_finish_recovery_public_cli_receipt_and_journal(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new();
    let invoke = |args: &[&str]| {
        let (code, stdout, stderr) =
            crate::support::native_cli::run_in_process_cli(&fixture.main, &fixture.home, args);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        serde_json::from_str::<Value>(&stdout).expect("CLI envelope")
    };
    assert_eq!(invoke(&["init"])["ok"], true);
    let native = Repository::open(&fixture.main)?;
    let mut index = native.index()?;
    index.read_tree(&native.find_commit(fixture.photon_oid)?.tree()?)?;
    for path in [
        ".sd/.lock",
        ".sd/repo-id",
        ".sd/meta.json",
        ".sd/git-hooks/pre-commit",
        ".sd/git-hooks/pre-push",
        ".sd/git-hooks/prepare-commit-msg",
    ] {
        if !fixture.main.join(path).exists() {
            fs::write(fixture.main.join(path), b"legacy metadata\n")?;
        }
        index.add_path(Path::new(path))?;
    }
    let tree = native.find_tree(index.write_tree()?)?;
    index.read(true)?;
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")?;
    let tip = native.commit(
        None,
        &signature,
        &signature,
        "legacy tracked metadata",
        &tree,
        &[&native.find_commit(fixture.photon_oid)?],
    )?;
    native.reference("refs/sd/streams/photon", tip, true, "legacy sidequest tip")?;
    let child = Repository::open(&fixture.photon)?;
    let child_tree = child.find_tree(tree.id())?;
    child.checkout_tree(
        child_tree.as_object(),
        Some(git2::build::CheckoutBuilder::new().force()),
    )?;
    child.set_head_detached(tip)?;
    let fold = native
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Fold sidequest photon",
            &tree,
            &[
                &native.find_commit(fixture.root_oid)?,
                &native.find_commit(tip)?,
            ],
        )?
        .to_string();
    let live_metadata = fs::read(fixture.main.join(".sd/meta.json"))?;
    let preview = invoke(&["sidequest", "finish", "photon", "-t", &fold, "-n"]);
    assert_eq!(preview["data"][0]["status"], "planned");
    assert_eq!(
        preview["data"][0]["reservedPaths"]
            .as_array()
            .expect("reserved paths")
            .len(),
        6
    );
    let result = invoke(&["sidequest", "finish", "photon", "-t", &fold]);
    assert_eq!(result["data"][0]["status"], "finished");
    assert_eq!(result["data"][0]["cleanup"], "pruned");
    let cleanup = Oid::from_str(result["data"][0]["commit"].as_str().expect("cleanup"))?;
    let commit = native.find_commit(cleanup)?;
    assert_eq!(
        commit.parent_ids().collect::<Vec<_>>(),
        vec![Oid::from_str(&fold)?]
    );
    assert!(commit.tree()?.get_name(".sd").is_none());
    assert_eq!(fs::read(fixture.main.join("photon.txt"))?, b"photon\n");
    assert_eq!(fs::read(fixture.main.join(".sd/meta.json"))?, live_metadata);
    assert!(Path::new(
        result["data"][0]["recoveryBackup"]
            .as_str()
            .expect("backup path")
    )
    .is_file());
    let inspected = invoke(&["sidequest", "inspect", "photon"]);
    assert_eq!(inspected["data"]["mergeCommit"], cleanup.to_string());
    let repeated = invoke(&["sidequest", "finish", "photon", "-t", &fold]);
    assert_eq!(repeated["data"][0]["commit"], cleanup.to_string());
    let journal = invoke(&["journal", "-v", "sidequest", "-m", "5"]);
    assert!(journal["data"]["operations"]
        .as_array()
        .expect("events")
        .iter()
        .any(|entry| {
            entry["argv"] == json!(["sidequest", "finish", "photon", "-t", fold])
                && entry["status"] == "ok"
                && entry["exitCode"] == 0
        }));
    let help = crate::support::native_cli::run_in_process_cli(
        &fixture.main,
        &fixture.home,
        ["help", "sidequest"],
    );
    assert_eq!(help.0, 0);
    assert!(help.2.contains("finish feature-x -t <existing-fold> -n"));
    Ok(())
}

struct OwnedFixtureRoot {
    path: PathBuf,
    cleaned: bool,
}

impl OwnedFixtureRoot {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("soda-relay5-finish-{}", Uuid::new_v4()));
        fs::create_dir(&path)
            .unwrap_or_else(|error| panic!("create fixture root {}: {error}", path.display()));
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
            Ok(()) => {
                self.cleaned = true;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.cleaned = true;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

impl Drop for OwnedFixtureRoot {
    fn drop(&mut self) {
        if let Err(error) = self.cleanup() {
            eprintln!(
                "fixture cleanup failed for {}: {error}",
                self.path.display()
            );
        }
    }
}

struct Fixture {
    owned_root: OwnedFixtureRoot,
    main: PathBuf,
    photon: PathBuf,
    teams: PathBuf,
    home: PathBuf,
    root_oid: Oid,
    photon_oid: Oid,
    teams_oid: Oid,
}

impl Fixture {
    fn new() -> Self {
        let owned_root = OwnedFixtureRoot::new();
        let root = owned_root.path.clone();
        let main = root.join("main");
        let photon = root.join("photon");
        let teams = root.join("teams");
        let home = root.join("home");
        fs::create_dir_all(&home).expect("create disposable home");

        let root_oid = initial_commit(&main);
        let fixture_uuid = Uuid::new_v4();
        fs::create_dir_all(main.join(".sd")).expect("create fixture workspace identity directory");
        fs::write(
            main.join(".sd").join("repo-id"),
            fixture_uuid.to_string().as_bytes(),
        )
        .expect("seed fixture repository identity");
        fs::write(main.join(".git").join("info").join("exclude"), b"/.sd/\n")
            .expect("exclude fixture workspace state from Git status");
        let repo_identity = workspace_init::ensure_repo_identity(&main)
            .expect("ensure fixture repository identity")
            .into_inner();
        assert_eq!(repo_identity, fixture_uuid.to_string());

        let photon_oid = child_commit(&main, root_oid, "photon.txt", b"photon\n", "photon");
        let teams_oid = child_commit(&main, photon_oid, "teams.txt", b"teams\n", "teams");
        {
            let repository = Repository::open(&main).expect("open fixture repository");
            repository
                .reference(
                    "refs/sd/streams/photon",
                    photon_oid,
                    true,
                    "seed photon stream",
                )
                .expect("create photon stream ref");
            repository
                .reference(
                    "refs/sd/streams/teams",
                    teams_oid,
                    true,
                    "seed teams stream",
                )
                .expect("create teams stream ref");
        }

        let git_repository = GitRepository::discover(&main).expect("discover fixture repository");
        git_repository
            .worktree_add_detached(&photon, photon_oid)
            .expect("create detached photon worktree");
        git_repository
            .worktree_add_detached(&teams, teams_oid)
            .expect("create detached teams worktree");

        let photon_entry = sidequest_entry(
            "photon",
            &photon,
            &main,
            &repo_identity,
            "main",
            "refs/heads/main",
            root_oid,
        );
        let teams_entry = sidequest_entry(
            "teams",
            &teams,
            &main,
            &format!("repo:{repo_identity}"),
            "photon",
            "refs/sd/streams/photon",
            photon_oid,
        );
        mutate_global_sidequests(&home, |registry| {
            registry
                .sidequests
                .insert("photon".to_owned(), photon_entry);
            registry.sidequests.insert("teams".to_owned(), teams_entry);
        })
        .expect("seed disposable sidequest registry");

        Self {
            owned_root,
            main,
            photon,
            teams,
            home,
            root_oid,
            photon_oid,
            teams_oid,
        }
    }

    fn advance_photon(&mut self) -> Oid {
        let later = child_commit(
            &self.main,
            self.photon_oid,
            "photon-later.txt",
            b"photon later\n",
            "photon later",
        );
        let repository = Repository::open(&self.main).expect("open fixture repository");
        repository
            .reference(
                "refs/sd/streams/photon",
                later,
                true,
                "advance photon stream",
            )
            .expect("advance photon stream ref");
        GitRepository::discover(&self.photon)
            .expect("discover photon worktree")
            .checkout_detached(later)
            .expect("advance photon worktree");
        self.photon_oid = later;
        later
    }

    fn set_teams_ref(&self, target: Oid) {
        Repository::open(&self.main)
            .expect("open fixture repository")
            .reference("refs/sd/streams/teams", target, true, "set teams stream")
            .expect("set teams stream ref");
    }

    fn set_teams_base(&self, base: Oid) {
        mutate_global_sidequests(&self.home, |registry| {
            registry
                .sidequests
                .get_mut("teams")
                .expect("teams registry entry")
                .base_sha = base.to_string();
        })
        .expect("set teams base SHA");
    }

    fn add_finish_check_gate(&mut self) {
        let package_oid = child_commit(
            &self.main,
            self.teams_oid,
            "package.json",
            br#"{"scripts":{"test":"configured-placeholder"}}"#,
            "add configured finish-check fixture",
        );
        Repository::open(&self.main)
            .expect("open fixture repository")
            .reference(
                "refs/sd/streams/teams",
                package_oid,
                true,
                "advance teams stream",
            )
            .expect("advance teams stream ref");
        GitRepository::discover(&self.teams)
            .expect("discover teams worktree")
            .checkout_detached(package_oid)
            .expect("advance teams worktree");
        self.teams_oid = package_oid;

        let profile = self.home.join(".sd");
        fs::create_dir_all(&profile).expect("create disposable profile directory");
        fs::write(
            profile.join("config.json"),
            br#"{"version":1,"sidequest":{"finishCheck":"auto"}}"#,
        )
        .expect("configure disposable finish-check gate");
    }

    fn snapshot(&self) -> FixtureSnapshot {
        collect_files(&self.owned_root.path).expect("snapshot fixture files")
    }

    fn main_snapshot(&self) -> MainSnapshot {
        let repository = Repository::open(&self.main).expect("open main worktree");
        let index = repository.index().expect("read main index");
        MainSnapshot {
            head: head_snapshot(&repository, "main"),
            main_ref: direct_ref_target(&repository, "refs/heads/main"),
            index_bytes: fs::read(index.path().expect("main index path"))
                .expect("read main index bytes"),
            product_files: collect_files(&self.main)
                .expect("snapshot main product files")
                .into_iter()
                .filter(|(path, _)| !path.starts_with(".git") && !path.starts_with(".sd"))
                .collect(),
        }
    }

    fn cleanup(mut self) {
        self.owned_root.cleanup().unwrap_or_else(|error| {
            panic!(
                "remove fixture root {}: {error}",
                self.owned_root.path.display()
            )
        });
    }
}

#[derive(Debug, PartialEq, Eq)]
struct HeadSnapshot {
    symbolic_target: Option<String>,
    target: Option<Oid>,
}

type FixtureSnapshot = BTreeMap<PathBuf, Vec<u8>>;

#[derive(Debug, PartialEq, Eq)]
struct MainSnapshot {
    head: HeadSnapshot,
    main_ref: Option<Oid>,
    index_bytes: Vec<u8>,
    product_files: BTreeMap<PathBuf, Vec<u8>>,
}

fn initial_commit(repo_path: &Path) -> Oid {
    let repository = Repository::init(repo_path).expect("initialize main Git repository");
    let mut config = repository
        .config()
        .expect("open fixture repository configuration")
        .open_level(git2::ConfigLevel::Local)
        .expect("open fixture repository local configuration");
    config
        .set_str("user.name", "Soda Test")
        .expect("set fixture-local user.name");
    config
        .set_str("user.email", "soda-test@example.invalid")
        .expect("set fixture-local user.email");
    config
        .set_bool("core.autocrlf", false)
        .expect("disable fixture-local core.autocrlf");
    fs::write(repo_path.join("main.txt"), b"main\n").expect("write main fixture product");
    let mut index = repository.index().expect("read initial index");
    index
        .add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
        .expect("stage main fixture product");
    index.write().expect("persist initial fixture index");
    let tree_id = index.write_tree().expect("write initial tree");
    let tree = repository.find_tree(tree_id).expect("find initial tree");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").expect("create fixture signature");
    let root_oid = repository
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
        .reference("refs/heads/main", root_oid, true, "create main ref")
        .expect("create main branch ref");
    repository
        .set_head("refs/heads/main")
        .expect("point main HEAD at main branch");
    root_oid
}

fn child_commit(repo_path: &Path, parent: Oid, path: &str, contents: &[u8], message: &str) -> Oid {
    let repository = Repository::open(repo_path).expect("open repository for fixture commit");
    let parent_commit = repository.find_commit(parent).expect("find fixture parent");
    let parent_tree = parent_commit.tree().expect("read fixture parent tree");
    let blob = repository
        .blob(contents)
        .expect("write fixture commit blob");
    let mut tree_builder = repository
        .treebuilder(Some(&parent_tree))
        .expect("create fixture tree builder");
    tree_builder
        .insert(path, blob, 0o100644)
        .expect("insert fixture tree entry");
    let tree_id = tree_builder.write().expect("write fixture tree");
    let tree = repository
        .find_tree(tree_id)
        .expect("find fixture commit tree");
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
    repo_root: &Path,
    repo_identity: &str,
    origin_wt_name: &str,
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
        origin_wt_name: origin_wt_name.to_owned(),
        repo_root: repo_root.to_string_lossy().into_owned(),
        repo_identity: Some(repo_identity.to_owned()),
        stream: name.to_owned(),
        origin_stream: origin_wt_name.to_owned(),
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

fn head_snapshot(repository: &Repository, name: &str) -> HeadSnapshot {
    let head = repository
        .head()
        .unwrap_or_else(|error| panic!("read {name} HEAD: {error}"));
    HeadSnapshot {
        symbolic_target: head
            .symbolic_target()
            .expect("read HEAD symbolic target")
            .map(str::to_owned),
        target: head.target(),
    }
}

fn direct_ref_target(repository: &Repository, name: &str) -> Option<Oid> {
    match repository.find_reference(name) {
        Ok(reference) => {
            assert!(
                reference
                    .symbolic_target()
                    .expect("read fixture reference symbolic target")
                    .is_none(),
                "fixture reference {name} must be direct"
            );
            reference.target()
        }
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => panic!("read fixture reference {name}: {error}"),
    }
}

fn collect_files(root: &Path) -> io::Result<BTreeMap<PathBuf, Vec<u8>>> {
    let mut files = BTreeMap::new();
    collect_files_below(root, root, &mut files)?;
    Ok(files)
}

fn collect_files_below(
    root: &Path,
    directory: &Path,
    files: &mut BTreeMap<PathBuf, Vec<u8>>,
) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .expect("fixture descendant path")
            .to_path_buf();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_files_below(root, &path, files)?;
        } else if file_type.is_file() {
            files.insert(relative, fs::read(&path)?);
        } else if file_type.is_symlink() {
            files.insert(
                relative,
                fs::read_link(&path)?.to_string_lossy().as_bytes().to_vec(),
            );
        }
    }
    Ok(())
}

fn native_args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn successful_preview(args: &[&str], caller: &Path, home: &Path) -> Value {
    let result = sidequest_fold::run(&native_args(args), Some(caller), home);
    assert!(
        result.is_ok(),
        "PREVIEW_CONTRACT: expected a successful planned finish preview; returned error: {}",
        result
            .as_ref()
            .err()
            .map(ToString::to_string)
            .unwrap_or_else(|| "<none>".to_owned())
    );
    result.expect("preview success asserted")
}

fn successful_nested_finish(args: &[&str], caller: &Path, home: &Path) -> Value {
    let result = sidequest_fold::run(&native_args(args), Some(caller), home);
    assert!(
        result.is_ok(),
        "NESTED_ORIGIN_CONTRACT: expected finish from the recorded nested origin; returned error: {}",
        result
            .as_ref()
            .err()
            .map(ToString::to_string)
            .unwrap_or_else(|| "<none>".to_owned())
    );
    result.expect("nested finish success asserted")
}

fn assert_planned_row(
    row: &Value,
    name: &str,
    current: Oid,
    incoming: Oid,
    base: Oid,
    stale: bool,
    next: &str,
) {
    assert!(
        row.is_object(),
        "planned finish must be an object record: {row}"
    );
    assert_eq!(row["status"], "planned");
    assert_eq!(row["name"], name);
    assert_eq!(row["stream"], name);
    assert_eq!(row["stale"], stale);
    assert_eq!(row["current"], current.to_string());
    assert_eq!(row["incoming"], incoming.to_string());
    assert_eq!(row["base"], base.to_string());
    assert_eq!(row["tip"], incoming.to_string());
    assert_eq!(row["next"], json!([format!("sd sidequest {next} {name}")]));
}

fn assert_merge_ancestry(fixture: &Fixture, merged_oid: Oid) {
    let repository = Repository::open(&fixture.main).expect("open fixture repository");
    let merged = repository
        .find_commit(merged_oid)
        .expect("find merged fixture commit");
    let parents = merged.parent_ids().collect::<Vec<_>>();
    assert!(
        parents.contains(&fixture.photon_oid),
        "merged commit ancestry must include original photon commit"
    );
    assert!(
        parents.contains(&fixture.teams_oid),
        "merged commit ancestry must include original teams commit"
    );
}

#[test]
fn previews_nested_finish_without_changing_workspaces() {
    let fixture = Fixture::new();
    let before = fixture.snapshot();

    let row = successful_preview(&["finish", "teams", "-n"], &fixture.photon, &fixture.home);

    assert_planned_row(
        &row[0],
        "teams",
        fixture.photon_oid,
        fixture.teams_oid,
        fixture.photon_oid,
        false,
        "finish",
    );
    let after = fixture.snapshot();
    assert_eq!(
        after, before,
        "PREVIEW_PRESERVATION: nested finish preview changed fixture state"
    );
    fixture.cleanup();
}

#[test]
fn previews_stale_nested_finish_without_changing_workspaces() {
    let mut fixture = Fixture::new();
    let recorded_base = fixture.photon_oid;
    let current = fixture.advance_photon();
    let before = fixture.snapshot();

    let row = successful_preview(&["finish", "teams", "-n"], &fixture.photon, &fixture.home);

    assert_planned_row(
        &row[0],
        "teams",
        current,
        fixture.teams_oid,
        recorded_base,
        true,
        "refresh",
    );
    let after = fixture.snapshot();
    assert_eq!(
        after, before,
        "PREVIEW_PRESERVATION: stale nested finish preview changed fixture state"
    );
    fixture.cleanup();
}

#[test]
fn previews_already_integrated_nested_finish_without_pruning() {
    let fixture = Fixture::new();
    fixture.set_teams_ref(fixture.photon_oid);
    fixture.set_teams_base(fixture.photon_oid);
    let before = fixture.snapshot();

    let row = successful_preview(&["finish", "teams", "-n"], &fixture.photon, &fixture.home);

    assert_planned_row(
        &row[0],
        "teams",
        fixture.photon_oid,
        fixture.photon_oid,
        fixture.photon_oid,
        false,
        "finish",
    );
    let after = fixture.snapshot();
    assert_eq!(
        after, before,
        "PREVIEW_PRESERVATION: already-integrated finish preview changed fixture state"
    );
    fixture.cleanup();
}

#[test]
fn finishes_into_recorded_nested_origin() {
    let fixture = Fixture::new();
    let main_before = fixture.main_snapshot();

    let receipt = successful_nested_finish(&["finish", "teams"], &fixture.photon, &fixture.home);

    let merged_text = receipt[0]["commit"]
        .as_str()
        .expect("finish receipt commit");
    let merged_oid = Oid::from_str(merged_text).expect("parse finish commit");
    let photon_repository = Repository::open(&fixture.photon).expect("open photon worktree");
    assert_eq!(
        photon_repository.head().expect("read photon HEAD").target(),
        Some(merged_oid)
    );
    assert_eq!(
        direct_ref_target(&photon_repository, "refs/sd/streams/photon"),
        Some(merged_oid)
    );
    assert_eq!(
        fs::read(fixture.photon.join("teams.txt")).expect("read folded teams content"),
        b"teams\n"
    );
    assert_merge_ancestry(&fixture, merged_oid);

    let main_after = fixture.main_snapshot();
    assert_eq!(
        main_after, main_before,
        "NESTED_MAIN_PRESERVATION: finish from photon changed the main checkout"
    );
    fixture.cleanup();
}

#[test]
fn finishes_from_inside_without_changing_main_checkout() {
    let fixture = Fixture::new();
    let main_before = fixture.main_snapshot();

    let result = sidequest_fold::run(
        &native_args(&["finish", "teams"]),
        Some(&fixture.teams),
        &fixture.home,
    );
    let main_after = fixture.main_snapshot();
    assert!(
        result.is_ok() && main_after == main_before,
        "NESTED_MAIN_PRESERVATION: finish from inside must succeed without changing the main checkout; returned error: {}",
        result
            .as_ref()
            .err()
            .map(ToString::to_string)
            .unwrap_or_else(|| "<none>".to_owned())
    );
    let receipt = result.expect("nested finish success and main preservation asserted");

    let merged_text = receipt[0]["commit"]
        .as_str()
        .expect("finish receipt commit");
    let merged_oid = Oid::from_str(merged_text).expect("parse finish commit");
    let repository = Repository::open(&fixture.main).expect("open fixture repository");
    assert_eq!(
        direct_ref_target(&repository, "refs/sd/streams/photon"),
        Some(merged_oid)
    );
    assert_merge_ancestry(&fixture, merged_oid);

    let main_after = fixture.main_snapshot();
    assert_eq!(
        main_after, main_before,
        "NESTED_MAIN_PRESERVATION: finish from inside changed the main checkout"
    );
    fixture.cleanup();
}

#[test]
fn previews_nested_batch_without_refreshing_any_stream() {
    let mut fixture = Fixture::new();
    let teams_base = fixture.photon_oid;
    let current_photon = fixture.advance_photon();
    fixture.add_finish_check_gate();
    let before = fixture.snapshot();

    let result = sidequest_fold::run(
        &native_args(&["finish", "-a", "-n"]),
        Some(&fixture.photon),
        &fixture.home,
    );
    assert!(
        result.is_ok(),
        "PREVIEW_CONTRACT: expected successful nested batch preview; returned error: {}",
        result
            .as_ref()
            .err()
            .map(ToString::to_string)
            .unwrap_or_else(|| "<none>".to_owned())
    );
    let rows = result.expect("batch preview success asserted");
    let rows = rows
        .as_array()
        .expect("batch preview must return an array of planned records");
    assert_eq!(rows.len(), 2);
    assert_planned_row(
        &rows[0],
        "photon",
        fixture.root_oid,
        current_photon,
        fixture.root_oid,
        false,
        "finish",
    );
    assert_planned_row(
        &rows[1],
        "teams",
        current_photon,
        fixture.teams_oid,
        teams_base,
        true,
        "refresh",
    );
    let after = fixture.snapshot();
    assert_eq!(
        after, before,
        "PREVIEW_PRESERVATION: nested batch preview refreshed, pruned, committed, checked out, recorded, or gated"
    );
    fixture.cleanup();
}
