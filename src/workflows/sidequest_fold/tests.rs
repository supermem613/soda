use super::*;
use crate::sidequest_registry::SidequestEntry;
use crate::test_support::Required;
use git2::{IndexAddOption, Repository, Signature};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    repo: PathBuf,
    home: PathBuf,
    sidequest: PathBuf,
    name: String,
    base: Oid,
}

impl Fixture {
    fn new(label: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("soda-sidequest-fold-{label}-{id}"));
        let repo = root.join("repo");
        let home = root.join("home");
        let sidequest = root.join("sidequest");
        fs::create_dir_all(&repo)?;
        fs::create_dir_all(&home)?;

        let git_repository = Repository::init(&repo)?;
        let mut config = git_repository.config()?;
        config.set_str("user.name", "Soda Test")?;
        config.set_str("user.email", "soda-test@example.invalid")?;
        drop(config);
        fs::write(repo.join("README.md"), "base\n")?;
        let mut index = git_repository.index()?;
        index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)?;
        let tree_id = index.write_tree()?;
        let tree = git_repository.find_tree(tree_id)?;
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")?;
        let base =
            git_repository.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])?;
        git_repository.reference("refs/heads/main", base, true, "create origin stream")?;
        git_repository.reference("refs/heads/local", base, true, "create local head")?;
        git_repository.set_head("refs/heads/main")?;
        drop(tree);
        drop(index);
        drop(git_repository);

        let wrapper = GitRepository::discover(&repo)?;
        crate::workspace_init::initialize(&repo, "sidequest-fold")?;
        crate::stream::register_sidequest_stream(&repo, "alpha", "sidequest-fold")?;
        wrapper.worktree_add_detached(&sidequest, base)?;
        crate::stream::register_sidequest_worktree(&repo, &sidequest, "alpha", "sidequest-fold")?;
        Repository::open(&repo)?.set_head("refs/heads/local")?;

        let name = "alpha".to_owned();
        let entry = SidequestEntry {
            entry_id: None,
            name: name.clone(),
            path: sidequest.to_string_lossy().into_owned(),
            wt_name: name.clone(),
            origin_wt_name: "local".to_owned(),
            repo_root: repo.to_string_lossy().into_owned(),
            repo_identity: None,
            stream: name.clone(),
            origin_stream: "main".to_owned(),
            origin_ref: "refs/heads/main".to_owned(),
            base_sha: base.to_string(),
            owner: None,
            state: "active".to_owned(),
            created_at: "2026-09-27T00:00:00Z".to_owned(),
            merged_commit: None,
            setup: None,
            cow: None,
            metadata: None,
        };
        mutate_global_sidequests(&home, |registry| {
            registry.sidequests.insert(name.clone(), entry);
        })?;

        Ok(Self {
            root,
            repo,
            home,
            sidequest,
            name,
            base,
        })
    }

    fn set_origin_tip(&self, tip: Oid) {
        GitRepository::discover(&self.repo)
            .required("discover")
            .update_reference_cas("refs/heads/main", tip, Some(self.base))
            .required("origin tip");
    }

    fn set_stream_tip(&self, tip: Oid) {
        GitRepository::discover(&self.repo)
            .required("discover")
            .update_reference_cas(&stream_reference(&self.name), tip, Some(self.base))
            .required("stream tip");
    }

    fn set_base_sha(&self, base_sha: Oid) {
        mutate_global_sidequests(&self.home, |registry| {
            registry
                .sidequests
                .get_mut(&self.name)
                .required("entry")
                .base_sha = base_sha.to_string();
        })
        .required("base sha");
    }

    fn set_state(&self, state: &str) {
        mutate_global_sidequests(&self.home, |registry| {
            registry
                .sidequests
                .get_mut(&self.name)
                .required("entry")
                .state = state.to_owned();
        })
        .required("state");
    }

    fn origin_head(&self) -> Option<String> {
        GitRepository::discover(&self.repo)
            .required("discover")
            .info()
            .head
            .clone()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.root) {
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::NotFound,
                "failed to remove sidequest fold test fixture {}: {error}",
                self.root.display(),
            );
        }
    }
}

fn args(verb: &str, name: &str) -> Vec<String> {
    vec![verb.to_owned(), name.to_owned()]
}

