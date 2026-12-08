use super::*;

#[test]
fn native_https_clone_accepts_authenticated_challenges(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for challenge in [
        None,
        Some("Basic realm=\"GitHub\""),
        Some("Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\""),
    ] {
        for existing_destination in [false, true] {
            let temporary = TempRepository::new();
            let bare_path = temporary.path().join("remote.git");
            let seed_path = temporary.path().join("seed");
            let destination = temporary.path().join("clone");
            let bare = Repository::init_bare(&bare_path)?;
            let seed = init_repository(&seed_path);
            seed.remote("origin", bare_path.to_str().ok_or("clone remote path")?)?;
            let expected = commit_file(&seed, "README.md", "clone\n", "clone");
            push_branch(&seed, "main");
            bare.set_head("refs/heads/main")?;
            if existing_destination {
                std::fs::create_dir(&destination)?;
            }
            let server = HttpsGitServer::with_challenge(&bare_path, challenge)?;
            let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
                HTTPS_TEST_HOST,
                &server.certificate_der,
            );
            let source = server.url.clone();
            let credential_url = source.clone();
            let provider = crate::git_engine::GitCredentialProvider::new(move |url, _, allowed| {
                assert_eq!(url, credential_url);
                assert!(allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT));
                Ok(crate::git_engine::GitCredential::UsernamePassword {
                    username: "soda".to_owned(),
                    password: "fixture".to_owned(),
                })
            });
            let result = crate::git_engine::GitRepository::clone_repository_authenticated(
                &source,
                &destination,
                Some(provider),
            );
            let counts = server.stop_with_counts()?;
            let cloned = result.map_err(|error| {
                format!("authenticated clone failed: {error}; counts: {counts:?}")
            })?;
            assert_eq!(
                cloned.resolve_reference("refs/heads/main")?.target,
                Some(expected)
            );
            assert_eq!(
                std::fs::read_to_string(destination.join("README.md"))?
                    .lines()
                    .collect::<Vec<_>>(),
                ["clone"]
            );
            let repository = Repository::open(&destination)?;
            assert_eq!(repository.head()?.name()?, "refs/heads/main");
            assert_eq!(repository.find_remote("origin")?.url()?, source);
            assert!(counts.upload_advertisement > 0);
            assert!(counts.upload_pack > 0);
            if challenge.is_some() {
                assert!(counts.authenticated_requests > 0);
            }
        }
    }
    Ok(())
}

#[test]
fn native_https_clone_fetches_only_target_branch_and_reports_live_progress(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let seed_path = temporary.path().join("seed");
    let bare = Repository::init_bare(&bare_path)?;
    let seed = init_repository(&seed_path);
    seed.remote("origin", bare_path.to_str().ok_or("clone remote path")?)?;
    let main_commit = commit_file(&seed, "README.md", "main\n", "main");
    push_branch(&seed, "main");
    bare.set_head("refs/heads/main")?;

    // Populate unrelated remote branches and tags to mirror large remotes (e.g. odsp-web
    // with 71,762 refs/heads/* and 292,131 refs/tags/*).
    let signature = Signature::now("Soda Fixture", "fixture@example.invalid")?;
    let main_tree = bare.find_commit(main_commit)?.tree()?;
    for index in 1..=3 {
        let blob = bare.blob(format!("branch-{index}\n").as_bytes())?;
        let mut tree_builder = bare.treebuilder(Some(&main_tree))?;
        tree_builder.insert("branch.txt", blob, 0o100644)?;
        let tree = bare.find_tree(tree_builder.write()?)?;
        let parent = bare.find_commit(main_commit)?;
        let commit_id = bare.commit(
            Some(&format!("refs/heads/feature/other-{index}")),
            &signature,
            &signature,
            &format!("other branch {index}"),
            &tree,
            &[&parent],
        )?;
        bare.reference(
            &format!("refs/tags/v{index}.0"),
            commit_id,
            true,
            "fixture tag",
        )?;
    }

    let server = HttpsGitServer::new(&bare_path)?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let destination = temporary.path().join("clone-default");
    let (result, progress_events) = crate::progress::capture_details("clone", || {
        crate::git_engine::GitRepository::clone_repository_authenticated(
            &server.url,
            &destination,
            None,
        )
    });
    let counts = server.stop_with_counts()?;
    let cloned = result.map_err(|error| format!("multi-branch clone failed: {error}"))?;
    assert_eq!(
        cloned.resolve_reference("refs/heads/main")?.target,
        Some(main_commit)
    );
    assert_eq!(
        counts.upload_pack_wants,
        vec![main_commit.to_string()],
        "default clone must negotiate only the target branch OID, not every advertised branch"
    );
    assert!(
        progress_events
            .iter()
            .any(|line| line.contains("remote: Found objects to send.")),
        "clone must emit remote sideband progress: {progress_events:?}"
    );
    assert!(
        progress_events
            .iter()
            .any(|line| line.starts_with("Receiving objects ") && line.contains("(100%, ")),
        "clone must emit object transfer progress with percentage and byte size: {progress_events:?}"
    );
    assert!(
        progress_events
            .iter()
            .any(|line| line.starts_with("Checking out files ") && line.ends_with(" (100%)")),
        "clone must emit checkout progress with percentage: {progress_events:?}"
    );

    let branch_server = HttpsGitServer::new(&bare_path)?;
    let _branch_certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &branch_server.certificate_der,
    );
    let selected_destination = temporary.path().join("clone-branch");
    let expected_branch_commit = bare
        .find_reference("refs/heads/feature/other-2")?
        .target()
        .ok_or("other-2 commit")?;
    let selected =
        crate::git_engine::GitRepository::clone_repository_authenticated_on_branch_for_test(
            &branch_server.url,
            &selected_destination,
            None,
            Some("feature/other-2"),
        )?;
    let branch_counts = branch_server.stop_with_counts()?;
    assert_eq!(
        selected
            .resolve_reference("refs/heads/feature/other-2")?
            .target,
        Some(expected_branch_commit)
    );
    assert_eq!(
        branch_counts.upload_pack_wants,
        vec![expected_branch_commit.to_string()],
        "-b clone must negotiate only the requested branch OID"
    );
    Ok(())
}

/// Verifies default clone fetches the advertised default branch when colliding HEAD refs exist.
#[test]
fn native_https_clone_fetches_default_branch_when_remote_has_colliding_head_refs(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for (case_label, colliding_ref) in [
        ("heads-head", "refs/heads/HEAD"),
        ("tags-head", "refs/tags/HEAD"),
        ("refs-head", "refs/HEAD"),
    ] {
        let temporary = TempRepository::new();
        let bare_path = temporary.path().join("remote.git");
        let seed_path = temporary.path().join("seed");
        let bare = Repository::init_bare(&bare_path)?;
        let seed = init_repository(&seed_path);
        seed.remote("origin", bare_path.to_str().ok_or("clone remote path")?)?;
        let colliding_commit = commit_file(&seed, "README.md", "colliding-head\n", "colliding");
        let main_commit = commit_file(&seed, "README.md", "default-main\n", "default-main");
        push_branch(&seed, "main");
        bare.reference(
            colliding_ref,
            colliding_commit,
            true,
            "seed colliding HEAD ref",
        )?;
        bare.set_head("refs/heads/main")?;

        let server = HttpsGitServer::new(&bare_path)?;
        let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
            HTTPS_TEST_HOST,
            &server.certificate_der,
        );
        let destination = temporary.path().join(format!("clone-{case_label}"));
        let result = crate::git_engine::GitRepository::clone_repository_authenticated(
            &server.url,
            &destination,
            None,
        );
        let counts = server.stop_with_counts()?;
        let cloned = result.map_err(|error| {
            format!("case {case_label} clone failed: {error}; counts: {counts:?}")
        })?;

        assert_eq!(
            counts.upload_advertisement, 1,
            "case {case_label}: default clone should reuse one info/refs advertisement"
        );
        assert_eq!(
            counts.upload_pack_wants,
            vec![main_commit.to_string()],
            "case {case_label}: default clone must negotiate the default branch tip, not {colliding_ref}"
        );
        assert_eq!(
            cloned.resolve_reference("refs/heads/main")?.target,
            Some(main_commit),
            "case {case_label}: refs/heads/main must point to main tip"
        );
        assert_eq!(
            cloned.resolve_reference("refs/remotes/origin/main")?.target,
            Some(main_commit),
            "case {case_label}: refs/remotes/origin/main must point to main tip"
        );
        let raw_cloned = Repository::open(&destination)?;
        assert_eq!(
            raw_cloned
                .find_reference("refs/remotes/origin/HEAD")?
                .symbolic_target()?,
            Some("refs/remotes/origin/main"),
            "case {case_label}: refs/remotes/origin/HEAD must point to origin/main"
        );
        assert_eq!(
            std::fs::read_to_string(destination.join("README.md"))?.replace("\r\n", "\n"),
            "default-main\n",
            "case {case_label}: worktree must check out the default main tip"
        );
    }
    Ok(())
}

