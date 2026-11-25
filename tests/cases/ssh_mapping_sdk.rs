use crate::disposable_fixture::{self, DisposableFixture};
use git2::{
    AutotagOption, Config, ConfigLevel, FetchOptions, FetchPrune, Oid, PushOptions,
    RemoteCallbacks, Repository, Signature, Time,
};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::rc::Rc;

#[derive(Clone, Copy, Debug)]
enum Mapping {
    Named,
    Anonymous,
    AnonymousForwarded,
    Snapshot,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Refusal {
    None,
    Lease,
    Update,
}

fn owned_config(repository: &Repository) {
    let config = Config::open(&repository.path().join("config")).expect("owned SDK config");
    repository
        .set_config(&config)
        .expect("bind only owned SDK configuration");
}

fn seed_bare(source: &Path, destination: &Path) -> Repository {
    let mut builder = git2::build::RepoBuilder::new();
    builder.bare(true).remote_create(|repository, name, url| {
        owned_config(repository);
        repository.remote(name, url)
    });
    let repository = builder
        .clone(source.to_str().expect("owned UTF-8 seed"), destination)
        .expect("owned local SDK clone");
    owned_config(&repository);
    repository
}

fn refs(repository: &Repository) -> BTreeMap<String, String> {
    repository
        .references()
        .expect("owned refs")
        .map(|reference| {
            let reference = reference.expect("owned ref");
            (
                reference.name().expect("UTF-8 ref").to_owned(),
                match reference.target() {
                    Some(oid) => oid.to_string(),
                    None => format!(
                        "symbolic:{}",
                        reference
                            .symbolic_target()
                            .expect("symbolic ref metadata")
                            .expect("UTF-8 symbolic fixture ref")
                    ),
                },
            )
        })
        .collect()
}

fn commit(
    repository: &Repository,
    reference: Option<&str>,
    parent: Option<Oid>,
    message: &str,
) -> Oid {
    let base = repository
        .find_commit(
            repository
                .refname_to_id("refs/heads/main")
                .expect("owned main"),
        )
        .expect("owned main commit");
    let tree = base.tree().expect("owned tree");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_200, 0),
    )
    .expect("fixture signature");
    let parent = parent.map(|oid| repository.find_commit(oid).expect("owned parent"));
    let parents = parent.iter().collect::<Vec<_>>();
    repository
        .commit(reference, &signature, &signature, message, &tree, &parents)
        .expect("owned commit")
}

fn snapshot_repository(original: &Repository, target: &Path, push: bool) -> Repository {
    let root = original
        .workdir()
        .expect("owned workdir")
        .parent()
        .expect("owned root");
    let overlay_path = root.join(format!("ssh-map-{}.config", uuid::Uuid::new_v4()));
    fs::File::create_new(&overlay_path).expect("exclusive owned overlay");
    {
        let mut overlay = Config::open(&overlay_path).expect("owned overlay config");
        overlay
            .set_str(
                "remote.origin.url",
                target.to_str().expect("owned UTF-8 target"),
            )
            .expect("overlay only selected URL");
        if push {
            overlay
                .set_str(
                    "remote.origin.pushurl",
                    target.to_str().expect("owned UTF-8 push target"),
                )
                .expect("overlay selected push URL");
        }
    }
    let mut snapshot = original
        .config()
        .expect("owned config")
        .snapshot()
        .expect("snapshot");
    snapshot
        .add_file(&overlay_path, ConfigLevel::App, false)
        .expect("add independent App backend");
    let snapshot = snapshot.snapshot().expect("detach overlay bytes");
    let scoped = Repository::open(original.path()).expect("independent repository handle");
    scoped
        .set_config(&snapshot)
        .expect("scoped snapshot config");
    fs::remove_file(&overlay_path).expect("remove overlay before transport");
    scoped
}