fn child_commit(repo_path: &Path, parent: Oid, path: &str, contents: &str) -> Oid {
    let repository = Repository::open(repo_path).required("open repository");
    let parent_commit = repository.find_commit(parent).required("parent");
    let parent_tree = parent_commit.tree().required("parent tree");
    let blob = repository.blob(contents.as_bytes()).required("blob");
    let mut tree_builder = repository
        .treebuilder(Some(&parent_tree))
        .required("tree builder");
    tree_builder
        .insert(path, blob, 0o100644)
        .required("tree entry");
    let tree_id = tree_builder.write().required("tree");
    let tree = repository.find_tree(tree_id).required("tree object");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
    repository
        .commit(
            None,
            &signature,
            &signature,
            "test child",
            &tree,
            &[&parent_commit],
        )
        .required("child commit")
}

#[test]
fn batch_finish_refuses_one_description() {
    let error = match run(
        &[
            "finish".to_owned(),
            "-a".to_owned(),
            "-d".to_owned(),
            "one fold".to_owned(),
        ],
        None,
        Path::new("."),
    ) {
        Err(error) => error,
        Ok(value) => panic!("batch description succeeded: {value}"),
    };
    assert!(error.to_string().contains("batch finish"));
}

#[test]
fn named_finish_refuses_an_owner_mismatch() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("owner")?;
    mutate_global_sidequests(&fixture.home, |registry| {
        registry
            .sidequests
            .get_mut(&fixture.name)
            .required("entry")
            .owner = Some("alice".to_owned());
    })
    .required("owner");

    let error = match run(
        &[
            "finish".to_owned(),
            fixture.name.clone(),
            "-o".to_owned(),
            "bob".to_owned(),
        ],
        Some(&fixture.repo),
        &fixture.home,
    ) {
        Err(error) => error,
        Ok(value) => panic!("owner mismatch was accepted: {value}"),
    };

    assert!(error.to_string().contains("owner does not match"));
    assert!(read_global_sidequests(&fixture.home)
        .required("registry")
        .sidequests
        .contains_key(&fixture.name));
    Ok(())
}

#[test]
fn batch_finish_folds_only_the_matching_owner() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("batch")?;
    let identity = crate::workspace_init::ensure_repo_identity(&fixture.repo)
        .required("identity")
        .into_inner();
    mutate_global_sidequests(&fixture.home, |registry| {
        let entry = registry.sidequests.get_mut(&fixture.name).required("entry");
        entry.repo_identity = Some(identity);
        entry.owner = Some("alice".to_owned());
    })
    .required("scope");

    let result = run(
        &["finish".to_owned(), "-o".to_owned(), "alice".to_owned()],
        Some(&fixture.repo),
        &fixture.home,
    )?;

    assert_eq!(result[0]["status"], "finished");
    assert!(read_global_sidequests(&fixture.home)?.sidequests.is_empty());
    Ok(())
}

#[test]
fn stale_finish_fails_before_registry_delete() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("stale")?;
    let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
    fixture.set_origin_tip(origin_tip);

    let error = match run(
        &args("finish", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    ) {
        Err(error) => error,
        Ok(value) => panic!("stale finish succeeded: {value}"),
    };

    assert!(error.to_string().contains("refreshed"));
    assert!(read_global_sidequests(&fixture.home)?
        .sidequests
        .contains_key(&fixture.name));
    Ok(())
}

#[test]
fn published_finish_fails() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("published")?;
    fixture.set_state("published");

    let error = match run(
        &args("finish", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    ) {
        Err(error) => error,
        Ok(value) => panic!("published finish succeeded: {value}"),
    };

    assert!(error.to_string().contains("published"));
    assert!(error.to_string().contains("cannot be finished locally"));
    Ok(())
}