#[test]
fn native_https_clone_fetches_detached_head_with_colliding_head_refs(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for (case_label, with_annotated_tag) in [("annotated-tag", true), ("anonymous-head", false)] {
        let temporary = TempRepository::new();
        let bare_path = temporary.path().join("remote.git");
        let seed_path = temporary.path().join("seed");
        let bare = Repository::init_bare(&bare_path)?;
        let seed = init_repository(&seed_path);
        seed.remote("origin", bare_path.to_str().ok_or("clone remote path")?)?;
        let colliding_commit = commit_file(&seed, "README.md", "colliding-head\n", "colliding");
        let detached_commit = commit_file(&seed, "README.md", "detached-head\n", "detached");
        push_branch(&seed, "main");
        bare.reference(
            "refs/heads/HEAD",
            colliding_commit,
            true,
            "seed colliding HEAD ref",
        )?;
        bare.set_head_detached(detached_commit)?;
        bare.find_reference("refs/heads/main")?.delete()?;
        let mut expected_want = detached_commit;
        if with_annotated_tag {
            let signature = git2::Signature::now("Test User", "test@example.com")?;
            let target = bare.find_object(detached_commit, Some(git2::ObjectType::Commit))?;
            expected_want = bare.tag("release", &target, &signature, "release tag", false)?;
        }

        let server = HttpsGitServer::new(&bare_path)?;
        let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
            HTTPS_TEST_HOST,
            &server.certificate_der,
        );
        let destination = temporary.path().join(format!("clone-{case_label}"));
        let result = crate::git_engine::GitRepository::clone_repository_authenticated(
            &server.url,
            &destination,
            None,
        );
        let counts = server.stop_with_counts()?;
        let cloned = result.map_err(|error| {
            format!("case {case_label} clone failed: {error}; counts: {counts:?}")
        })?;

        if with_annotated_tag {
            assert_eq!(
                counts.upload_advertisement, 1,
                "case {case_label}: peeled-tag match should reuse one info/refs advertisement"
            );
        }
        assert_eq!(
            counts.upload_pack_wants,
            vec![expected_want.to_string()],
            "case {case_label}: clone must fetch the detached HEAD target, not refs/heads/HEAD"
        );
        let raw_cloned = Repository::open(&destination)?;
        assert_eq!(
            raw_cloned.head()?.target(),
            Some(detached_commit),
            "case {case_label}: cloned HEAD must point to detached commit"
        );
        assert!(
            raw_cloned.head_detached()?,
            "case {case_label}: cloned HEAD must remain detached"
        );
        drop(cloned);
        assert_eq!(
            std::fs::read_to_string(destination.join("README.md"))?.replace("\r\n", "\n"),
            "detached-head\n",
            "case {case_label}: worktree must check out the detached HEAD commit"
        );
    }

    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote-rotated.git");
    let seed_path = temporary.path().join("seed-rotated");
    let bare = Repository::init_bare(&bare_path)?;
    let seed = init_repository(&seed_path);
    seed.remote("origin", bare_path.to_str().ok_or("clone remote path")?)?;
    let colliding_commit = commit_file(&seed, "README.md", "colliding-head\n", "colliding");
    let stale_detached_commit = commit_file(&seed, "README.md", "stale-head\n", "stale-detached");
    push_branch(&seed, "main");
    let signature = git2::Signature::now("Test User", "test@example.com")?;
    let blob_id = bare.blob(b"rotated-head\n")?;
    let mut tree_builder = bare.treebuilder(None)?;
    tree_builder.insert("README.md", blob_id, 0o100644)?;
    let tree_id = tree_builder.write()?;
    let tree = bare.find_tree(tree_id)?;
    let rotated_detached_commit =
        bare.commit(None, &signature, &signature, "rotated-detached", &tree, &[])?;
    bare.reference(
        "refs/heads/HEAD",
        colliding_commit,
        true,
        "seed colliding HEAD ref",
    )?;
    bare.set_head_detached(stale_detached_commit)?;
    bare.find_reference("refs/heads/main")?.delete()?;

    let server = HttpsGitServer::with_auth_behavior(
        &bare_path,
        None,
        HttpsAuthBehavior::RotateDetachedHeadOnSecondAdvertisement(rotated_detached_commit),
    )?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let destination = temporary.path().join("clone-anonymous-head-rotated");
    let result = crate::git_engine::GitRepository::clone_repository_authenticated(
        &server.url,
        &destination,
        None,
    );
    let counts = server.stop_with_counts()?;
    let cloned = result.map_err(|error| {
        format!("case anonymous-head-rotated clone failed: {error}; counts: {counts:?}")
    })?;
    assert_eq!(
        counts.upload_pack_wants,
        vec![rotated_detached_commit.to_string()],
        "rotated detached fallback must fetch the second advertisement's HEAD"
    );
    let raw_cloned = Repository::open(&destination)?;
    assert_eq!(
        raw_cloned.head()?.target(),
        Some(rotated_detached_commit),
        "rotated detached fallback must check out the fetched second advertisement HEAD"
    );
    assert!(
        raw_cloned.head_detached()?,
        "rotated detached fallback must remain detached"
    );
    drop(cloned);
    assert_eq!(
        std::fs::read_to_string(destination.join("README.md"))?.replace("\r\n", "\n"),
        "rotated-head\n",
        "rotated detached fallback must check out rotated commit content"
    );
    Ok(())
}

#[test]
fn native_https_clone_supports_shallow_depth(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let bare = Repository::init_bare(&bare_path)?;
    let seed_path = temporary.path().join("seed");
    let seed = Repository::init(&seed_path)?;
    let commit_1 = commit_file(&seed, "README.md", "commit 1\n", "commit 1");
    let commit_2 = commit_file(&seed, "README.md", "commit 2\n", "commit 2");
    let commit_3 = commit_file(&seed, "README.md", "commit 3\n", "commit 3");
    seed.remote("origin", bare_path.to_string_lossy().as_ref())?
        .push(&["refs/heads/master:refs/heads/main"], None)?;
    bare.set_head("refs/heads/main")?;

    // Create a second branch with its own tip to verify -b + -d together.
    let branch_base = bare.find_commit(commit_3)?;
    let mut tree_builder = bare.treebuilder(Some(&branch_base.tree()?))?;
    let branch_blob = bare.blob(b"branch tip\n")?;
    tree_builder.insert("BRANCH.txt", branch_blob, 0o100644)?;
    let branch_tree = bare.find_tree(tree_builder.write()?)?;
    let signature = Signature::now("Test", "test@example.com")?;
    let branch_tip = bare.commit(
        Some("refs/heads/feature/shallow"),
        &signature,
        &signature,
        "branch tip",
        &branch_tree,
        &[&branch_base],
    )?;

    let server = HttpsGitServer::new(&bare_path)?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let depth_one_dest = temporary.path().join("clone-depth-1");
    let depth_one_out = crate::render_at(
        temporary.path(),
        [
            "clone",
            "-d",
            "1",
            server.url.as_str(),
            depth_one_dest.to_string_lossy().as_ref(),
        ],
    );
    let counts = server.stop_with_counts()?;
    assert_eq!(depth_one_out.exit_code, 0, "{}", depth_one_out.stdout);
    assert!(
        counts.upload_pack_depths.contains(&1),
        "clone -d 1 must negotiate deepen 1: {:?}",
        counts.upload_pack_depths
    );
    let depth_one_repo = Repository::open(&depth_one_dest)?;
    assert!(depth_one_repo.is_shallow(), "clone -d 1 must be shallow");
    assert_eq!(depth_one_repo.head()?.target(), Some(commit_3));
    assert!(depth_one_repo.find_commit(commit_3).is_ok());
    assert!(depth_one_repo.find_commit(commit_2).is_err());
    assert!(depth_one_repo.find_commit(commit_1).is_err());
    assert_eq!(
        fs::read_to_string(depth_one_dest.join("README.md"))?.replace("\r\n", "\n"),
        "commit 3\n"
    );
    let shallow_file = fs::read_to_string(depth_one_dest.join(".git").join("shallow"))?;
    assert!(
        shallow_file.contains(&commit_3.to_string()),
        ".git/shallow must record boundary commit {commit_3}: {shallow_file}"
    );

    // Verify -d 2 fetches 2 commits and truncates before commit 1.
    let server_two = HttpsGitServer::new(&bare_path)?;
    let _certificate_pin_two = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server_two.certificate_der,
    );
    let depth_two_dest = temporary.path().join("clone-depth-2");
    let depth_two_out = crate::render_at(
        temporary.path(),
        [
            "clone",
            "-d",
            "2",
            server_two.url.as_str(),
            depth_two_dest.to_string_lossy().as_ref(),
        ],
    );
    let counts_two = server_two.stop_with_counts()?;
    assert_eq!(depth_two_out.exit_code, 0, "{}", depth_two_out.stdout);
    assert!(counts_two.upload_pack_depths.contains(&2));
    let depth_two_repo = Repository::open(&depth_two_dest)?;
    assert!(depth_two_repo.is_shallow(), "clone -d 2 must be shallow");
    assert!(depth_two_repo.find_commit(commit_3).is_ok());
    assert!(depth_two_repo.find_commit(commit_2).is_ok());
    assert!(depth_two_repo.find_commit(commit_1).is_err());

    // Verify combining -b <branch> and -d 1 works together.
    let server_branch = HttpsGitServer::new(&bare_path)?;
    let _certificate_pin_branch = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server_branch.certificate_der,
    );
    let branch_dest = temporary.path().join("clone-branch-depth-1");
    let branch_out = crate::render_at(
        temporary.path(),
        [
            "clone",
            "-b",
            "feature/shallow",
            "-d",
            "1",
            server_branch.url.as_str(),
            branch_dest.to_string_lossy().as_ref(),
        ],
    );
    let counts_branch = server_branch.stop_with_counts()?;
    assert_eq!(branch_out.exit_code, 0, "{}", branch_out.stdout);
    assert!(counts_branch.upload_pack_depths.contains(&1));
    let branch_repo = Repository::open(&branch_dest)?;
    assert!(branch_repo.is_shallow());
    assert_eq!(branch_repo.head()?.target(), Some(branch_tip));
    assert!(branch_repo.find_commit(branch_tip).is_ok());
    assert!(branch_repo.find_commit(commit_3).is_err());
    assert_eq!(
        fs::read_to_string(branch_dest.join("BRANCH.txt"))?.replace("\r\n", "\n"),
        "branch tip\n"
    );
    Ok(())
}