fn measure(mapping: Mapping, push: bool, explicit: bool, refusal: Refusal) -> Value {
    let mut fixture = DisposableFixture::new(true);
    let evidence = {
        let root = fixture.home.parent().expect("owned root");
        let original = Repository::open(&fixture.cwd).expect("owned local repository");
        owned_config(&original);
        let base = original.refname_to_id("refs/heads/main").expect("base");
        let fetch_path = root.join("fetch.git");
        let target_path = root.join("target.git");
        let fetch = seed_bare(&fixture.cwd, &fetch_path);
        let target = seed_bare(&fixture.cwd, &target_path);
        let target_tip = commit(
            &target,
            Some("refs/heads/main"),
            Some(base),
            "mapped fetch tip",
        );
        target
            .reference("refs/heads/release", base, true, "fixture")
            .expect("release");
        let tag_tip = commit(&target, None, None, "tag-only fixture");
        target
            .reference("refs/tags/all-control", tag_tip, true, "fixture")
            .expect("tag");
        let chosen_url = if matches!(mapping, Mapping::Named) {
            &target_path
        } else {
            &fetch_path
        };
        original
            .remote_with_fetch(
                "origin",
                chosen_url.to_str().expect("URL"),
                "+refs/heads/*:refs/remotes/custom/*",
            )
            .expect("named original");
        original
            .remote_add_fetch("origin", "+refs/heads/release:refs/remotes/mirror/release")
            .expect("second original fetch mapping");
        original
            .remote_add_push("origin", "refs/heads/main:refs/heads/topic")
            .expect("default push");
        {
            let mut config = original.config().expect("owned config");
            config
                .set_str("remote.origin.tagOpt", "--tags")
                .expect("all tags");
            config
                .set_bool("remote.origin.prune", true)
                .expect("remote prune");
            config
                .set_bool("fetch.prune", false)
                .expect("different fallback prune");
        }
        original
            .reference("refs/remotes/custom/stale", base, true, "fixture")
            .expect("stale");
        original
            .reference("refs/remotes/custom/main", base, true, "fixture")
            .expect("tracking");
        let local_tip = if push {
            commit(
                &original,
                Some("refs/heads/main"),
                Some(base),
                "mapped publication",
            )
        } else {
            base
        };
        let configuration_before = fs::read(original.path().join("config")).expect("config before");
        let worktree_before = fs::read(fixture.cwd.join("tracked.txt")).expect("worktree before");
        let index_before = fs::read(original.path().join("index")).expect("index before");
        let original_before = refs(&original);
        let fetch_before = refs(&fetch);
        let target_before = refs(&target);
        let original_remote = original.find_remote("origin").expect("original remote");
        let fetch_specs = original_remote
            .fetch_refspecs()
            .expect("fetch specs")
            .iter()
            .map(|spec| {
                spec.expect("fetch spec entry")
                    .expect("UTF-8 fetch spec")
                    .to_owned()
            })
            .collect::<Vec<_>>();
        let push_specs = original_remote
            .push_refspecs()
            .expect("push specs")
            .iter()
            .map(|spec| {
                spec.expect("push spec entry")
                    .expect("UTF-8 push spec")
                    .to_owned()
            })
            .collect::<Vec<_>>();
        let scoped = if matches!(mapping, Mapping::Snapshot) {
            Some(snapshot_repository(&original, &target_path, push))
        } else {
            None
        };
        let owner = scoped.as_ref().unwrap_or(&original);
        let mut remote = if matches!(mapping, Mapping::Anonymous | Mapping::AnonymousForwarded) {
            owner
                .remote_anonymous(target_path.to_str().expect("target URL"))
                .expect("anonymous")
        } else {
            owner.find_remote("origin").expect("named scoped remote")
        };
        let observed = Rc::new(RefCell::new(Vec::<Value>::new()));
        let activity = Rc::clone(&observed);
        let mut callbacks = RemoteCallbacks::new();
        callbacks.push_negotiation(move |updates| {
            for update in updates {
                activity.borrow_mut().push(json!({
                    "phase": "negotiation", "reference": update.dst_refname()?,
                    "old": update.src().to_string(), "new": update.dst().to_string(),
                }));
            }
            if refusal == Refusal::Lease {
                Err(git2::Error::from_str("owned lease refusal"))
            } else {
                Ok(())
            }
        });
        let activity = Rc::clone(&observed);
        callbacks.push_update_reference(move |reference, status| {
            activity
                .borrow_mut()
                .push(json!({"phase": "update", "reference": reference, "status": status}));
            if refusal == Refusal::Update {
                Err(git2::Error::from_str("owned callback refusal"))
            } else {
                Ok(())
            }
        });
        let result = if push {
            let mut options = PushOptions::new();
            options.remote_callbacks(callbacks);
            let selected: &[String] = if explicit || matches!(mapping, Mapping::AnonymousForwarded)
            {
                &push_specs
            } else {
                &[]
            };
            remote.push(selected, Some(&mut options))
        } else {
            let mut options = FetchOptions::new();
            options.remote_callbacks(callbacks);
            if matches!(mapping, Mapping::AnonymousForwarded) {
                options
                    .download_tags(AutotagOption::All)
                    .prune(FetchPrune::On);
            }
            let selected: &[String] = if explicit || matches!(mapping, Mapping::AnonymousForwarded)
            {
                &fetch_specs
            } else {
                &[]
            };
            remote.fetch(selected, Some(&mut options), None)
        };
        let operation = json!({
            "ok": result.is_ok(), "error": result.as_ref().err().map(git2::Error::message),
        });
        let after = refs(&original);
        let target_after = refs(&target);
        let mut expected = original_before.clone();
        let mut expected_target = target_before.clone();
        if refusal != Refusal::Lease {
            if push {
                if refusal != Refusal::Update {
                    expected.insert(
                        "refs/remotes/custom/topic".to_owned(),
                        local_tip.to_string(),
                    );
                }
                expected_target.insert("refs/heads/topic".to_owned(), local_tip.to_string());
            } else {
                expected.remove("refs/remotes/custom/stale");
                expected.insert(
                    "refs/remotes/custom/main".to_owned(),
                    target_tip.to_string(),
                );
                expected.insert("refs/remotes/custom/release".to_owned(), base.to_string());
                expected.insert("refs/remotes/mirror/release".to_owned(), base.to_string());
                expected.insert("refs/tags/all-control".to_owned(), tag_tip.to_string());
                if explicit {
                    expected.insert("refs/heads/topic".to_owned(), target_tip.to_string());
                }
            }
        }
        let mut fetched = Vec::new();
        if !push && matches!(mapping, Mapping::Named | Mapping::Snapshot) {
            original.fetchhead_foreach(|name, url, oid, merge| {
                fetched.push(json!({"name": name, "url": String::from_utf8_lossy(url), "oid": oid.to_string(), "merge": merge}));
                true
            }).expect("fetch head");
        }
        let raw_fetch_head = match fs::read_to_string(original.path().join("FETCH_HEAD")) {
            Ok(contents) => Some(contents),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("SSH_MAPPING_SETUP: FETCH_HEAD: {error}"),
        };
        let configuration_after = fs::read(original.path().join("config")).expect("config after");
        let preserved = configuration_before == configuration_after
            && worktree_before
                == fs::read(fixture.cwd.join("tracked.txt")).expect("worktree after")
            && index_before == fs::read(original.path().join("index")).expect("index after")
            && fetch_before == refs(&fetch);
        let parity = after == expected && target_after == expected_target;
        if matches!(mapping, Mapping::Named | Mapping::Snapshot) {
            assert!(
                preserved,
                "SSH_MAPPING_SETUP: preserved caller state: mapping={mapping:?} push={push} config={} worktree={} index={} fetchBefore={fetch_before:?} fetchAfter={:?} url={:?} pushurl={:?}",
                configuration_before == configuration_after,
                worktree_before == fs::read(fixture.cwd.join("tracked.txt")).expect("diagnostic worktree"),
                index_before == fs::read(original.path().join("index")).expect("diagnostic index"),
                refs(&fetch), remote.url(), remote.pushurl(),
            );
            assert!(parity, "SDK named/snapshot behavior: {mapping:?} push={push} explicit={explicit} refusal={refusal:?} after={after:?} expected={expected:?} target={target_after:?}");
            if refusal != Refusal::None {
                assert_eq!(
                    result.expect_err("owned refusal").message(),
                    if refusal == Refusal::Lease {
                        "owned lease refusal"
                    } else {
                        "owned callback refusal"
                    }
                );
                assert_eq!(observed.borrow()[0]["phase"], "negotiation");
                if refusal == Refusal::Update {
                    assert_eq!(observed.borrow()[1]["phase"], "update");
                }
            } else {
                result.expect("owned mapped transport success");
                if push {
                    assert_eq!(observed.borrow()[0]["phase"], "negotiation");
                    assert_eq!(observed.borrow()[1]["phase"], "update");
                } else {
                    assert!(fetched
                        .iter()
                        .any(|row| row["oid"] == target_tip.to_string()));
                }
            }
        }
        let retry = if refusal == Refusal::Lease {
            let mut options = PushOptions::new();
            remote
                .push::<&str>(&[], Some(&mut options))
                .expect("same mapped handle retry");
            let mut retry_expected = original_before.clone();
            retry_expected.insert(
                "refs/remotes/custom/topic".to_owned(),
                local_tip.to_string(),
            );
            let mut retry_target = target_before.clone();
            retry_target.insert("refs/heads/topic".to_owned(), local_tip.to_string());
            assert_eq!(refs(&original), retry_expected);
            assert_eq!(refs(&target), retry_target);
            assert_eq!(
                fs::read(original.path().join("config")).expect("retry config"),
                configuration_before
            );
            assert_eq!(refs(&fetch), fetch_before);
            Some(json!({"after": retry_expected, "targetAfter": retry_target}))
        } else {
            None
        };
        json!({
            "mapping": format!("{mapping:?}"), "push": push, "explicit": explicit, "refusal": format!("{refusal:?}"),
            "operation": operation, "retry": retry,
            "preserved": preserved, "parity": parity, "before": original_before, "after": after,
            "targetBefore": target_before, "targetAfter": target_after, "fetchHead": fetched,
            "rawFetchHead": raw_fetch_head,
            "fetchSpecs": fetch_specs, "pushSpecs": push_specs, "callbacks": *observed.borrow(),
            "configBefore": disposable_fixture::sha256(&configuration_before),
            "configAfter": disposable_fixture::sha256(&configuration_after),
            "remoteName": remote.name().expect("remote name"),
        })
    };
    let cleanup = fixture.cleanup();
    println!(
        "SSH_MAPPING_EVIDENCE={}",
        json!({"observation": evidence, "cleanup": cleanup})
    );
    assert!(cleanup.is_ok(), "SSH_MAPPING_SETUP: cleanup");
    evidence
}