#[test]
fn ancestor_finish_removes_registry_entry_without_moving_origin_head(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("ancestor")?;
    let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
    fixture.set_origin_tip(origin_tip);
    fixture.set_base_sha(origin_tip);
    let before_head = fixture.origin_head();

    let result = run(
        &args("finish", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    )?;

    assert_eq!(result[0]["status"], "finished");
    assert_eq!(result[0]["commit"], origin_tip.to_string());
    assert_eq!(result[0]["parents"], json!([]));
    assert_eq!(fixture.origin_head(), before_head);
    assert!(read_global_sidequests(&fixture.home)?.sidequests.is_empty());
    assert!(!fixture.sidequest.exists());
    Ok(())
}

#[test]
fn finish_reuses_healthy_origin_owned_hooks_without_provenance(
) -> Result<(), Box<dyn std::error::Error>> {
    for merge in [true, false] {
        let fixture = Fixture::new(if merge { "legacy-merge" } else { "legacy-noop" })?;
        if merge {
            let tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
            fixture.set_stream_tip(tip);
        }
        let installed = crate::interlock::install_git_interlock(&fixture.repo)?;
        fs::remove_file(
            crate::workspace_paths::WorkspacePaths::from_repo_root(&fixture.repo)
                .git_interlock_meta_path(),
        )?;
        let rejected = run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )
        .expect_err(
            "Principle #8: finish must reject provenance-less legacy hooks before doctor fix",
        );
        assert!(
            rejected.to_string().contains("sd doctor fix"),
            "installed={installed:?}; rejected={rejected}"
        );

        assert!(!crate::interlock::migrate_legacy_interlock_for_doctor(&fixture.repo)?.is_empty());
        let before = crate::interlock::inspect_git_interlock(&fixture.repo)?;
        let result = run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        );

        assert_eq!(
            result
                .map(|value| value[0]["status"].clone())
                .map_err(|error| error.to_string()),
            Ok(json!("finished")),
            "installed={installed:?}; before={before:?}",
        );
    }
    Ok(())
}

#[test]
fn finish_keeps_legacy_policy_when_repair_or_relocation_needs_provenance(
) -> Result<(), Box<dyn std::error::Error>> {
    for inherited in [false, true] {
        let fixture = Fixture::new(if inherited {
            "shared-legacy"
        } else {
            "stale-legacy"
        })?;
        let tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
        fixture.set_stream_tip(tip);
        let owner = if inherited {
            &fixture.sidequest
        } else {
            &fixture.repo
        };
        crate::workspace_init::initialize(owner, "legacy-policy")?;
        let installed = crate::interlock::install_git_interlock(owner)?;
        fs::remove_file(
            crate::workspace_paths::WorkspacePaths::from_repo_root(owner).git_interlock_meta_path(),
        )?;
        if inherited {
            fs::remove_file(installed.hooks_dir.join("prior.path"))?;
            fs::remove_file(
                crate::workspace_paths::WorkspacePaths::from_repo_root(&fixture.repo)
                    .git_interlock_meta_path(),
            )?;
            let inspection_err = crate::interlock::inspect_git_interlock(&fixture.repo)
                .expect_err("Principle #8: inspect must reject provenance-less legacy hooks");
            assert!(
                inspection_err
                    .to_string()
                    .contains("legacy Git interlock without provenance")
                    && inspection_err.to_string().contains("sd doctor fix"),
                "{inspection_err}"
            );
        } else {
            fs::write(installed.hooks_dir.join("pre-push"), b"stale\n")?;
        }
        let before_head = fixture.origin_head();
        let before_config = fs::read(fixture.repo.join(".git").join("config"))?;

        let error = run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )
        .expect_err("repair or relocation still requires original provenance");

        if inherited {
            assert!(
                error
                    .to_string()
                    .contains("legacy Git interlock without provenance")
                    && error.to_string().contains("sd doctor fix"),
                "{error}"
            );
        } else {
            assert!(
                error.to_string().starts_with(
                    "could not restore origin git interlock before sidequest cleanup: missing Git interlock provenance"
                ),
                "{error}"
            );
        }
        assert_eq!(fixture.origin_head(), before_head);
        assert_eq!(
            fs::read(fixture.repo.join(".git").join("config"))?,
            before_config
        );
        assert_eq!(
            read_global_sidequests(&fixture.home)?.sidequests[&fixture.name].state,
            "active"
        );
    }
    Ok(())
}

#[test]
fn finish_restores_origin_managed_hooks_before_pruning_sidequest(
) -> Result<(), Box<dyn std::error::Error>> {
    for merge in [false, true] {
        let fixture = Fixture::new(if merge { "merge-hooks" } else { "no-op-hooks" })?;
        if merge {
            let tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
            fixture.set_stream_tip(tip);
        }
        crate::workspace_init::initialize(&fixture.sidequest, "sidequest-finish")?;
        crate::interlock::ensure_git_interlock(&fixture.sidequest)?;
        let before = crate::interlock::inspect_git_interlock(&fixture.sidequest)?;
        assert!(before.healthy, "sidequest hooks must own shared protection");

        let result = run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )?;

        assert_eq!(result[0]["status"], "finished");
        assert!(!fixture.sidequest.exists());
        let after = crate::interlock::inspect_git_interlock(&fixture.repo)?;
        assert!(
            after.healthy
                && after.is_managed
                && after.configured_hooks_path == Some(after.hooks_dir.clone()),
            "origin hooks must be restored after finish: {after:?}"
        );
        let meta = crate::workspace_init::read_repo_meta(&fixture.repo)?
            .required("origin repository metadata");
        assert_eq!(
            meta.repo_path,
            fixture.repo.to_string_lossy(),
            "origin metadata must be restored after finish"
        );
    }
    Ok(())
}