#[test]
fn native_https_transport_trace_is_off_by_default_and_writes_no_files(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let home = temporary.path().join("home");
    fs::create_dir_all(&home)?;
    let bare_path = temporary.path().join("remote.git");
    let bare = Repository::init_bare(&bare_path)?;
    let seed_path = temporary.path().join("seed");
    let seed = Repository::init(&seed_path)?;
    commit_file(&seed, "README.md", "base\n", "seed");
    seed.remote("origin", bare_path.to_string_lossy().as_ref())?
        .push(&["refs/heads/master:refs/heads/main"], None)?;
    bare.set_head("refs/heads/main")?;

    let server = HttpsGitServer::new(&bare_path)?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let _home_guard = crate::config::TestHomeDirGuard::new(home.clone());

    let resolved = crate::config::ConfigResolver::new(home.clone(), None, BTreeMap::new())
        .resolve(crate::config::ConfigKey::RemoteTraceEnabled)?;
    assert_eq!(
        resolved.as_ref().map(|entry| entry.value.as_str()),
        Some("false")
    );

    let clone_path = temporary.path().join("clone");
    let cloned = crate::git_engine::GitRepository::clone_repository_authenticated(
        &server.url,
        &clone_path,
        None,
    )?;
    cloned.fetch_remote_authenticated(
        "origin",
        &["+refs/heads/main:refs/remotes/origin/main"],
        None,
    )?;
    let _counts = server.stop_with_counts()?;
    assert!(
        !home.join(".sd").join("traces").exists(),
        "default config must not create transport trace files"
    );
    Ok(())
}

#[test]
fn native_https_transport_trace_records_redacted_ndjson_for_clone_fetch_and_push(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let home = temporary.path().join("home");
    let trace_file = temporary.path().join("traces").join("transport.ndjson");
    fs::create_dir_all(home.join(".sd"))?;
    fs::write(
        home.join(".sd").join("config.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "version": 1,
            "remote": {
                "trace": {
                    "enabled": "true",
                    "path": trace_file.to_string_lossy()
                }
            }
        }))?,
    )?;

    let bare_path = temporary.path().join("remote.git");
    let bare = Repository::init_bare(&bare_path)?;
    let seed_path = temporary.path().join("seed");
    let seed = Repository::init(&seed_path)?;
    commit_file(&seed, "README.md", "base\n", "seed");
    seed.remote("origin", bare_path.to_string_lossy().as_ref())?
        .push(&["refs/heads/master:refs/heads/main"], None)?;
    bare.set_head("refs/heads/main")?;

    let server = HttpsGitServer::with_challenge(&bare_path, Some("Basic realm=\"soda\""))?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let _home_guard = crate::config::TestHomeDirGuard::new(home);

    let url_with_secret = server.url.replacen("https://", "https://soda:fixture@", 1);
    let expected_redacted_url = server.url.replacen("https://", "https://***@", 1);
    let provider = || {
        crate::git_engine::GitCredentialProvider::new(|_, _, _| {
            Ok(crate::git_engine::GitCredential::UsernamePassword {
                username: "soda".to_owned(),
                password: "fixture".to_owned(),
            })
        })
    };

    let secret_clone_path = temporary.path().join("clone-with-secret-url");
    let _secret_cloned = crate::git_engine::GitRepository::clone_repository_authenticated(
        &url_with_secret,
        &secret_clone_path,
        Some(provider()),
    )?;

    let clone_path = temporary.path().join("clone");
    let cloned = crate::git_engine::GitRepository::clone_repository_authenticated(
        &server.url,
        &clone_path,
        Some(provider()),
    )?;
    cloned.fetch_remote_authenticated(
        "origin",
        &["+refs/heads/main:refs/remotes/origin/main"],
        Some(provider()),
    )?;
    let raw_cloned = Repository::open(&clone_path)?;
    commit_file(&raw_cloned, "README.md", "updated\n", "local change");
    cloned.push_remote_authenticated(
        "origin",
        &["refs/heads/main:refs/heads/main"],
        Some(provider()),
    )?;
    let _counts = server.stop_with_counts()?;

    let raw_trace = fs::read_to_string(&trace_file)?;
    let records: Vec<serde_json::Value> = raw_trace
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    assert!(
        !records.is_empty(),
        "enabled transport trace must write NDJSON records"
    );
    for record in &records {
        assert!(record.get("tsMs").and_then(|v| v.as_u64()).is_some());
        assert!(record.get("elapsedMs").and_then(|v| v.as_u64()).is_some());
        assert!(record.get("pid").and_then(|v| v.as_u64()).is_some());
        assert!(record.get("opId").and_then(|v| v.as_str()).is_some());
        assert!(record.get("event").and_then(|v| v.as_str()).is_some());
    }

    for operation in ["clone", "fetch", "push"] {
        assert!(
            records.iter().any(|record| {
                record.get("event").and_then(|v| v.as_str()) == Some("operation_start")
                    && record.get("operation").and_then(|v| v.as_str()) == Some(operation)
            }),
            "trace must contain operation_start for {operation}, got: {records:?}"
        );
        assert!(
            records.iter().any(|record| {
                record.get("event").and_then(|v| v.as_str()) == Some("operation_end")
                    && record.get("operation").and_then(|v| v.as_str()) == Some(operation)
                    && record.get("status").and_then(|v| v.as_str()) == Some("ok")
            }),
            "trace must contain ok operation_end for {operation}, got: {records:?}"
        );
    }
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("operation_start")
            && record.get("operation").and_then(|v| v.as_str()) == Some("clone")
            && record.get("url").and_then(|v| v.as_str()) == Some(expected_redacted_url.as_str())
    }));
    assert!(records
        .iter()
        .any(|record| record.get("event").and_then(|v| v.as_str()) == Some("sideband")));
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("transfer_progress")
    }));
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("refs_advertised")
            && record
                .get("totalRefs")
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
                >= 1
            && record.get("headRefs").and_then(|v| v.as_u64()).unwrap_or(0) >= 1
            && record.get("tagRefs").and_then(|v| v.as_u64()).is_some()
    }));
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("checkout_progress")
    }));
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("credentials_callback")
            && record.get("outcome").and_then(|v| v.as_str()) == Some("provided")
    }));
    assert!(records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("push_update_reference")
            && record.get("status").and_then(|v| v.as_str()) == Some("ok")
    }));

    // Verify production HTTPS certificate_check passthrough tracing (no test pin):
    // an untrusted self-signed certificate is still rejected while recording
    // certificate_check(outcome="passthrough") and operation_end(status="error").
    drop(_certificate_pin);
    let untrusted_server = HttpsGitServer::new(&bare_path)?;
    let untrusted_result = crate::git_engine::GitRepository::clone_repository_authenticated(
        &untrusted_server.url,
        temporary.path().join("clone-untrusted"),
        None,
    );
    let _untrusted_counts = untrusted_server.stop_with_counts()?;
    assert!(
        untrusted_result.is_err(),
        "passthrough certificate_check tracing must preserve TLS rejection"
    );
    let updated_trace = fs::read_to_string(&trace_file)?;
    let updated_records: Vec<serde_json::Value> = updated_trace
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    assert!(updated_records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("certificate_check")
            && record.get("host").and_then(|v| v.as_str()) == Some(HTTPS_TEST_HOST)
            && record.get("outcome").and_then(|v| v.as_str()) == Some("passthrough")
    }));
    assert!(updated_records.iter().any(|record| {
        record.get("event").and_then(|v| v.as_str()) == Some("operation_end")
            && record.get("operation").and_then(|v| v.as_str()) == Some("clone")
            && record.get("status").and_then(|v| v.as_str()) == Some("error")
    }));
    Ok(())
}