macro_rules! mapping_sdk_obligation_tests {
    ($(($name:ident, $mapping:expr, $push:expr, $explicit:expr, $refusal:expr)),+ $(,)?) => {
        $(
            #[test]
            fn $name() {
                measure($mapping, $push, $explicit, $refusal);
            }
        )+
    };
}

mapping_sdk_obligation_tests! {
    (mapping_sdk_fetch_implicit_named, Mapping::Named, false, false, Refusal::None),
    (mapping_sdk_fetch_implicit_anonymous, Mapping::Anonymous, false, false, Refusal::None),
    (mapping_sdk_fetch_implicit_anonymous_forwarded, Mapping::AnonymousForwarded, false, false, Refusal::None),
    (mapping_sdk_fetch_implicit_snapshot, Mapping::Snapshot, false, false, Refusal::None),
    (mapping_sdk_fetch_explicit_named, Mapping::Named, false, true, Refusal::None),
    (mapping_sdk_fetch_explicit_anonymous, Mapping::Anonymous, false, true, Refusal::None),
    (mapping_sdk_fetch_explicit_anonymous_forwarded, Mapping::AnonymousForwarded, false, true, Refusal::None),
    (mapping_sdk_fetch_explicit_snapshot, Mapping::Snapshot, false, true, Refusal::None),
    (mapping_sdk_push_implicit_named, Mapping::Named, true, false, Refusal::None),
    (mapping_sdk_push_implicit_anonymous, Mapping::Anonymous, true, false, Refusal::None),
    (mapping_sdk_push_implicit_anonymous_forwarded, Mapping::AnonymousForwarded, true, false, Refusal::None),
    (mapping_sdk_push_implicit_snapshot, Mapping::Snapshot, true, false, Refusal::None),
    (mapping_sdk_push_explicit_named, Mapping::Named, true, true, Refusal::None),
    (mapping_sdk_push_explicit_anonymous, Mapping::Anonymous, true, true, Refusal::None),
    (mapping_sdk_push_explicit_anonymous_forwarded, Mapping::AnonymousForwarded, true, true, Refusal::None),
    (mapping_sdk_push_explicit_snapshot, Mapping::Snapshot, true, true, Refusal::None),
    (mapping_sdk_refusal_lease_named, Mapping::Named, true, false, Refusal::Lease),
    (mapping_sdk_refusal_update_named, Mapping::Named, true, false, Refusal::Update),
    (mapping_sdk_refusal_lease_snapshot, Mapping::Snapshot, true, false, Refusal::Lease),
    (mapping_sdk_refusal_update_snapshot, Mapping::Snapshot, true, false, Refusal::Update),
}