#[test]
fn commit_block_refuses_sidequest_merge_writers_and_preserves_preview(
) -> Result<(), Box<dyn std::error::Error>> {
    for operation in ["refresh", "finish"] {
        let fixture = Fixture::new(operation)?;
        let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
        let stream_tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
        fixture.set_origin_tip(origin_tip);
        fixture.set_stream_tip(stream_tip);
        if operation == "finish" {
            fixture.set_base_sha(origin_tip);
        }
        crate::config::run_cli(
            &fixture.sidequest,
            &[
                "set".to_owned(),
                "commit.blocked".to_owned(),
                "true".to_owned(),
            ],
        )
        .required("enable shared commit policy");
        let repository = GitRepository::discover(&fixture.repo)?;
        let before_head = repository.head_commit()?;
        let before_registry =
            read_global_sidequests(&fixture.home)?.sidequests[&fixture.name].clone();
        let before_contents = fs::read(fixture.sidequest.join("README.md"))?;
        if operation == "finish" {
            let preview = run(
                &["finish".to_owned(), fixture.name.clone(), "-n".to_owned()],
                Some(&fixture.repo),
                &fixture.home,
            )?;
            assert_eq!(preview[0]["name"], fixture.name);
        }
        let mut command = args(operation, &fixture.name);
        if operation == "finish" {
            command.push("-f".to_owned());
        }
        let refusal = match run(&command, Some(&fixture.repo), &fixture.home) {
            Err(error) => error,
            Ok(value) => panic!("blocked sidequest {operation} succeeded: {value}"),
        };
        assert!(refusal.to_string().contains("commit.blocked=true"));
        assert_eq!(repository.head_commit()?, before_head);
        assert_eq!(
            reference_target(&repository, &stream_reference(&fixture.name))?,
            stream_tip
        );
        assert_eq!(
            reference_target(&repository, "refs/heads/main")?,
            origin_tip
        );
        assert_eq!(
            read_global_sidequests(&fixture.home)?.sidequests[&fixture.name].base_sha,
            before_registry.base_sha
        );
        assert_eq!(
            fs::read(fixture.sidequest.join("README.md"))?,
            before_contents
        );
        crate::config::run_cli(
            &fixture.sidequest,
            &[
                "set".to_owned(),
                "commit.blocked".to_owned(),
                "false".to_owned(),
            ],
        )
        .required("disable shared commit policy");
        let result = run(&command, Some(&fixture.repo), &fixture.home)?;
        let result_record = if operation == "finish" {
            &result[0]
        } else {
            &result
        };
        assert_eq!(
            result_record["status"],
            if operation == "refresh" {
                "refreshed"
            } else {
                "finished"
            }
        );
    }
    Ok(())
}