#[test]
#[cfg(windows)]
fn native_https_clone_reports_compatibility_refusals(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for (behavior, expected_error) in [
        (
            HttpsAuthBehavior::Reject,
            "remote rejected HTTPS Basic credentials for user 'soda'",
        ),
        (HttpsAuthBehavior::Redirect, "redirect"),
    ] {
        let temporary = TempRepository::new();
        let bare_path = temporary.path().join("remote.git");
        let _bare = Repository::init_bare(&bare_path)?;
        let server = HttpsGitServer::with_auth_behavior(
            &bare_path,
            Some("Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\""),
            behavior,
        )?;
        let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
            HTTPS_TEST_HOST,
            &server.certificate_der,
        );
        let provider = crate::git_engine::GitCredentialProvider::new(|_, _, _| {
            Ok(crate::git_engine::GitCredential::UsernamePassword {
                username: "soda".to_owned(),
                password: "fixture".to_owned(),
            })
        });
        let result = crate::git_engine::GitRepository::clone_repository_authenticated(
            &server.url,
            temporary.path().join("clone"),
            Some(provider),
        );
        let counts = server.stop_with_counts()?;
        let error = result
            .err()
            .ok_or("clone must report the authentication refusal")?;
        assert!(
            error.to_string().contains(expected_error),
            "expected {expected_error}: {error}; counts: {counts:?}"
        );
        assert_eq!(counts.authenticated_requests, 1);
    }
    Ok(())
}

#[test]
fn native_https_fetch_accepts_github_enterprise_auth_challenge(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    authenticated_https_transfer(
        false,
        "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
    )
}

#[test]
fn native_https_push_accepts_github_enterprise_auth_challenge(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    authenticated_https_transfer(
        true,
        "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
    )
}

#[test]
fn native_https_fetch_accepts_basic_auth_challenge(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    authenticated_https_transfer(false, "Basic realm=\"GitHub\"")
}

#[test]
fn native_https_push_accepts_basic_auth_challenge(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    authenticated_https_transfer(true, "Basic realm=\"GitHub\"")
}

#[test]
fn native_https_push_reports_receive_rejection(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for challenge in [
        "Basic realm=\"GitHub\"",
        "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
    ] {
        authenticated_https_transfer_case(
            true,
            challenge,
            HttpsAuthBehavior::RejectUpdate,
            true,
            true,
            Some("rejected: owned receive refusal"),
        )?;
    }
    Ok(())
}

fn authenticated_https_transfer(
    push: bool,
    challenge: &'static str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    authenticated_https_transfer_case(push, challenge, HttpsAuthBehavior::Accept, true, true, None)
}

#[test]
#[cfg(windows)]
fn native_https_reports_rejected_compatibility_credentials(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for push in [false, true] {
        authenticated_https_transfer_case(
            push,
            "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
            HttpsAuthBehavior::Reject,
            true,
            true,
            Some("remote rejected HTTPS Basic credentials for user 'soda'"),
        )?;
    }
    Ok(())
}

#[test]
fn native_https_reports_credential_provider_failure(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for push in [false, true] {
        authenticated_https_transfer_case(
            push,
            "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
            HttpsAuthBehavior::Accept,
            false,
            true,
            Some("credential provider rejected the request"),
        )?;
    }
    Ok(())
}

#[test]
#[cfg(windows)]
fn native_https_refuses_authenticated_compatibility_redirects(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for push in [false, true] {
        authenticated_https_transfer_case(
            push,
            "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
            HttpsAuthBehavior::Redirect,
            true,
            true,
            Some("redirect"),
        )?;
    }
    Ok(())
}

#[test]
fn native_https_reports_certificate_rejection(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let expected_error = if cfg!(windows) {
        "user cancelled certificate check"
    } else {
        "test HTTPS certificate pin mismatch"
    };
    for push in [false, true] {
        authenticated_https_transfer_case(
            push,
            "Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
            HttpsAuthBehavior::Accept,
            true,
            false,
            Some(expected_error),
        )?;
    }
    Ok(())
}

fn authenticated_https_transfer_case(
    push: bool,
    challenge: &'static str,
    auth_behavior: HttpsAuthBehavior,
    supply_credentials: bool,
    valid_certificate: bool,
    expected_error: Option<&str>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let seed_path = temporary.path().join("seed");
    let client_path = temporary.path().join("client");
    let bare = Repository::init_bare(&bare_path)?;
    let seed = init_repository(&seed_path);
    seed.remote("origin", bare_path.to_str().ok_or("auth remote path")?)?;
    let base = commit_file(&seed, "README.md", "base\n", "base");
    push_branch(&seed, "main");
    bare.set_head("refs/heads/main")?;
    let client = Repository::clone(
        bare_path.to_str().ok_or("auth clone source path")?,
        &client_path,
    )?;
    let expected = if push {
        commit_file(&client, "local.txt", "local\n", "local ahead")
    } else {
        let incoming = commit_file(&seed, "remote.txt", "remote\n", "remote ahead");
        push_branch(&seed, "main");
        incoming
    };
    assert_ne!(base, expected);
    let server = HttpsGitServer::with_auth_behavior(&bare_path, Some(challenge), auth_behavior)?;
    if push {
        client.remote_set_pushurl("origin", Some(&server.url))?;
    } else {
        client.remote_set_url("origin", &server.url)?;
    }
    client.config()?.set_bool("http.sslVerify", true)?;
    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        if valid_certificate {
            &server.certificate_der
        } else {
            b"rejected test certificate"
        },
    );
    let repository = crate::git_engine::GitRepository::discover(&client_path)?;
    let credential_url = server.url.clone();
    let provider = crate::git_engine::GitCredentialProvider::new(move |url, _, allowed| {
        assert_eq!(url, credential_url);
        if supply_credentials && allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT) {
            Ok(crate::git_engine::GitCredential::UsernamePassword {
                username: "soda".to_owned(),
                password: "fixture".to_owned(),
            })
        } else {
            Err(crate::git_engine::GitAuthenticationError::Provider)
        }
    });
    let result = if push {
        repository.push_remote_authenticated(
            "origin",
            &["refs/heads/main:refs/heads/main"],
            Some(provider),
        )
    } else {
        repository
            .fetch_remote_authenticated(
                "origin",
                &["+refs/heads/main:refs/remotes/origin/main"],
                Some(provider),
            )
            .map(|_| ())
    };
    let counts = server.stop_with_counts()?;
    if let Some(expected_error) = expected_error {
        let error = result
            .err()
            .ok_or("authenticated HTTPS failure was required")?;
        assert!(
            error.to_string().contains(expected_error),
            "expected {expected_error}: {error}; counts: {counts:?}"
        );
        if valid_certificate && supply_credentials {
            if matches!(auth_behavior, HttpsAuthBehavior::RejectUpdate) {
                assert!(counts.authenticated_requests > 0);
                assert_eq!(counts.receive_pack, 1);
            } else {
                assert_eq!(counts.authenticated_requests, 1);
            }
        }
        let unchanged = if push {
            bare.find_reference("refs/heads/main")?.target()
        } else {
            client.find_reference("refs/remotes/origin/main")?.target()
        };
        assert_eq!(unchanged, Some(base));
        return Ok(());
    }
    assert!(
        result.is_ok(),
        "authenticated HTTPS transfer must succeed: {result:?}; counts: {counts:?}"
    );
    assert!(counts.authenticated_requests > 0);
    let target = if push {
        bare.find_reference("refs/heads/main")?.target()
    } else {
        client.find_reference("refs/remotes/origin/main")?.target()
    };
    assert_eq!(target, Some(expected));
    Ok(())
}