#[test]
fn snapshot_mapping_reports_configuration_boundaries() {
    let mut fixture = DisposableFixture::new(true);
    let evidence = {
        let root = fixture.home.parent().expect("owned root");
        let original = Repository::open(&fixture.cwd).expect("owned repository");
        owned_config(&original);
        original
            .remote("origin", "ssh://source.example.invalid/repository")
            .expect("owned named remote");
        let app_path = root.join("existing-app.config");
        let overlay_path = root.join("boundary-overlay.config");
        fs::File::create_new(&app_path).expect("owned App backend");
        fs::File::create_new(&overlay_path).expect("owned overlay backend");
        {
            let mut app = Config::open(&app_path).expect("owned App config");
            app.set_str("remote.origin.tagOpt", "--tags")
                .expect("owned inherited App value");
        }
        let mut config = original.config().expect("owned source config");
        config
            .add_file(&app_path, ConfigLevel::App, false)
            .expect("existing App config");
        let mut snapshot = config.snapshot().expect("owned snapshot");
        let conflict = snapshot
            .add_file(&overlay_path, ConfigLevel::App, false)
            .expect_err("existing App backend must be retained");
        assert_eq!(
            snapshot
                .get_string("remote.origin.tagOpt")
                .expect("App value"),
            "--tags"
        );
        let app_evidence = json!({
            "boundary": "existing-app-backend",
            "error": conflict.message(),
            "code": format!("{:?}", conflict.code()),
            "retainedTagOpt": snapshot.get_string("remote.origin.tagOpt").expect("retained App value"),
        });

        owned_config(&original);
        let selected = root.join("selected.git");
        let rewritten = root.join("rewritten.git");
        original
            .config()
            .expect("owned source config")
            .set_str(
                &format!(
                    "url.{}.insteadOf",
                    rewritten.to_str().expect("UTF-8 rewritten")
                ),
                selected.to_str().expect("UTF-8 selected"),
            )
            .expect("owned rewrite rule");
        let before = fs::read(original.path().join("config")).expect("source bytes");
        let scoped = snapshot_repository(&original, &selected, false);
        let remote = scoped.find_remote("origin").expect("scoped named remote");
        assert_eq!(
            remote.url().expect("resolved URL"),
            rewritten.to_str().expect("UTF-8 rewritten")
        );
        assert_eq!(
            fs::read(original.path().join("config")).expect("retained source bytes"),
            before
        );
        json!({
            "app": app_evidence,
            "rewrite": {
                "boundary": "mapped-url-rewrite-reapplication",
                "selected": selected,
                "actual": remote.url().expect("actual URL"),
                "preserved": true,
                "transportStarted": false,
            },
        })
    };
    let cleanup = fixture.cleanup();
    println!(
        "SSH_MAPPING_BOUNDARY={}",
        json!({"observation": evidence, "cleanup": cleanup})
    );
    assert!(cleanup.is_ok(), "SSH_MAPPING_SETUP: boundary cleanup");
}