#[test]
fn commit_block_allows_sidequest_noop_and_already_folded_finish(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("no-commit-policy")?;
    crate::config::run_cli(
        &fixture.sidequest,
        &[
            "set".to_owned(),
            "commit.blocked".to_owned(),
            "true".to_owned(),
        ],
    )
    .required("block sidequest commit creation");
    let refreshed = run(
        &args("refresh", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    )?;
    assert_eq!(refreshed["status"], "up-to-date");
    assert_eq!(refreshed["baseSha"], fixture.base.to_string());
    let finished = run(
        &args("finish", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    )?;
    assert_eq!(finished[0]["commit"], fixture.base.to_string());
    assert_eq!(fixture.origin_head(), Some(fixture.base.to_string()));
    Ok(())
}

#[test]
fn non_ancestor_finish_creates_ordered_merge_commit_and_removes_registry_entry(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("merge")?;
    let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
    let stream_tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
    fixture.set_origin_tip(origin_tip);
    fixture.set_base_sha(origin_tip);
    fixture.set_stream_tip(stream_tip);

    let result = run(
        &args("finish", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    )?;

    assert_eq!(result[0]["status"], "finished");
    let merged = Oid::from_str(
        result[0]["commit"]
            .as_str()
            .ok_or("merged commit is not a string")?,
    )?;
    let repository = Repository::open(&fixture.repo)?;
    let commit = repository.find_commit(merged)?;
    assert_eq!(commit.parent_id(0)?, origin_tip);
    assert_eq!(commit.parent_id(1)?, stream_tip);
    assert_eq!(repository.head()?.target(), Some(merged));
    assert!(read_global_sidequests(&fixture.home)?.sidequests.is_empty());
    assert!(!fixture.sidequest.exists());
    Ok(())
}

fn assert_finish_receipt_keys(receipt: &Value) -> Result<(), Box<dyn std::error::Error>> {
    let mut keys = receipt
        .as_object()
        .ok_or("finish receipt is not an object")?
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "cleanup",
            "commit",
            "finishCheck",
            "name",
            "parents",
            "reason",
            "receipt",
            "status",
        ]
    );

    let mut finish_check_keys = receipt["finishCheck"]
        .as_object()
        .ok_or("finishCheck is not an object")?
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    finish_check_keys.sort_unstable();
    assert_eq!(finish_check_keys, ["bypassed"]);

    let mut details_keys = receipt["receipt"]
        .as_object()
        .ok_or("nested receipt is not an object")?
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    details_keys.sort_unstable();
    assert_eq!(details_keys, ["mergeCommit", "parents", "reviewCommands"]);
    Ok(())
}

#[test]
fn finish_success_receipt_carries_actual_graph_and_cleanup(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("receipt-merge")?;
    let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
    let stream_tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
    fixture.set_origin_tip(origin_tip);
    fixture.set_base_sha(origin_tip);
    fixture.set_stream_tip(stream_tip);

    let result = run(
        &args("finish", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    )?;
    let receipt = &result[0];
    assert_finish_receipt_keys(receipt)?;
    assert_eq!(receipt["status"], "finished");
    assert_eq!(receipt["cleanup"], "pruned");
    assert_eq!(receipt["reason"], Value::Null);
    assert_eq!(receipt["finishCheck"]["bypassed"], false);

    let merged = Oid::from_str(
        receipt["commit"]
            .as_str()
            .ok_or("merge commit is not a string")?,
    )?;
    let parents = vec![origin_tip.to_string(), stream_tip.to_string()];
    let repository = Repository::open(&fixture.repo)?;
    let commit = repository.find_commit(merged)?;
    let actual_parents = commit.parent_ids().collect::<Vec<_>>();
    assert_eq!(actual_parents, [origin_tip, stream_tip]);
    assert_eq!(receipt["parents"], json!(parents));
    assert_eq!(receipt["receipt"]["mergeCommit"], merged.to_string());
    assert_eq!(receipt["receipt"]["parents"], json!(parents));
    assert_eq!(
        receipt["receipt"]["reviewCommands"],
        json!([
            format!("sd diff -c {merged}"),
            format!("sd vdiff -c {merged}"),
            format!("sd sidequest inspect {merged}"),
        ])
    );

    let integrated = Fixture::new("receipt-integrated")?;
    let integrated_tip = child_commit(&integrated.repo, integrated.base, "origin.txt", "origin\n");
    integrated.set_origin_tip(integrated_tip);
    integrated.set_base_sha(integrated_tip);
    let result = run(
        &args("finish", &integrated.name),
        Some(&integrated.repo),
        &integrated.home,
    )?;
    let receipt = &result[0];
    assert_finish_receipt_keys(receipt)?;
    assert_eq!(receipt["status"], "finished");
    assert_eq!(receipt["cleanup"], "pruned");
    assert_eq!(receipt["commit"], integrated_tip.to_string());
    assert_eq!(receipt["parents"], json!([]));
    assert_eq!(
        receipt["receipt"]["mergeCommit"],
        integrated_tip.to_string()
    );
    assert_eq!(receipt["receipt"]["parents"], json!([]));
    assert_eq!(receipt["finishCheck"]["bypassed"], false);

    let inside = Fixture::new("receipt-orphaned")?;
    Repository::open(&inside.repo)?
        .checkout_head(Some(git2::build::CheckoutBuilder::default().force()))?;
    let result = run(
        &args("finish", &inside.name),
        Some(&inside.sidequest),
        &inside.home,
    )?;
    let receipt = &result[0];
    assert_finish_receipt_keys(receipt)?;
    assert_eq!(receipt["status"], "finished");
    assert_eq!(receipt["cleanup"], "orphaned");
    assert_eq!(receipt["commit"], inside.base.to_string());
    assert_eq!(receipt["finishCheck"]["bypassed"], false);
    Ok(())
}

#[test]
fn finish_batch_receipts_are_flat_records() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("flat-batch")?;
    let identity = crate::workspace_init::ensure_repo_identity(&fixture.repo)?.into_inner();
    let mut entry = read_global_sidequests(&fixture.home)?
        .sidequests
        .remove(&fixture.name)
        .ok_or("fixture sidequest is missing")?;
    entry.repo_identity = Some(identity);
    mutate_global_sidequests(&fixture.home, |registry| {
        registry.sidequests.insert(fixture.name.clone(), entry);
    })?;

    let result = run(
        &["finish".to_owned(), "-a".to_owned()],
        Some(&fixture.repo),
        &fixture.home,
    )?;
    let records = result.as_array().ok_or("batch result is not an array")?;
    assert_eq!(records.len(), 1);
    for (index, record) in records.iter().enumerate() {
        assert!(record.is_object(), "batch record {index} must be an object");
    }
    assert_eq!(records[0]["name"], fixture.name);
    assert_eq!(records[0]["status"], "finished");
    assert_eq!(records[0]["cleanup"], "pruned");
    Ok(())
}

#[test]
fn finished_default_stream_can_push() -> Result<(), Box<dyn std::error::Error>> {
    finished_default_stream_can_publish("push", false)
}

#[test]
fn finished_default_stream_can_sync() -> Result<(), Box<dyn std::error::Error>> {
    finished_default_stream_can_publish("sync", false)
}

#[test]
fn finished_default_stream_can_push_from_inside() -> Result<(), Box<dyn std::error::Error>> {
    finished_default_stream_can_publish("push", true)
}

#[test]
fn finished_default_stream_can_sync_from_inside() -> Result<(), Box<dyn std::error::Error>> {
    finished_default_stream_can_publish("sync", true)
}

fn finished_default_stream_can_publish(
    command: &str,
    from_inside: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new(&format!("{command}-{from_inside}"))?;
    let repository = Repository::open(&fixture.repo).required("open origin");
    repository
        .set_head("refs/heads/main")
        .required("attach origin");
    repository
        .checkout_head(Some(git2::build::CheckoutBuilder::default().force()))
        .required("materialize clean attached origin");
    let remote_path = fixture.root.join("remote.git");
    let remote_repository = Repository::init_bare(&remote_path).required("create remote");
    remote_repository
        .set_head("refs/heads/main")
        .required("set remote branch");
    repository
        .remote("origin", remote_path.to_str().required("remote path"))
        .required("configure origin");
    repository
        .find_remote("origin")
        .required("origin")
        .push(&["refs/heads/main:refs/heads/main"], None)
        .required("publish base");
    crate::workspace_init::initialize(&fixture.repo, "fold-publish-test")
        .required("initialize workspace");
    mutate_global_sidequests(&fixture.home, |registry| {
        let entry = registry
            .sidequests
            .get_mut(&fixture.name)
            .required("sidequest");
        entry.origin_wt_name = "main".to_owned();
        entry.origin_stream = "default".to_owned();
    })
    .required("record default origin");
    crate::remote_sync::run(command, &["-n".to_owned()], &fixture.repo)
        .required("attached origin can preview publication before finish");
    let stream_tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
    fixture.set_stream_tip(stream_tip);

    let result = run(
        &args("finish", &fixture.name),
        Some(if from_inside {
            &fixture.sidequest
        } else {
            &fixture.repo
        }),
        &fixture.home,
    )
    .required("finish into default branch");
    let merged = Oid::from_str(result[0]["commit"].as_str().required("merged commit"))
        .required("merged oid");

    crate::remote_sync::run(command, &[], &fixture.repo)
        .required("finished default stream can publish");

    assert_eq!(
        remote_repository
            .find_reference("refs/heads/main")
            .required("published main")
            .target(),
        Some(merged)
    );
    assert_eq!(
        repository
            .head()
            .required("origin HEAD")
            .name()
            .required("HEAD name"),
        "refs/heads/main"
    );
    Ok(())
}

#[test]
fn conflicted_refresh_records_a_continue_transaction() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("conflict")?;
    crate::workspace_init::initialize(&fixture.repo, "conflict-policy")
        .required("initialize conflict policy workspace");
    let origin_tip = child_commit(&fixture.repo, fixture.base, "README.md", "origin\n");
    let stream_tip = child_commit(&fixture.repo, fixture.base, "README.md", "side\n");
    fixture.set_origin_tip(origin_tip);
    fixture.set_stream_tip(stream_tip);
    crate::config::run_cli(
        &fixture.repo,
        &[
            "set".to_owned(),
            "commit.blocked".to_owned(),
            "true".to_owned(),
        ],
    )
    .required("allow conflict preparation under commit block");

    let result = run(
        &args("refresh", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    )?;

    assert_eq!(result["status"], "conflicted");
    let transaction = walkdir_transaction(&fixture.repo);
    let text = fs::read_to_string(&transaction)?;
    assert!(text.contains("sidequest-refresh"));
    assert!(text.contains(&fixture.name));
    Ok(())
}

fn walkdir_transaction(root: &Path) -> PathBuf {
    fn visit(path: &Path) -> Option<PathBuf> {
        let entries = fs::read_dir(path).ok()?;
        for entry in entries.flatten() {
            let child = entry.path();
            if child.file_name().and_then(|name| name.to_str()) == Some("merge-transaction.json") {
                return Some(child);
            }
            if child.is_dir() {
                if let Some(found) = visit(&child) {
                    return Some(found);
                }
            }
        }
        None
    }
    visit(root).required("sidequest refresh transaction")
}

#[test]
fn refresh_fast_forwards_sidequest_without_moving_origin_head(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("refresh")?;
    let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
    fixture.set_origin_tip(origin_tip);
    let before_head = fixture.origin_head();
    crate::config::run_cli(
        &fixture.repo,
        &[
            "set".to_owned(),
            "commit.blocked".to_owned(),
            "true".to_owned(),
        ],
    )
    .required("allow sidequest fast-forward under commit block");

    let result = run(
        &args("refresh", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    )?;

    assert_eq!(result["status"], "refreshed");
    assert_eq!(fixture.origin_head(), before_head);
    let stream_tip = GitRepository::discover(&fixture.repo)
        .required("discover")
        .resolve_reference(&stream_reference(&fixture.name))
        .required("stream")
        .target;
    assert_eq!(stream_tip, Some(origin_tip));
    let registry = read_global_sidequests(&fixture.home)?;
    assert_eq!(
        registry.sidequests[&fixture.name].base_sha,
        origin_tip.to_string()
    );
    assert_eq!(
        GitRepository::discover(&fixture.sidequest)
            .required("sidequest")
            .info()
            .head
            .as_deref(),
        Some(origin_tip.to_string().as_str())
    );
    Ok(())
}

#[test]
fn finish_from_inside_hollows_the_worktree_and_leaves_an_orphaned_entry(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("hollow")?;
    Repository::open(&fixture.repo)?
        .checkout_head(Some(git2::build::CheckoutBuilder::default().force()))?;

    let result = run(
        &args("finish", &fixture.name),
        Some(&fixture.sidequest),
        &fixture.home,
    )?;

    assert_eq!(result[0]["status"], "finished");
    assert_eq!(result[0]["cleanup"], "orphaned");
    let entry = &read_global_sidequests(&fixture.home)?.sidequests[&fixture.name];
    let merged = fixture.base.to_string();
    assert_eq!(result[0]["commit"], merged);
    assert_eq!(entry.state, "orphaned");
    assert_eq!(entry.merged_commit.as_deref(), Some(merged.as_str()));
    assert!(fixture.sidequest.join(".git").exists());
    assert!(!fixture.sidequest.join("README.md").exists());
    Ok(())
}

#[test]
fn finish_recovers_legacy_origin_with_missing_child() -> Result<(), Box<dyn std::error::Error>> {
    let label = uuid::Uuid::new_v4().to_string();
    let fixture = Fixture::new(&label)?;
    fs::remove_dir_all(&fixture.sidequest).required("remove owned sidequest checkout");
    let root_head = fixture.origin_head();

    let result = run(
        &args("finish", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    )
    .required("finish after child checkout removal");

    assert_eq!(result[0]["status"], "finished");
    assert_eq!(result[0]["commit"], fixture.base.to_string());
    assert_eq!(result[0]["parents"], json!([]));
    assert_eq!(fixture.origin_head(), root_head);
    Ok(())
}

#[test]
fn finish_inside_preserves_already_integrated_origin_checkout(
) -> Result<(), Box<dyn std::error::Error>> {
    let label = uuid::Uuid::new_v4().to_string();
    let fixture = Fixture::new(&label)?;
    Repository::open(&fixture.repo)
        .required("open origin")
        .checkout_head(Some(git2::build::CheckoutBuilder::default().force()))
        .required("clean origin checkout");
    let root_head_path = fixture.repo.join(".git").join("HEAD");
    let root_head = fs::read(&root_head_path).required("read raw origin HEAD");

    let result = run(
        &args("finish", &fixture.name),
        Some(&fixture.sidequest),
        &fixture.home,
    )
    .required("finish already-integrated sidequest from inside");

    assert_eq!(result[0]["status"], "finished");
    assert_eq!(result[0]["cleanup"], "orphaned");
    assert_eq!(result[0]["commit"], fixture.base.to_string());
    assert_eq!(result[0]["parents"], json!([]));
    assert_eq!(
        fs::read(root_head_path).required("read raw origin HEAD after finish"),
        root_head
    );
    Ok(())
}

#[test]
fn finish_refuses_origin_dirt_that_collides_with_the_fold() -> Result<(), Box<dyn std::error::Error>>
{
    let fixture = Fixture::new("overlap")?;
    let stream_tip = child_commit(&fixture.repo, fixture.base, "shared.txt", "side\n");
    fixture.set_stream_tip(stream_tip);
    fs::write(fixture.repo.join("shared.txt"), "dirty\n")?;

    let error = match run(
        &args("finish", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    ) {
        Err(error) => error,
        Ok(value) => panic!("finish with colliding dirt succeeded: {value}"),
    };

    assert!(error.to_string().contains("uncommitted changes"));
    assert!(read_global_sidequests(&fixture.home)?
        .sidequests
        .contains_key(&fixture.name));
    Ok(())
}

#[test]
fn finish_preview_reports_configured_check() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new(&uuid::Uuid::new_v4().to_string())?;
    fs::create_dir_all(fixture.repo.join(".sd")).required("config directory");
    fs::write(
        fixture.repo.join(".sd").join("config.json"),
        r#"{"version":1,"sidequest":{"finishCheck":"cargo test"}}"#,
    )
    .required("configure check");
    let mut preview = args("finish", &fixture.name);
    preview.push("-n".to_owned());
    let receipt = run(&preview, Some(&fixture.repo), &fixture.home).required("planned finish");
    assert_eq!(receipt[0]["status"], "planned");
    assert_eq!(receipt[0]["finishCheck"]["configured"], true);
    assert_eq!(receipt[0]["finishCheck"]["command"], "cargo test");
    assert_eq!(receipt[0]["review"]["diffCommand"], "sd diff -s alpha");
    assert_eq!(
        read_global_sidequests(&fixture.home)
            .required("registry")
            .sidequests[&fixture.name]
            .state,
        "active"
    );
    Ok(())
}

#[test]
fn finish_check_failure_preserves_active_sidequest_and_force_bypasses_it(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("check")?;
    fs::create_dir_all(fixture.repo.join(".sd"))?;
    fs::write(
        fixture.repo.join(".sd").join("config.json"),
        r#"{"version":1,"sidequest":{"finishCheck":"node -e process.exit(29)"}}"#,
    )
    .required("config");

    let error = match run(
        &args("finish", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    ) {
        Err(error) => error,
        Ok(value) => panic!("finish check failure was accepted: {value}"),
    };

    assert!(matches!(&error, SidequestFoldError::CheckFailed(_)));
    assert!(error.to_string().contains("exited with code 29"));
    assert_eq!(
        read_global_sidequests(&fixture.home)?.sidequests[&fixture.name].state,
        "active"
    );

    let mut forced = args("finish", &fixture.name);
    forced.push("-f".to_owned());
    let result = run(&forced, Some(&fixture.repo), &fixture.home)?;
    assert_finish_receipt_keys(&result[0])?;
    assert_eq!(result[0]["status"], "finished");
    assert_eq!(result[0]["finishCheck"], json!({"bypassed": true}));
    Ok(())
}

#[test]
fn finish_runs_a_successful_configured_check_before_folding(
) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new("check-success")?;
    fs::create_dir_all(fixture.repo.join(".sd"))?;
    fs::write(
        fixture.repo.join(".sd").join("config.json"),
        r#"{"version":1,"sidequest":{"finishCheck":"node -e 0"}}"#,
    )
    .required("config");

    let result = run(
        &args("finish", &fixture.name),
        Some(&fixture.repo),
        &fixture.home,
    )?;

    assert_finish_receipt_keys(&result[0])?;
    assert_eq!(result[0]["status"], "finished");
    assert_eq!(result[0]["finishCheck"], json!({"bypassed": false}));
    Ok(())
}