#[test]
fn native_sync_uses_https_transport_end_to_end(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let seed_path = temporary.path().join("seed");
    let client_path = temporary.path().join("client");
    let bare = Repository::init_bare(&bare_path).classified("initialize HTTPS bare remote");
    let seed = init_repository(&seed_path);
    seed.remote(
        "origin",
        bare_path.to_str().classified("HTTPS seed remote path"),
    )
    .classified("configure HTTPS seed origin");
    commit_file(&seed, "README.md", "base\n", "base");
    push_branch(&seed, "main");
    bare.set_head("refs/heads/main")
        .classified("set HTTPS bare HEAD");

    Repository::clone(
        bare_path.to_str().classified("HTTPS clone source path"),
        &client_path,
    )
    .classified("clone HTTPS test client");
    let client = Repository::open(&client_path).classified("open HTTPS test client");
    let remote_commit = commit_file(&seed, "remote.txt", "remote\n", "remote ahead");
    push_branch(&seed, "main");
    let server = HttpsGitServer::new(&bare_path)?;
    client
        .remote_set_url("origin", &server.url)
        .classified("set HTTPS client origin");
    let mut client_config = client.config().classified("open HTTPS client config");
    client_config
        .set_bool("http.sslVerify", true)
        .classified("enable TLS verification in test repository");
    client_config
        .set_str("user.name", "Soda Phase 12")
        .classified("set HTTPS client merge user name");
    client_config
        .set_str("user.email", "phase12@example.test")
        .classified("set HTTPS client merge user email");
    crate::workspace_init::initialize(&client_path, "https-sync-test")
        .classified("initialize HTTPS sync workspace");
    commit_file(&client, "local.txt", "local\n", "local ahead");

    let _certificate_pin = crate::git_engine::TestHttpsCertificatePinGuard::new(
        HTTPS_TEST_HOST,
        &server.certificate_der,
    );
    let result = match super::run("sync", &[], &client_path) {
        Ok(result) => result,
        Err(error) => {
            let counts = match server.stop_with_counts() {
                Ok(counts) => counts,
                Err(stop_error) => {
                    panic!("HTTPS sync: {error}; stopping fixture failed: {stop_error}")
                }
            };
            panic!("HTTPS sync: {error}; fixture request counts: {counts:?}");
        }
    };
    assert_eq!(status(&result), "synced");
    assert_eq!(
        result[0]
            .get("pullStatus")
            .and_then(Value::as_str)
            .classified("HTTPS pull status"),
        "merged"
    );
    assert_eq!(
        result[0]
            .get("pushStatus")
            .and_then(Value::as_str)
            .classified("HTTPS push status"),
        "published"
    );
    assert_eq!(result[0]["pulled"], 1);
    assert_eq!(result[0]["pushed"], 2);
    assert_eq!(
        bare.find_reference("refs/heads/main")
            .classified("read HTTPS remote main")
            .target()
            .classified("HTTPS remote main target"),
        client
            .head()
            .classified("read HTTPS client HEAD")
            .target()
            .classified("HTTPS client HEAD target")
    );
    assert_eq!(
        client
            .find_commit(remote_commit)
            .classified("read fetched HTTPS remote-only commit")
            .id(),
        remote_commit
    );
    server.assert_sync_published();
    server.stop()?;
    Ok(())
}

#[test]
fn remote_command_parsers_reject_missing_values() {
    assert!(parse_pull(&["-r".to_owned()]).is_err());
    assert!(parse_push(&["-t".to_owned()]).is_err());
    assert!(parse_sync(&["file.txt".to_owned()]).is_err());
}

#[test]
fn pull_preview_preserves_preview_for_changed_and_missing_upstream() {
    let temporary = TempRepository::new();
    let origin_path = temporary.path().join("origin.git");
    let missing_path = temporary.path().join("missing.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let origin = Repository::init_bare(&origin_path).classified("initialize origin bare remote");
    let client = init_repository(&client_path);
    client
        .remote(
            "origin",
            origin_path.to_str().classified("origin remote path"),
        )
        .classified("configure client origin");
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    origin
        .set_head("refs/heads/main")
        .classified("set origin default branch");
    crate::workspace_init::initialize(&client_path, "pull-preview-test")
        .classified("initialize soda workspace");

    let equal_tip = super::run("pull", &["-n".to_owned()], &client_path)
        .classified("preview equal upstream tip");
    assert_eq!(status(&equal_tip), "up-to-date");

    Repository::clone(
        origin_path.to_str().classified("origin clone path"),
        &other_path,
    )
    .classified("clone second test client");
    let other = Repository::open(&other_path).classified("open second test client");
    commit_file(&other, "remote.txt", "remote\n", "remote ahead");
    push_branch(&other, "main");

    let before_preview_head = Repository::open(&client_path)
        .classified("open client before changed preview")
        .head()
        .classified("read client HEAD before changed preview")
        .target();
    let changed = super::run("pull", &["-n".to_owned()], &client_path)
        .classified("preview changed upstream tip");
    assert_eq!(status(&changed), "preview");
    assert_eq!(
        Repository::open(&client_path)
            .classified("open client after changed preview")
            .head()
            .classified("read client HEAD after changed preview")
            .target(),
        before_preview_head,
        "fast-forward preview must not change local HEAD"
    );

    Repository::init_bare(&missing_path).classified("initialize missing bare remote");
    client
        .remote(
            "missing",
            missing_path.to_str().classified("missing remote path"),
        )
        .classified("configure missing remote");
    let missing = super::run(
        "pull",
        &["-n".to_owned(), "-r".to_owned(), "missing".to_owned()],
        &client_path,
    )
    .classified("preview missing upstream branch");
    assert_eq!(status(&missing), "preview");
}

#[test]
fn unbound_named_stream_pull_honors_explicit_remote() {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path).classified("initialize bare remote");
    let client = init_repository(&client_path);
    client
        .remote("backup", bare_path.to_str().classified("bare remote path"))
        .classified("configure client backup");
    commit_file(&client, "README.md", "base\n", "base");
    {
        let mut backup = client
            .find_remote("backup")
            .classified("find backup remote");
        backup
            .push(&["refs/heads/main:refs/heads/main"], None)
            .classified("push initial default branch");
    }
    bare.set_head("refs/heads/main")
        .classified("set bare default branch");

    crate::workspace_init::initialize(&client_path, "test").classified("initialize soda workspace");
    crate::stream::run(&["create".to_owned(), "feature".to_owned()], &client_path)
        .classified("create unbound named stream");
    Repository::clone(
        bare_path.to_str().classified("bare remote path"),
        &other_path,
    )
    .classified("clone second test client");
    let other = Repository::open(&other_path).classified("open second test client");
    commit_file(&other, "remote.txt", "remote\n", "advance default");
    push_branch(&other, "main");
    let remote_tip = bare
        .find_reference("refs/heads/main")
        .classified("read advanced default branch")
        .target()
        .classified("advanced default branch tip");

    let _pull = super::run(
        "pull",
        &["-r".to_owned(), "backup".to_owned()],
        &client_path,
    )
    .classified("pull explicit backup remote");
    let refreshed = Repository::open(&client_path).classified("refresh client repository");
    let local_default_tip = refreshed
        .find_reference("refs/heads/main")
        .classified("read local default branch")
        .target()
        .classified("local default branch tip");
    assert_eq!(
        local_default_tip, remote_tip,
        "pull must advance the local default from the explicitly selected remote"
    );
}

#[test]
fn native_remote_sync_covers_stream_publish_fast_forward_merge_and_conflict(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path).classified("initialize bare remote");
    let mut client = init_repository(&client_path);
    client.config()?.set_bool("core.autocrlf", true)?;
    client
        .remote("origin", bare_path.to_str().classified("bare remote path"))
        .classified("configure client origin");
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main").classified("set bare HEAD");

    crate::workspace_init::initialize(&client_path, "test").classified("initialize soda workspace");

    let initial_pull =
        super::run("pull", &[], &client_path).classified("pull initial remote branch");
    assert_eq!(status(&initial_pull), "up-to-date");

    crate::stream::run(&["create".to_owned(), "feature".to_owned()], &client_path)
        .classified("create named stream");
    let published =
        super::run("push", &["feature".to_owned()], &client_path).classified("publish stream");
    assert_eq!(status(&published), "published");
    assert_eq!(published[0]["pushed"], 1);
    assert_eq!(
        bare.find_reference("refs/heads/feature")
            .classified("read published stream")
            .target()
            .classified("published stream tip"),
        client
            .head()
            .classified("read stream HEAD")
            .target()
            .classified("stream tip")
    );

    let preview = super::run("push", &["-n".to_owned()], &client_path)
        .classified("preview named stream push");
    assert_eq!(status(&preview), "preview");

    crate::stream::run(&["switch".to_owned(), "default".to_owned()], &client_path)
        .classified("switch default stream");
    Repository::clone(
        bare_path.to_str().classified("bare remote path"),
        &other_path,
    )
    .classified("clone second test client");
    let other = Repository::open(&other_path).classified("open second test client");
    commit_file(&other, "remote.txt", "remote\n", "remote fast-forward");
    push_branch(&other, "main");

    let before_fast_forward = client.head().classified("read client head").target();
    let fast_forward = super::run("pull", &[], &client_path).classified("pull fast-forward");
    assert_eq!(status(&fast_forward), "fast-forward");
    assert_eq!(fast_forward[0]["pulled"], 1);
    assert_ne!(
        before_fast_forward,
        client
            .head()
            .classified("read fast-forwarded head")
            .target()
    );
    client = Repository::open(&client_path).classified("refresh client after pull");

    commit_file(&client, "local.txt", "local\n", "local divergence");
    commit_file(&other, "remote-2.txt", "remote-2\n", "remote divergence");
    push_branch(&other, "main");
    let preserved_worktree = ["README.md", "local.txt", "remote.txt"]
        .into_iter()
        .map(|path| fs::read(client_path.join(path)).map(|bytes| (path, bytes)))
        .collect::<Result<Vec<_>, _>>()?;
    let merged = super::run("pull", &[], &client_path).classified("merge clean divergence");
    assert_eq!(status(&merged), "merged");
    assert_eq!(merged[0]["pulled"], 1);
    let merged_repository = Repository::open(&client_path)?;
    let merged_tip = merged_repository
        .head()?
        .target()
        .ok_or("merged HEAD must have a target")?;
    let merged_tree = merged_repository.head()?.peel_to_tree()?;
    let mut merged_index = merged_repository.index()?;
    merged_index.read(true)?;
    let expected_entries = merged_tree
        .iter()
        .map(|entry| {
            (
                entry.name_bytes().to_vec(),
                (entry.id(), entry.filemode() as u32),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let index_entries = merged_index
        .iter()
        .map(|entry| (entry.path, (entry.id, entry.mode)))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        index_entries, expected_entries,
        "merge publishes its canonical tree to the index"
    );
    assert_eq!(merged_index.write_tree()?, merged_tree.id());
    for (path, expected) in preserved_worktree {
        assert_eq!(fs::read(client_path.join(path))?, expected);
    }
    let incoming = merged_tree.get_path(Path::new("remote-2.txt"))?;
    assert_eq!(
        merged_repository.find_blob(incoming.id())?.content(),
        b"remote-2\n"
    );
    assert_eq!(fs::read(client_path.join("remote-2.txt"))?, b"remote-2\r\n");
    for path in expected_entries.keys() {
        assert_eq!(
            merged_repository.status_file(Path::new(std::str::from_utf8(path)?))?,
            git2::Status::CURRENT
        );
    }
    let repeated_pull = super::run("pull", &[], &client_path)?;
    assert_eq!(status(&repeated_pull), "ahead");
    let context = crate::workspace_init::cli_workspace(&client_path, "verify-merge")?;
    let paths = crate::workspace_paths::WorkspacePaths::from_repo_root(&client_path);
    assert_eq!(context.repository.head_commit()?, merged_tip);
    assert_eq!(
        client
            .head()
            .classified("read merged head")
            .peel_to_commit()
            .classified("read merged commit")
            .parent_count(),
        2
    );

    client = Repository::open(&client_path).classified("refresh client after merge");
    let local_tip = commit_file(&client, "conflict.txt", "local\n", "local conflict");
    let remote_tip = commit_file(&other, "conflict.txt", "remote\n", "remote conflict");
    push_branch(&other, "main");
    let conflicted = super::run("pull", &[], &client_path).classified("record merge conflict");
    assert_eq!(status(&conflicted), "conflicted");
    assert_eq!(client.head()?.target(), Some(local_tip));
    let (store, _) =
        crate::conflicts::read_conflict_store(&paths.conflicts_path(&context.worktree))?;
    assert_eq!(store.conflicts.len(), 1);
    let conflict = &store.conflicts[0];
    assert_eq!(conflict.path, "conflict.txt");
    assert_eq!(
        conflict.ours,
        Some(crate::conflicts::encode_base64(b"local\n"))
    );
    assert_eq!(
        conflict.theirs,
        Some(crate::conflicts::encode_base64(b"remote\n"))
    );
    assert_eq!(conflict.view_flushed, Some(true));
    assert_eq!(
        fs::read(client_path.join("conflict.txt"))?,
        b"<<<<<<< current\nlocal\n=======\nremote\n>>>>>>> incoming\n"
    );
    let transaction: crate::merge::MergeTransaction =
        serde_json::from_slice(&fs::read(paths.merge_transaction_path(&context.worktree))?)?;
    assert_eq!(transaction.origin, "remote-pull");
    assert_eq!(transaction.target_ref, "refs/heads/main");
    assert_eq!(transaction.current_commit, local_tip.to_string());
    assert_eq!(transaction.incoming_commit, remote_tip.to_string());
    assert_eq!(transaction.conflict_paths, ["conflict.txt"]);
    Ok(())
}

#[test]
fn push_runs_pre_push_guard_before_remote_mutation() {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let bare = Repository::init_bare(&bare_path).classified("initialize bare pre-push remote");
    let client = init_repository(&client_path);
    client
        .remote(
            "origin",
            bare_path.to_str().classified("pre-push remote path"),
        )
        .classified("configure pre-push origin");
    commit_file(&client, "README.md", "base\n", "base");
    crate::workspace_init::initialize(&client_path, "pre-push-test")
        .classified("initialize pre-push soda workspace");

    let hooks_dir = client_path.join(".git").join("hooks");
    fs::create_dir_all(&hooks_dir).classified("create pre-push guard hooks directory");
    let hook = hooks_dir.join("pre-push");
    fs::write(
        &hook,
        "#!/bin/sh\nprintf 'blocked by pre-push\\n' >&2\nexit 11\n",
    )
    .classified("write pre-push guard hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&hook)
            .classified("read pre-push guard hook metadata")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook, permissions).classified("make pre-push guard hook executable");
    }

    let error = super::run("push", &[], &client_path)
        .err()
        .classified("failing pre-push hook must block remote mutation");
    assert!(error.to_string().contains("pre-push"));
    assert!(bare.find_reference("refs/heads/main").is_err());
}

#[test]
fn pull_reports_tips_counts_commits_and_files_changed_across_modes(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    let base = commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "pull-rich-output")?;

    let up_to_date = super::run("pull", &[], &client_path)?;
    assert_eq!(up_to_date[0]["status"], "up-to-date");
    assert_eq!(up_to_date[0]["previousTip"], base.to_string());
    assert_eq!(up_to_date[0]["commit"], base.to_string());
    assert_eq!(up_to_date[0]["remoteTip"], base.to_string());
    assert_eq!(up_to_date[0]["pulled"], 0);
    assert_eq!(up_to_date[0]["commits"], serde_json::json!([]));
    assert_eq!(up_to_date[0]["filesChanged"], 0);

    let up_to_date_preview = super::run("pull", &["-n".to_owned()], &client_path)?;
    assert_eq!(up_to_date_preview[0]["status"], "up-to-date");
    assert_eq!(up_to_date_preview[0]["commit"], base.to_string());
    assert_eq!(up_to_date_preview[0]["remoteTip"], base.to_string());
    assert_eq!(up_to_date_preview[0]["ahead"], 0);
    assert_eq!(up_to_date_preview[0]["behind"], 0);
    assert_eq!(up_to_date_preview[0]["commits"], serde_json::json!([]));
    assert_eq!(up_to_date_preview[0]["filesChanged"], 0);

    Repository::clone(bare_path.to_str().ok_or("bare clone path")?, &other_path)?;
    let other = Repository::open(&other_path)?;
    let remote1 = commit_file(&other, "a.txt", "a1\n", "first remote");
    let remote2 = commit_file(&other, "b.txt", "b1\n", "second remote");
    push_branch(&other, "main");
    let expected_commits = serde_json::json!([
        { "sha": remote2.to_string(), "subject": "second remote" },
        { "sha": remote1.to_string(), "subject": "first remote" },
    ]);

    let preview = super::run("pull", &["-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(preview[0]["commit"], base.to_string());
    assert_eq!(preview[0]["remoteTip"], remote2.to_string());
    assert_eq!(preview[0]["ahead"], 0);
    assert_eq!(preview[0]["behind"], 2);
    assert_eq!(preview[0]["commits"], expected_commits);
    assert_eq!(preview[0]["filesChanged"], 2);

    let fetched = super::run("pull", &["-e".to_owned()], &client_path)?;
    assert_eq!(fetched[0]["status"], "fetched");
    assert_eq!(fetched[0]["commit"], base.to_string());
    assert_eq!(fetched[0]["fetched"], remote2.to_string());
    assert_eq!(fetched[0]["ahead"], 0);
    assert_eq!(fetched[0]["behind"], 2);
    assert_eq!(fetched[0]["commits"], expected_commits);
    assert_eq!(fetched[0]["filesChanged"], 2);

    let fast_forward = super::run("pull", &[], &client_path)?;
    assert_eq!(fast_forward[0]["status"], "fast-forward");
    assert_eq!(fast_forward[0]["previousTip"], base.to_string());
    assert_eq!(fast_forward[0]["commit"], remote2.to_string());
    assert_eq!(fast_forward[0]["remoteTip"], remote2.to_string());
    assert_eq!(fast_forward[0]["ahead"], 0);
    assert_eq!(fast_forward[0]["behind"], 2);
    assert_eq!(fast_forward[0]["pulled"], 2);
    assert_eq!(fast_forward[0]["commits"], expected_commits);
    assert_eq!(fast_forward[0]["filesChanged"], 2);

    let client = Repository::open(&client_path)?;
    let local = commit_file(&client, "local.txt", "local\n", "local work");
    let ahead = super::run("pull", &[], &client_path)?;
    assert_eq!(ahead[0]["status"], "ahead");
    assert_eq!(ahead[0]["previousTip"], local.to_string());
    assert_eq!(ahead[0]["commit"], local.to_string());
    assert_eq!(ahead[0]["remoteTip"], remote2.to_string());
    assert_eq!(ahead[0]["ahead"], 1);
    assert_eq!(ahead[0]["behind"], 0);
    assert_eq!(ahead[0]["pulled"], 0);
    assert_eq!(ahead[0]["commits"], serde_json::json!([]));
    assert_eq!(ahead[0]["filesChanged"], 0);

    let remote3 = commit_file(&other, "c.txt", "c1\n", "remote diverged");
    push_branch(&other, "main");
    let merged = super::run("pull", &[], &client_path)?;
    let merged_tip = Repository::open(&client_path)?
        .head()?
        .target()
        .ok_or("merged head")?;
    assert_eq!(merged[0]["status"], "merged");
    assert_eq!(merged[0]["previousTip"], local.to_string());
    assert_eq!(merged[0]["commit"], merged_tip.to_string());
    assert_eq!(merged[0]["remoteTip"], remote3.to_string());
    assert_eq!(merged[0]["pulled"], 1);
    assert_eq!(
        merged[0]["commits"],
        serde_json::json!([{ "sha": remote3.to_string(), "subject": "remote diverged" }])
    );
    assert_eq!(merged[0]["filesChanged"], 1);
    Ok(())
}

#[test]
fn force_pull_reports_previous_tip_counts_commits_and_files_changed(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "force-pull-rich-output")?;
    crate::stream::run(&["bind".to_owned(), "origin/main".to_owned()], &client_path)?;

    Repository::clone(bare_path.to_str().ok_or("bare clone path")?, &other_path)?;
    let other = Repository::open(&other_path)?;
    let r1 = commit_file(&other, "r1.txt", "r1\n", "remote one");
    let r2 = commit_file(&other, "r2.txt", "r2\n", "remote two");
    push_branch(&other, "main");
    let local = commit_file(&client, "local.txt", "local\n", "local only");
    let expected_commits = serde_json::json!([
        { "sha": r2.to_string(), "subject": "remote two" },
        { "sha": r1.to_string(), "subject": "remote one" },
    ]);

    let preview = super::run("pull", &["-f".to_owned(), "-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(preview[0]["tip"], local.to_string());
    assert_eq!(preview[0]["commit"], local.to_string());
    assert_eq!(preview[0]["remoteTip"], r2.to_string());
    assert_eq!(preview[0]["ahead"], 1);
    assert_eq!(preview[0]["behind"], 2);
    assert_eq!(preview[0]["commits"], expected_commits);
    assert_eq!(preview[0]["filesChanged"], 3);

    let replaced = super::run("pull", &["-f".to_owned()], &client_path)?;
    assert_eq!(replaced[0]["status"], "replaced");
    assert_eq!(replaced[0]["previousTip"], local.to_string());
    assert_eq!(replaced[0]["commit"], r2.to_string());
    assert_eq!(replaced[0]["remoteTip"], r2.to_string());
    assert_eq!(replaced[0]["ahead"], 1);
    assert_eq!(replaced[0]["behind"], 2);
    assert_eq!(replaced[0]["pulled"], 2);
    assert_eq!(replaced[0]["commits"], expected_commits);
    assert_eq!(replaced[0]["filesChanged"], 3);
    Ok(())
}

#[test]
fn unbound_named_stream_pull_reports_previous_tip_commits_and_files_changed(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "unbound-pull-rich-output")?;
    crate::stream::run(&["create".to_owned(), "feature".to_owned()], &client_path)?;
    fs::write(client_path.join("feature.txt"), "feature\n")?;
    policy_cli(&client_path, &["submit", "-d", "feature work"])?;
    let feature_tip = Repository::open(&client_path)?
        .head()?
        .target()
        .ok_or("feature stream head")?;

    Repository::clone(bare_path.to_str().ok_or("bare clone path")?, &other_path)?;
    let other = Repository::open(&other_path)?;
    let remote_main = commit_file(&other, "main2.txt", "main2\n", "remote main");
    push_branch(&other, "main");

    let preview = super::run("pull", &["-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(preview[0]["commit"], feature_tip.to_string());
    assert_eq!(preview[0]["remoteTip"], remote_main.to_string());
    assert_eq!(preview[0]["ahead"], 1);
    assert_eq!(preview[0]["behind"], 1);
    assert_eq!(
        preview[0]["commits"],
        serde_json::json!([{ "sha": remote_main.to_string(), "subject": "remote main" }])
    );
    assert_eq!(preview[0]["filesChanged"], 1);

    let rebased = super::run("pull", &[], &client_path)?;
    let new_tip = Repository::open(&client_path)?
        .head()?
        .target()
        .ok_or("rebased head")?;
    assert_eq!(rebased[0]["status"], "rebased");
    assert_eq!(rebased[0]["previousTip"], feature_tip.to_string());
    assert_eq!(rebased[0]["commit"], new_tip.to_string());
    assert_eq!(rebased[0]["remoteTip"], remote_main.to_string());
    assert_eq!(rebased[0]["pulled"], 1);
    assert_eq!(
        rebased[0]["commits"],
        serde_json::json!([{ "sha": remote_main.to_string(), "subject": "remote main" }])
    );
    assert_eq!(rebased[0]["filesChanged"], 1);
    Ok(())
}

#[test]
fn push_reports_tips_counts_commits_and_files_changed_across_modes(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    let base = commit_file(&client, "README.md", "base\n", "base");
    crate::workspace_init::initialize(&client_path, "push-rich-output")?;

    let initial_preview = super::run("push", &["-n".to_owned()], &client_path)?;
    assert_eq!(initial_preview[0]["status"], "preview");
    assert_eq!(initial_preview[0]["commit"], base.to_string());
    assert!(initial_preview[0].get("remoteTip").is_none());
    assert_eq!(initial_preview[0]["ahead"], 1);
    assert_eq!(initial_preview[0]["behind"], 0);
    assert_eq!(
        initial_preview[0]["commits"],
        serde_json::json!([{ "sha": base.to_string(), "subject": "base" }])
    );
    assert_eq!(initial_preview[0]["filesChanged"], 1);

    let created = super::run("push", &[], &client_path)?;
    assert_eq!(created[0]["status"], "published");
    assert_eq!(created[0]["action"], "create");
    assert!(created[0].get("previousTip").is_none());
    assert_eq!(created[0]["commit"], base.to_string());
    assert_eq!(created[0]["remoteTip"], base.to_string());
    assert_eq!(created[0]["ahead"], 1);
    assert_eq!(created[0]["behind"], 0);
    assert_eq!(created[0]["pushed"], 1);
    assert_eq!(
        created[0]["commits"],
        serde_json::json!([{ "sha": base.to_string(), "subject": "base" }])
    );
    assert_eq!(created[0]["filesChanged"], 1);

    let local1 = commit_file(&client, "a.txt", "a\n", "local one");
    let local2 = commit_file(&client, "b.txt", "b\n", "local two");
    let expected_commits = serde_json::json!([
        { "sha": local2.to_string(), "subject": "local two" },
        { "sha": local1.to_string(), "subject": "local one" },
    ]);

    let preview = super::run("push", &["-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(preview[0]["commit"], local2.to_string());
    assert_eq!(preview[0]["remoteTip"], base.to_string());
    assert_eq!(preview[0]["ahead"], 2);
    assert_eq!(preview[0]["behind"], 0);
    assert_eq!(preview[0]["commits"], expected_commits);
    assert_eq!(preview[0]["filesChanged"], 2);

    let published = super::run("push", &[], &client_path)?;
    assert_eq!(published[0]["status"], "published");
    assert_eq!(published[0]["previousTip"], base.to_string());
    assert_eq!(published[0]["commit"], local2.to_string());
    assert_eq!(published[0]["remoteTip"], local2.to_string());
    assert_eq!(published[0]["ahead"], 2);
    assert_eq!(published[0]["behind"], 0);
    assert_eq!(published[0]["pushed"], 2);
    assert_eq!(published[0]["commits"], expected_commits);
    assert_eq!(published[0]["filesChanged"], 2);

    let up_to_date = super::run("push", &[], &client_path)?;
    assert_eq!(up_to_date[0]["status"], "up-to-date");
    assert_eq!(up_to_date[0]["previousTip"], local2.to_string());
    assert_eq!(up_to_date[0]["commit"], local2.to_string());
    assert_eq!(up_to_date[0]["remoteTip"], local2.to_string());
    assert_eq!(up_to_date[0]["ahead"], 0);
    assert_eq!(up_to_date[0]["behind"], 0);
    assert_eq!(up_to_date[0]["pushed"], 0);
    assert_eq!(up_to_date[0]["commits"], serde_json::json!([]));
    assert_eq!(up_to_date[0]["filesChanged"], 0);
    Ok(())
}

#[test]
fn sync_reports_pull_and_push_tips_counts_commits_and_files_changed(
) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "sync-rich-output")?;
    crate::stream::run(&["bind".to_owned(), "origin/main".to_owned()], &client_path)?;

    Repository::clone(bare_path.to_str().ok_or("bare clone path")?, &other_path)?;
    let other = Repository::open(&other_path)?;
    let remote1 = commit_file(&other, "remote.txt", "r1\n", "remote one");
    push_branch(&other, "main");

    let client = Repository::open(&client_path)?;
    let local1 = commit_file(&client, "local.txt", "l1\n", "local one");

    let preview = super::run("sync", &["-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(preview[0]["commit"], local1.to_string());
    assert_eq!(preview[0]["remoteTip"], remote1.to_string());
    assert_eq!(preview[0]["behind"], 1);
    assert_eq!(preview[0]["ahead"], 1);
    assert_eq!(
        preview[0]["pullCommits"],
        serde_json::json!([{ "sha": remote1.to_string(), "subject": "remote one" }])
    );
    assert_eq!(
        preview[0]["pushCommits"],
        serde_json::json!([{ "sha": local1.to_string(), "subject": "local one" }])
    );
    assert_eq!(preview[0]["pullFilesChanged"], 1);
    assert_eq!(preview[0]["pushFilesChanged"], 1);

    let synced = super::run("sync", &[], &client_path)?;
    let merged_tip = Repository::open(&client_path)?
        .head()?
        .target()
        .ok_or("synced head")?;
    assert_eq!(synced[0]["status"], "synced");
    assert_eq!(synced[0]["previousTip"], local1.to_string());
    assert_eq!(synced[0]["tip"], merged_tip.to_string());
    assert_eq!(synced[0]["commit"], merged_tip.to_string());
    assert_eq!(synced[0]["remoteTip"], merged_tip.to_string());
    assert_eq!(synced[0]["pullStatus"], "merged");
    assert_eq!(synced[0]["pushStatus"], "published");
    assert_eq!(synced[0]["behind"], 1);
    assert_eq!(synced[0]["pulled"], 1);
    assert_eq!(synced[0]["ahead"], 2);
    assert_eq!(synced[0]["pushed"], 2);
    assert_eq!(
        synced[0]["pullCommits"],
        serde_json::json!([{ "sha": remote1.to_string(), "subject": "remote one" }])
    );
    assert_eq!(synced[0]["pullFilesChanged"], 1);
    assert_eq!(synced[0]["pushCommits"].as_array().map(Vec::len), Some(2));
    assert_eq!(synced[0]["pushFilesChanged"], 1);

    let up_to_date = super::run("sync", &[], &client_path)?;
    assert_eq!(up_to_date[0]["status"], "synced");
    assert_eq!(up_to_date[0]["previousTip"], merged_tip.to_string());
    assert_eq!(up_to_date[0]["commit"], merged_tip.to_string());
    assert_eq!(up_to_date[0]["remoteTip"], merged_tip.to_string());
    assert_eq!(up_to_date[0]["ahead"], 0);
    assert_eq!(up_to_date[0]["behind"], 0);
    assert_eq!(up_to_date[0]["pulled"], 0);
    assert_eq!(up_to_date[0]["pushed"], 0);
    assert_eq!(up_to_date[0]["pullCommits"], serde_json::json!([]));
    assert_eq!(up_to_date[0]["pushCommits"], serde_json::json!([]));
    assert_eq!(up_to_date[0]["pullFilesChanged"], 0);
    assert_eq!(up_to_date[0]["pushFilesChanged"], 0);
    Ok(())
}

#[test]
fn missing_reference_and_remote_branch_require_typed_error_not_message_substring() {
    let unrelated_remote =
        crate::git_engine::GitRepositoryError::Remote(crate::git_engine::GitErrorDetails {
            code: "GenericError".to_owned(),
            message: "HTTP proxy resource not found".to_owned(),
        });
    assert!(
        !unrelated_remote.is_missing_reference(),
        "generic remote error containing 'not found' must not match missing_reference"
    );
    let typed_missing_ref =
        crate::git_engine::GitRepositoryError::Reference(crate::git_engine::GitErrorDetails {
            code: "NotFound".to_owned(),
            message: "opaque ref error".to_owned(),
        });
    assert!(
        typed_missing_ref.is_missing_reference(),
        "typed NotFound reference error must match missing_reference without English text"
    );
    let typed_missing_remote_branch =
        crate::git_engine::GitRepositoryError::Remote(crate::git_engine::GitErrorDetails {
            code: "RemoteBranchNotFound".to_owned(),
            message: "opaque remote branch error".to_owned(),
        });
    assert!(
        typed_missing_remote_branch.is_missing_remote_branch(),
        "typed RemoteBranchNotFound error must match missing_remote_branch without English text"
    );
}

#[test]
fn sync_fetches_remote_once_for_same_bound_branch() -> Result<(), Box<dyn std::error::Error>> {
    let temporary = TempRepository::new();
    let bare_path = temporary.path().join("remote.git");
    let client_path = temporary.path().join("client");
    let other_path = temporary.path().join("other");
    let bare = Repository::init_bare(&bare_path)?;
    let client = init_repository(&client_path);
    client.remote("origin", bare_path.to_str().ok_or("bare remote path")?)?;
    commit_file(&client, "README.md", "base\n", "base");
    push_branch(&client, "main");
    bare.set_head("refs/heads/main")?;
    crate::workspace_init::initialize(&client_path, "sync-single-fetch")?;
    crate::stream::run(&["bind".to_owned(), "origin/main".to_owned()], &client_path)?;

    Repository::clone(bare_path.to_str().ok_or("bare clone path")?, &other_path)?;
    let other = Repository::open(&other_path)?;
    commit_file(&other, "remote.txt", "r1\n", "remote one");
    push_branch(&other, "main");

    let client = Repository::open(&client_path)?;
    commit_file(&client, "local.txt", "l1\n", "local one");

    crate::remote_sync::transport::reset_fetch_branch_calls();
    let preview = super::run("sync", &["-n".to_owned()], &client_path)?;
    assert_eq!(preview[0]["status"], "preview");
    assert_eq!(
        crate::remote_sync::transport::fetch_branch_calls(),
        1,
        "sync -n must fetch origin/main once across pull+push"
    );

    crate::remote_sync::transport::reset_fetch_branch_calls();
    let synced = super::run("sync", &[], &client_path)?;
    assert_eq!(synced[0]["status"], "synced");
    assert_eq!(synced[0]["pushStatus"], "published");
    assert_eq!(
        crate::remote_sync::transport::fetch_branch_calls(),
        1,
        "sync must fetch origin/main once across pull+push"
    );
    Ok(())
}
