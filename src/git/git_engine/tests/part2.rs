use super::*;

#[test]
fn blame_honors_selected_revision() {
    let (test_repository, repository) = committed_test_repository("blame-revision");
    commit_file(&repository, "tracked.txt", "first\nsecond\n");
    let first = repository
        .head()
        .required("read selected blame commit")
        .target()
        .required("read selected blame commit target");
    commit_file(&repository, "tracked.txt", "first\nchanged\nthird\n");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let entries = discovered
        .blame("tracked.txt", Some(first))
        .required("blame selected revision");

    assert_eq!(
        entries.iter().map(|entry| entry.line).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        entries.iter().map(|entry| entry.commit).collect::<Vec<_>>(),
        vec![first, first]
    );
    assert!(entries.iter().all(|entry| entry.summary == "test"));
    drop(repository);
}

#[test]
fn blame_translates_missing_path_error() {
    let (test_repository, repository) = committed_test_repository("blame-missing-path");
    commit_file(&repository, "tracked.txt", "content\n");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .blame("missing.txt", None)
        .required_err("missing blame path must fail");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details)
            if details.code == "NotFound"
                && details.message == "blame path not found: missing.txt"
    ));
    drop(repository);
}

#[test]
fn blame_rejects_invalid_revision() {
    let (test_repository, repository) = committed_test_repository("blame-invalid-revision");
    commit_file(&repository, "tracked.txt", "content\n");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing blame revision");

    let error = discovered
        .blame("tracked.txt", Some(missing))
        .required_err("missing blame revision must fail");

    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    drop(repository);
}

#[test]
fn remote_listing_returns_sorted_names_and_url_metadata() {
    let test_repository = TestRepository::new("remote-listing");
    let repository = Repository::init(test_repository.path()).required("initialize repository");
    let zeta = repository
        .remote("zeta", "https://example.invalid/zeta.git")
        .required("create zeta remote");
    drop(zeta);
    let mut config = repository.config().required("read repository config");
    config
        .set_str("remote.zeta.pushurl", "ssh://example.invalid/zeta.git")
        .required("set zeta push URL");
    drop(config);
    repository
        .remote("alpha", "https://example.invalid/alpha.git")
        .required("create alpha remote");
    repository
        .remote(
            "bravo",
            "ssh://user%5Cdomain@example.invalid:2222/bravo.git",
        )
        .required("create SSH remote");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert_eq!(
        discovered.list_remotes().required("list remotes"),
        vec![
            GitRemote {
                name: "alpha".to_owned(),
                fetch_url: "https://example.invalid/alpha.git".to_owned(),
                push_url: None,
            },
            GitRemote {
                name: "bravo".to_owned(),
                fetch_url: "ssh://user%5Cdomain@example.invalid:2222/bravo.git".to_owned(),
                push_url: None,
            },
            GitRemote {
                name: "zeta".to_owned(),
                fetch_url: "https://example.invalid/zeta.git".to_owned(),
                push_url: Some("ssh://example.invalid/zeta.git".to_owned()),
            },
        ]
    );
}

#[test]
fn remote_listing_returns_empty_for_a_repository_without_remotes() {
    let test_repository = TestRepository::new("remote-listing-empty");
    Repository::init(test_repository.path()).required("initialize repository");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert!(discovered
        .list_remotes()
        .required("list empty remotes")
        .is_empty());
}

#[test]
fn upstream_reference_returns_full_local_ref_for_dot_remote() {
    let (test_repository, repository) = committed_test_repository("upstream-local-ref");
    let head_name = repository
        .head()
        .required("read local upstream HEAD")
        .name()
        .required("local upstream HEAD has a name")
        .to_owned();
    let branch_name = head_name
        .strip_prefix("refs/heads/")
        .required("read local upstream branch name");
    let mut config = repository.config().required("read local upstream config");
    config
        .set_str(&format!("branch.{branch_name}.remote"), ".")
        .required("configure local upstream remote");
    config
        .set_str(
            &format!("branch.{branch_name}.merge"),
            &format!("refs/heads/{branch_name}"),
        )
        .required("configure local upstream merge");

    let discovered =
        GitRepository::discover(test_repository.path()).required("discover local upstream");
    assert_eq!(
        discovered
            .upstream_reference()
            .required("read local upstream reference"),
        Some(format!("refs/heads/{branch_name}"))
    );
}

#[test]
fn fetch_remote_uses_configured_refspec_and_returns_fetch_head() {
    let remote_test_repository = TestRepository::new("fetch-configured-remote");
    let remote = Repository::init_bare(remote_test_repository.path())
        .required("initialize bare remote repository");
    let remote_tip = bare_commit(&remote, "main");

    let (local_test_repository, local) = committed_test_repository("fetch-configured-local");
    let remote_url = remote_test_repository
        .path()
        .to_str()
        .required("read bare remote path");
    local
        .remote_with_fetch("origin", remote_url, "+refs/heads/*:refs/remotes/origin/*")
        .required("configure fetch remote");
    let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .fetch_remote("origin", &[])
            .required("fetch configured remote"),
        Some(remote_tip)
    );
    assert_eq!(
        discovered
            .resolve_reference("refs/remotes/origin/main")
            .required("read fetched remote-tracking branch")
            .target,
        Some(remote_tip)
    );

    drop(discovered);
    drop(local);
    drop(remote);
}

#[test]
fn fetch_remote_uses_explicit_branch_refspec_and_returns_fetched_tip() {
    let remote_test_repository = TestRepository::new("fetch-explicit-remote");
    let remote = Repository::init_bare(remote_test_repository.path())
        .required("initialize bare explicit remote repository");
    let remote_tip = bare_commit(&remote, "feature");

    let (local_test_repository, local) = committed_test_repository("fetch-explicit-local");
    let remote_url = remote_test_repository
        .path()
        .to_str()
        .required("read explicit bare remote path");
    local
        .remote_with_fetch("origin", remote_url, "+refs/heads/*:refs/remotes/origin/*")
        .required("configure explicit fetch remote");
    let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

    assert_eq!(
        discovered
            .fetch_remote(
                "origin",
                &["+refs/heads/feature:refs/remotes/origin/feature"],
            )
            .required("fetch explicit remote branch"),
        Some(remote_tip)
    );
    assert_eq!(
        discovered
            .resolve_reference("refs/remotes/origin/feature")
            .required("read explicit remote-tracking branch")
            .target,
        Some(remote_tip)
    );

    drop(discovered);
    drop(local);
    drop(remote);
}

#[test]
fn https_remote_reaches_the_network_transport() {
    let listener =
        std::net::TcpListener::bind(("127.0.0.1", 0)).required("reserve a local HTTPS port");
    let port = listener
        .local_addr()
        .required("read reserved HTTPS port")
        .port();
    drop(listener);

    let mut remote =
        git2::Remote::create_detached(format!("https://127.0.0.1:{port}/repo.git").into_bytes())
            .required("create detached HTTPS remote");
    let error = remote
        .connect(git2::Direction::Fetch)
        .required_err("connect to closed local HTTPS endpoint");

    assert!(matches!(
        error.class(),
        git2::ErrorClass::Net | git2::ErrorClass::Os
    ));
}

#[test]
fn fetch_remote_rejects_missing_remote_through_typed_remote_error() {
    let (test_repository, repository) = committed_test_repository("fetch-missing-remote");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let missing = discovered
        .fetch_remote("missing", &[])
        .required_err("missing remote must fail");
    assert!(matches!(missing, GitRepositoryError::Remote(_)));

    let empty = discovered
        .fetch_remote("", &[])
        .required_err("empty remote name must fail");
    assert!(matches!(
        empty,
        GitRepositoryError::Remote(details) if details.code == "EmptyRemoteName"
    ));

    drop(discovered);
    drop(repository);
}

#[test]
fn fetch_remote_preserves_local_head_and_local_ref_state() {
    let remote_test_repository = TestRepository::new("fetch-head-state-remote");
    let remote = Repository::init_bare(remote_test_repository.path())
        .required("initialize bare HEAD-state remote repository");
    bare_commit(&remote, "main");

    let (local_test_repository, local) = committed_test_repository("fetch-head-state-local");
    let before_head = local.head().required("read local HEAD before fetch");
    let before_head_name = before_head
        .name()
        .required("read local HEAD name before fetch")
        .to_owned();
    let before_head_target = before_head
        .target()
        .required("read local HEAD target before fetch");
    drop(before_head);
    let remote_url = remote_test_repository
        .path()
        .to_str()
        .required("read HEAD-state remote path");
    local
        .remote_with_fetch("origin", remote_url, "+refs/heads/*:refs/remotes/origin/*")
        .required("configure HEAD-state fetch remote");
    let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

    discovered
        .fetch_remote("origin", &[])
        .required("fetch without changing local HEAD state");

    let after_head = local.head().required("read local HEAD after fetch");
    assert_eq!(
        after_head
            .name()
            .required("read local HEAD name after fetch"),
        before_head_name
    );
    assert_eq!(after_head.target(), Some(before_head_target));
    drop(after_head);
    assert_eq!(
        discovered
            .resolve_reference(&before_head_name)
            .required("read local branch after fetch")
            .target,
        Some(before_head_target)
    );

    drop(discovered);
    drop(local);
    drop(remote);
}

#[test]
fn push_remote_uses_configured_refspec_to_publish_branch() {
    let remote_test_repository = TestRepository::new("push-configured-remote");
    let remote = Repository::init_bare(remote_test_repository.path())
        .required("initialize bare configured push remote repository");
    let (local_test_repository, local) = committed_test_repository("push-configured-local");
    let local_tip = local
        .head()
        .required("read configured push local HEAD")
        .target()
        .required("read configured push local HEAD target");
    let remote_url = remote_test_repository
        .path()
        .to_str()
        .required("read configured push remote path");
    local
        .remote("origin", remote_url)
        .required("configure configured push remote");
    let mut config = local.config().required("read configured push config");
    config
        .set_str(
            "remote.origin.push",
            "refs/heads/master:refs/heads/published",
        )
        .required("configure configured push refspec");
    drop(config);
    let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

    discovered
        .push_remote("origin", &[])
        .required("push configured remote refspec");

    assert_eq!(
        remote
            .find_reference("refs/heads/published")
            .required("read configured published branch")
            .target(),
        Some(local_tip)
    );

    drop(discovered);
    drop(local);
    drop(remote);
}

#[test]
fn push_remote_uses_explicit_branch_refspec_to_publish_branch() {
    let remote_test_repository = TestRepository::new("push-explicit-remote");
    let remote = Repository::init_bare(remote_test_repository.path())
        .required("initialize bare explicit push remote repository");
    let (local_test_repository, local) = committed_test_repository("push-explicit-local");
    let local_tip = local
        .head()
        .required("read explicit push local HEAD")
        .target()
        .required("read explicit push local HEAD target");
    let remote_url = remote_test_repository
        .path()
        .to_str()
        .required("read explicit push remote path");
    local
        .remote("origin", remote_url)
        .required("configure explicit push remote");
    let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

    discovered
        .push_remote(
            "origin",
            &["refs/heads/master:refs/heads/explicit-published"],
        )
        .required("push explicit remote branch");

    assert_eq!(
        remote
            .find_reference("refs/heads/explicit-published")
            .required("read explicit published branch")
            .target(),
        Some(local_tip)
    );

    drop(discovered);
    drop(local);
    drop(remote);
}

#[test]
fn push_remote_rejects_missing_and_empty_remotes_through_typed_remote_errors() {
    let (test_repository, repository) = committed_test_repository("push-invalid-remote");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let missing = discovered
        .push_remote("missing", &[])
        .required_err("missing remote must fail");
    assert!(matches!(missing, GitRepositoryError::Remote(_)));

    let empty = discovered
        .push_remote("", &[])
        .required_err("empty remote name must fail");
    assert!(matches!(
        empty,
        GitRepositoryError::Remote(details) if details.code == "EmptyRemoteName"
    ));

    drop(discovered);
    drop(repository);
}

#[test]
fn push_remote_preserves_local_head_index_worktree_and_unrelated_refs() {
    let remote_test_repository = TestRepository::new("push-preservation-remote");
    let remote = Repository::init_bare(remote_test_repository.path())
        .required("initialize bare preservation push remote repository");
    let (local_test_repository, local) = committed_test_repository("push-preservation-local");
    let before_head = local.head().required("read preservation push HEAD");
    let before_head_name = before_head
        .name()
        .required("read preservation push HEAD name")
        .to_owned();
    let before_head_target = before_head
        .target()
        .required("read preservation push HEAD target");
    drop(before_head);
    local
        .reference(
            "refs/heads/unrelated",
            before_head_target,
            false,
            "create preservation push unrelated branch",
        )
        .required("create preservation push unrelated branch");
    fs::write(
        local_test_repository.path().join("tracked.txt"),
        b"preserved worktree bytes",
    )
    .required("write preservation push worktree bytes");
    fs::write(
        local_test_repository.path().join("staged.txt"),
        b"preserved staged bytes",
    )
    .required("write preservation push staged bytes");
    let mut index = local.index().required("read preservation push index");
    index
        .add_path(Path::new("staged.txt"))
        .required("stage preservation push file");
    index.write().required("write preservation push index");
    let remote_url = remote_test_repository
        .path()
        .to_str()
        .required("read preservation push remote path");
    local
        .remote("origin", remote_url)
        .required("configure preservation push remote");
    let discovered = GitRepository::discover(local_test_repository.path()).required("discover");
    let before_index = discovered
        .list_index_entries()
        .required("read preservation push index entries");
    let before_status = discovered
        .worktree_status()
        .required("read preservation push worktree status");
    let before_worktree_bytes = fs::read(local_test_repository.path().join("tracked.txt"))
        .required("read preservation push worktree bytes");

    discovered
        .push_remote("origin", &["refs/heads/master:refs/heads/published"])
        .required("push preservation remote branch");

    let after_head = local.head().required("read preserved push HEAD");
    assert_eq!(
        after_head.name().required("read preserved push HEAD name"),
        before_head_name
    );
    assert_eq!(after_head.target(), Some(before_head_target));
    assert_eq!(
        discovered
            .list_index_entries()
            .required("read preserved push index entries"),
        before_index
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read preserved push worktree status"),
        before_status
    );
    assert_eq!(
        fs::read(local_test_repository.path().join("tracked.txt"))
            .required("read preserved push worktree bytes"),
        before_worktree_bytes
    );
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/unrelated")
            .required("resolve preserved push unrelated branch")
            .target,
        Some(before_head_target)
    );
    assert_eq!(
        remote
            .find_reference("refs/heads/published")
            .required("read preservation published branch")
            .target(),
        Some(before_head_target)
    );

    drop(after_head);
    drop(discovered);
    drop(local);
    drop(remote);
}

#[test]
fn credential_descriptions_map_without_exposing_secrets() {
    let username = "auth-user";
    let password = "auth-password";
    let credential = GitCredential::UsernamePassword {
        username: username.to_owned(),
        password: password.to_owned(),
    };

    let debug = format!("{credential:?}");
    assert!(debug.contains(username));
    assert!(!debug.contains(password));
    credential
        .to_libgit_credential()
        .required("construct plaintext credential");
    GitCredential::Default
        .to_libgit_credential()
        .required("construct default credential");
    GitCredential::Username {
        username: username.to_owned(),
    }
    .to_libgit_credential()
    .required("construct username credential");
}

#[test]
fn ssh_credential_construction_failure_is_typed_and_redacted() {
    let secret = "ssh-passphrase";
    let error = match (GitCredential::SshKey {
        username: "git".to_owned(),
        public_key: None,
        private_key: PathBuf::from("\0"),
        passphrase: Some(secret.to_owned()),
    })
    .to_libgit_credential()
    {
        Ok(_) => panic!("missing SSH key must fail"),
        Err(error) => error,
    };

    assert!(matches!(
        error,
        GitRepositoryError::Authentication(ref details)
            if details.code == "CredentialConstruction"
    ));
    assert!(!format!("{error:?}").contains(secret));
    assert!(!error.to_string().contains(secret));
}

#[test]
fn owned_provider_receives_native_callback_arguments_and_translates_failures() {
    let mut provider = GitCredentialProvider::new(|url, username, allowed_types| {
        assert_eq!(url, "https://example.invalid/owner/repository.git");
        assert_eq!(username, Some("hint"));
        assert!(allowed_types.contains(git2::CredentialType::USERNAME));
        Err(GitAuthenticationError::Provider)
    });

    let error = provider
        .provide(
            "https://example.invalid/owner/repository.git",
            Some("hint"),
            git2::CredentialType::USERNAME,
        )
        .required_err("provider failure must be returned");

    assert!(matches!(
        error,
        GitRepositoryError::Authentication(details)
            if details.code == "CredentialProvider"
    ));
}

#[test]
fn configured_https_provider_uses_git_helper_and_rejects_http_credentials() {
    let test_repository = TestRepository::new("credential-helper-config");
    let config_path = test_repository.path().join("credential-helper.config");
    fs::write(&config_path, b"").required("create isolated Git credential config");
    let credentials_path = test_repository.path().join("credentials");
    fs::write(
        &credentials_path,
        b"https://helper-user:helper-secret@example.invalid\n",
    )
    .required("write isolated Git credential store");
    let mut config =
        git2::Config::open(&config_path).required("open isolated Git credential helper config");
    config
        .set_str(
            "credential.helper",
            // Git executes credential helpers through `sh -c` when `sh` is on PATH,
            // so Windows backslashes would be stripped as shell escapes.
            &format!(
                "store --file={}",
                credentials_path.to_string_lossy().replace('\\', "/")
            ),
        )
        .required("configure isolated Git credential helper");
    let mut provider = git_config_credential_provider(config);

    let http_error = provider
        .provide(
            "http://example.invalid/owner/repository.git",
            None,
            git2::CredentialType::USER_PASS_PLAINTEXT,
        )
        .required_err("HTTP must not use the HTTPS credential helper");
    assert!(matches!(
        http_error,
        GitRepositoryError::Authentication(ref details)
            if details.code == "CredentialProvider"
    ));

    let credential = provider
        .provide(
            "https://example.invalid/owner/repository.git",
            None,
            git2::CredentialType::USER_PASS_PLAINTEXT,
        )
        .required("read credentials from the configured Git helper");
    assert_eq!(
        credential,
        GitCredential::UsernamePassword {
            username: "helper-user".to_owned(),
            password: "helper-secret".to_owned(),
        }
    );
    assert!(!format!("{credential:?}").contains("helper-secret"));
}

#[test]
fn endpoint_lease_excludes_credentials_but_distinguishes_repository_addresses() {
    let resolve = |url: &str| {
        PublicationEndpoint::resolve(GitRemote {
            name: "origin".to_owned(),
            fetch_url: "https://fetch.example.invalid/repo".to_owned(),
            push_url: Some(url.to_owned()),
        })
        .required("resolve publication endpoint")
        .id
    };
    let id = resolve("https://example.invalid/team/repo").required("HTTPS endpoint ID");
    assert_eq!(
        resolve("https://user:pass%40word@example.invalid/team/repo").as_deref(),
        Some(id.as_str())
    );
    for other in [
        "https://example.invalid/team/Repo",
        "https://example.invalid:8443/team/repo",
        "https://other.invalid/team/repo",
        "http://example.invalid/team/repo",
    ] {
        assert_ne!(resolve(other).required("distinct address"), id);
    }
    assert_eq!(resolve("https://example.invalid/team/repo?key=value"), None);
    assert_eq!(resolve("https://example.invalid/team/repo#fragment"), None);

    let home = TestRepository::new("endpoint-ssh-home");
    let _home = crate::config::TestHomeDirGuard::new(home.path().to_owned());
    let ssh = home.path().join(".ssh");
    fs::create_dir(&ssh).required("create SSH test directory");
    fs::write(
        ssh.join("config"),
        "Host alias\n HostName example.invalid\n Port 2201\n",
    )
    .required("configure SSH alias");
    assert_eq!(resolve("alice@alias:repo.git"), None);
    assert_eq!(resolve("ssh://bob@alias/~/repo.git"), None);
    let absolute = resolve("alice@alias:/srv/repo.git").required("absolute SSH path");
    assert_eq!(
        resolve("ssh://bob@example.invalid:2201/srv/repo.git"),
        Some(absolute)
    );
}

#[test]
fn configured_credential_provider_uses_https_fetch_and_push_urls() {
    let test_repository = TestRepository::new("credential-helper-remote-urls");
    let repository =
        Repository::init(test_repository.path()).required("initialize helper test repository");
    repository
        .remote("origin", "https://fetch.example.invalid/repository.git")
        .required("configure HTTPS fetch URL");
    let mut config = repository.config().required("read helper test config");
    config
        .set_str(
            "remote.origin.pushurl",
            "https://push.example.invalid/repository.git",
        )
        .required("configure HTTPS push URL");
    drop(config);
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    assert!(discovered
        .configured_credential_provider_for_remote("origin", git2::Direction::Fetch)
        .required("resolve HTTPS fetch credentials")
        .is_some());
    assert!(discovered
        .configured_credential_provider_for_remote("origin", git2::Direction::Push)
        .required("resolve HTTPS push credentials")
        .is_some());

    drop(discovered);
    drop(repository);
}

#[test]
fn authenticated_remote_variants_preserve_local_transport_behavior() {
    let remote_test_repository = TestRepository::new("authenticated-remote");
    let remote = Repository::init_bare(remote_test_repository.path())
        .required("initialize authenticated bare remote repository");
    bare_commit(&remote, "main");

    let (local_test_repository, local) = committed_test_repository("authenticated-local");
    let remote_url = remote_test_repository
        .path()
        .to_str()
        .required("read authenticated remote path");
    local
        .remote_with_fetch("origin", remote_url, "+refs/heads/*:refs/remotes/origin/*")
        .required("configure authenticated remote");
    let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

    discovered
        .fetch_remote_authenticated(
            "origin",
            &[],
            Some(GitCredentialProvider::new(|_, _, _| {
                Ok(GitCredential::Default)
            })),
        )
        .required("fetch authenticated local remote");
    discovered
        .push_remote_authenticated(
            "origin",
            &["refs/heads/master:refs/heads/published"],
            Some(GitCredentialProvider::new(|_, _, _| {
                Ok(GitCredential::Default)
            })),
        )
        .required("push authenticated local remote");

    assert!(remote.find_reference("refs/heads/published").is_ok());
    drop(discovered);
    drop(local);
    drop(remote);
}

#[test]
fn prune_remote_rejects_missing_and_empty_remotes_through_typed_remote_errors() {
    let (test_repository, repository) = committed_test_repository("prune-invalid-remote");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let missing = discovered
        .prune_remote("missing")
        .required_err("missing remote must fail");
    assert!(matches!(missing, GitRepositoryError::Remote(_)));

    let empty = discovered
        .prune_remote("")
        .required_err("empty remote name must fail");
    assert!(matches!(
        empty,
        GitRepositoryError::Remote(details) if details.code == "EmptyRemoteName"
    ));

    drop(discovered);
    drop(repository);
}

#[test]
fn prune_remote_removes_stale_remote_tracking_ref_and_preserves_local_state() {
    let remote_test_repository = TestRepository::new("prune-preservation-remote");
    let remote = Repository::init_bare(remote_test_repository.path())
        .required("initialize bare prune remote repository");
    let remote_tip = bare_commit(&remote, "main");
    let (local_test_repository, local) = committed_test_repository("prune-preservation-local");
    let before_head = local.head().required("read prune HEAD before prune");
    let before_head_name = before_head
        .name()
        .required("read prune HEAD name before prune")
        .to_owned();
    let before_head_target = before_head
        .target()
        .required("read prune HEAD target before prune");
    drop(before_head);
    local
        .reference(
            "refs/heads/unrelated",
            before_head_target,
            false,
            "create prune unrelated branch",
        )
        .required("create prune unrelated branch");
    fs::write(
        local_test_repository.path().join("tracked.txt"),
        b"preserved prune worktree bytes",
    )
    .required("write prune worktree bytes");
    fs::write(
        local_test_repository.path().join("staged.txt"),
        b"preserved prune staged bytes",
    )
    .required("write prune staged bytes");
    let mut index = local.index().required("read prune index");
    index
        .add_path(Path::new("staged.txt"))
        .required("stage prune file");
    index.write().required("write prune index");
    let remote_url = remote_test_repository
        .path()
        .to_str()
        .required("read prune remote path");
    local
        .remote_with_fetch("origin", remote_url, "+refs/heads/*:refs/remotes/origin/*")
        .required("configure prune remote");
    let mut configured_remote = local.find_remote("origin").required("find prune remote");
    configured_remote
        .fetch::<&str>(&[], None, None)
        .required("establish prune remote-tracking ref");
    drop(configured_remote);
    assert_eq!(
        local
            .find_reference("refs/remotes/origin/main")
            .required("read established prune remote-tracking ref")
            .target(),
        Some(remote_tip)
    );

    let discovered = GitRepository::discover(local_test_repository.path()).required("discover");
    let before_index = discovered
        .list_index_entries()
        .required("read prune index entries before prune");
    let before_status = discovered
        .worktree_status()
        .required("read prune worktree status before prune");
    let before_worktree_bytes = fs::read(local_test_repository.path().join("tracked.txt"))
        .required("read prune worktree bytes before prune");

    let mut remote_branch = remote
        .find_reference("refs/heads/main")
        .required("find prune remote branch");
    remote_branch
        .delete()
        .required("remove prune remote branch");
    drop(remote_branch);

    discovered
        .prune_remote("origin")
        .required("prune stale remote-tracking ref");

    assert!(matches!(
        local.find_reference("refs/remotes/origin/main"),
        Err(error) if error.code() == git2::ErrorCode::NotFound
    ));
    let after_head = local.head().required("read prune HEAD after prune");
    assert_eq!(
        after_head
            .name()
            .required("read prune HEAD name after prune"),
        before_head_name
    );
    assert_eq!(after_head.target(), Some(before_head_target));
    assert_eq!(
        discovered
            .list_index_entries()
            .required("read prune index entries after prune"),
        before_index
    );
    assert_eq!(
        discovered
            .worktree_status()
            .required("read prune worktree status after prune"),
        before_status
    );
    assert_eq!(
        fs::read(local_test_repository.path().join("tracked.txt"))
            .required("read prune worktree bytes after prune"),
        before_worktree_bytes
    );
    assert_eq!(
        discovered
            .resolve_reference("refs/heads/unrelated")
            .required("resolve prune unrelated branch")
            .target,
        Some(before_head_target)
    );

    drop(after_head);
    drop(discovered);
    drop(local);
    drop(remote);
}

#[test]
fn remote_branches_containing_returns_matching_refs_in_deterministic_order() {
    let (test_repository, repository) = committed_test_repository("remote-branches-containing");
    repository
        .remote("origin", "https://example.invalid/origin.git")
        .required("create origin remote");
    repository
        .remote("backup", "https://example.invalid/backup.git")
        .required("create backup remote");
    let base = repository
        .head()
        .required("read remote containment base")
        .target()
        .required("read remote containment base target");
    commit_file(&repository, "descendant.txt", "descendant");
    let descendant = repository
        .head()
        .required("read remote containment descendant")
        .target()
        .required("read remote containment descendant target");

    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create unrelated test signature");
    let tree_id = repository
        .treebuilder(None)
        .required("create unrelated tree builder")
        .write()
        .required("write unrelated test tree");
    let tree = repository
        .find_tree(tree_id)
        .required("find unrelated test tree");
    let unrelated = repository
        .commit(
            Some("refs/heads/unrelated"),
            &signature,
            &signature,
            "unrelated",
            &tree,
            &[],
        )
        .required("create unrelated test commit");

    repository
        .reference(
            "refs/remotes/origin/main",
            descendant,
            false,
            "create origin descendant remote branch",
        )
        .required("create origin descendant remote branch");
    repository
        .reference(
            "refs/remotes/origin/base",
            base,
            false,
            "create origin equal-tip remote branch",
        )
        .required("create origin equal-tip remote branch");
    repository
        .reference(
            "refs/remotes/backup/z-main",
            descendant,
            false,
            "create backup descendant remote branch",
        )
        .required("create backup descendant remote branch");
    repository
        .reference(
            "refs/remotes/origin/unrelated",
            unrelated,
            false,
            "create unrelated remote branch",
        )
        .required("create unrelated remote branch");
    repository
        .reference_symbolic(
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
            false,
            "create symbolic remote reference",
        )
        .required("create symbolic remote reference");
    drop(tree);

    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();
    let expected = vec![
        "refs/remotes/backup/z-main".to_owned(),
        "refs/remotes/origin/base".to_owned(),
        "refs/remotes/origin/main".to_owned(),
    ];
    assert_eq!(
        discovered
            .remote_branches_containing(base)
            .required("find remote branches containing base"),
        expected
    );
    assert_eq!(
        discovered
            .remote_branches_containing(base)
            .required("repeat remote branch containment lookup"),
        expected
    );
    assert_eq!(discovered.info().head, before_head);
}

#[test]
fn remote_branches_containing_rejects_missing_and_non_commit_inputs() {
    let (test_repository, repository) =
        committed_test_repository("remote-branches-containing-invalid-input");
    let blob = repository
        .blob(b"not a commit")
        .required("create non-commit containment input");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create missing containment input");

    let missing_error = discovered
        .remote_branches_containing(missing)
        .required_err("missing containment input must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let non_commit_error = discovered
        .remote_branches_containing(blob)
        .required_err("non-commit containment input must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn merge_base_returns_shared_ancestor_and_identical_commit_without_changing_head() {
    let (test_repository, repository) = committed_test_repository("merge-base-shared");
    let root = repository
        .head()
        .required("read merge-base root")
        .target()
        .required("read merge-base root target");
    let root_commit = repository
        .find_commit(root)
        .required("find merge-base root commit");
    let tree = root_commit.tree().required("read merge-base root tree");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").required("create test signature");
    let left = repository
        .commit(
            None,
            &signature,
            &signature,
            "merge-base left",
            &tree,
            &[&root_commit],
        )
        .required("create merge-base left commit");
    let right = repository
        .commit(
            None,
            &signature,
            &signature,
            "merge-base right",
            &tree,
            &[&root_commit],
        )
        .required("create merge-base right commit");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();

    assert_eq!(
        discovered
            .merge_base(left, right)
            .required("find merge-base shared ancestor"),
        root
    );
    assert_eq!(
        discovered
            .merge_base(left, left)
            .required("find merge-base of identical commits"),
        left
    );
    assert_eq!(discovered.info().head, before_head);
    assert_eq!(
        repository
            .head()
            .required("read merge-base unchanged HEAD")
            .target(),
        Some(root)
    );
    drop(tree);
    drop(root_commit);
    drop(repository);
}

#[test]
fn merge_base_reports_unrelated_histories() {
    let (test_repository, repository) = committed_test_repository("merge-base-unrelated");
    let root = repository
        .head()
        .required("read merge-base unrelated root")
        .target()
        .required("read merge-base unrelated root target");
    let root_commit = repository
        .find_commit(root)
        .required("find merge-base unrelated root commit");
    let tree = root_commit
        .tree()
        .required("read merge-base unrelated root tree");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").required("create test signature");
    let unrelated = repository
        .commit(
            None,
            &signature,
            &signature,
            "merge-base unrelated",
            &tree,
            &[],
        )
        .required("create merge-base unrelated commit");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let error = discovered
        .merge_base(root, unrelated)
        .required_err("unrelated histories must fail");
    assert!(matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));
    drop(tree);
    drop(root_commit);
    drop(repository);
}

#[test]
fn merge_base_rejects_missing_and_non_commit_inputs() {
    let (test_repository, repository) = committed_test_repository("merge-base-invalid-input");
    let commit = repository
        .head()
        .required("read merge-base valid commit")
        .target()
        .required("read merge-base valid commit target");
    let blob = repository
        .blob(b"not a commit")
        .required("create merge-base non-commit input");
    let missing = Oid::from_str("0000000000000000000000000000000000000000")
        .required("create merge-base missing input");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");

    let missing_error = discovered
        .merge_base(missing, commit)
        .required_err("missing merge-base input must fail");
    assert!(matches!(
        missing_error,
        GitRepositoryError::Reference(details) if details.code == "NotFound"
    ));

    let non_commit_error = discovered
        .merge_base(blob, commit)
        .required_err("non-commit merge-base input must fail");
    assert!(matches!(
        non_commit_error,
        GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
    ));
    drop(repository);
}

#[test]
fn is_ancestor_returns_expected_relationships_without_changing_head_or_references() {
    let (test_repository, repository) = committed_test_repository("is-ancestor-relationships");
    let root = repository
        .head()
        .required("read is-ancestor root")
        .target()
        .required("read is-ancestor root target");
    let root_commit = repository
        .find_commit(root)
        .required("find is-ancestor root commit");
    let tree = root_commit.tree().required("read is-ancestor root tree");
    let signature =
        Signature::now("Soda Test", "soda-test@example.invalid").required("create test signature");
    let descendant = repository
        .commit(
            None,
            &signature,
            &signature,
            "is-ancestor descendant",
            &tree,
            &[&root_commit],
        )
        .required("create is-ancestor descendant");
    let left = repository
        .commit(
            None,
            &signature,
            &signature,
            "is-ancestor left",
            &tree,
            &[&root_commit],
        )
        .required("create is-ancestor left");
    let right = repository
        .commit(
            None,
            &signature,
            &signature,
            "is-ancestor right",
            &tree,
            &[&root_commit],
        )
        .required("create is-ancestor right");
    let discovered = GitRepository::discover(test_repository.path()).required("discover");
    let before_head = discovered.info().head.clone();
    let before_head_name = discovered.info().head_name.clone();
    let before_reference_target = repository
        .head()
        .required("read is-ancestor HEAD before")
        .target();

    assert!(discovered
        .is_ancestor(root, root)
        .required("check equal is-ancestor commits"));
    assert!(discovered
        .is_ancestor(root, descendant)
        .required("check true is-ancestor relationship"));
    assert!(!discovered
        .is_ancestor(descendant, root)
        .required("check reverse is-ancestor relationship"));
    assert!(!discovered
        .is_ancestor(left, right)
        .required("check divergent is-ancestor commits"));
    assert_eq!(discovered.info().head, before_head);
    assert_eq!(discovered.info().head_name, before_head_name);
    assert_eq!(
        repository
            .head()
            .required("read is-ancestor HEAD after")
            .target(),
        before_reference_target
    );
    drop(tree);
    drop(root_commit);
    drop(repository);
}

#[cfg(windows)]
#[test]
fn winhttp_compatibility_rejection_reports_rejected_username_and_remote_url_without_secret() {
    let test_repository = TestRepository::new("winhttp-auth-rejection-diagnostic");
    let repository = Repository::init(test_repository.path())
        .required("initialize WinHTTP auth rejection test repository");
    let remote_url = "https://github.com/scim-microsoft/ignition";
    let mut remote = repository
        .remote("origin", remote_url)
        .required("configure HTTPS origin remote");
    let provider = Rc::new(RefCell::new(GitCredentialProvider::new(|_, _, _| {
        Ok(GitCredential::UsernamePassword {
            username: "supermem613".to_owned(),
            password: "secret-token-value".to_owned(),
        })
    })));
    let failure = Rc::new(RefCell::new(None));
    let mut observed_headers: Vec<Option<String>> = Vec::new();

    let error = run_remote_operation_with_winhttp_retry(
        &mut remote,
        Some(remote_url),
        Some(&provider),
        Rc::clone(&failure),
        None,
        |_remote, header| {
            observed_headers.push(header.map(str::to_owned));
            Err(git2::Error::new(
                ErrorCode::GenericError,
                git2::ErrorClass::Os,
                "failed to parse supported auth schemes: Basic realm=\"GitHub\" enterprise_hint=\"microsoft\" domain_hint=\"microsoft\"",
            ))
        },
        |error| GitRepositoryError::Remote(error_details(error)),
    )
    .required_err("rejected WinHTTP compatibility retry must fail");

    assert_eq!(observed_headers.len(), 2);
    assert!(observed_headers[0].is_none());
    assert!(observed_headers[1]
        .as_deref()
        .is_some_and(|header| header.starts_with("Authorization: Basic ")));

    match error {
        GitRepositoryError::Authentication(details) => {
            assert_eq!(details.code, "WinHttpAuthentication");
            assert!(
                details.message.contains("supermem613"),
                "expected rejected username in diagnostic message, got: {}",
                details.message
            );
            assert!(
                details.message.contains(remote_url),
                "expected remote URL in diagnostic message, got: {}",
                details.message
            );
            assert!(
                !details.message.contains("secret-token-value"),
                "diagnostic message must not expose credential password"
            );
            assert!(
                !details
                    .message
                    .contains("c3VwZXJtZW02MTM6c2VjcmV0LXRva2VuLXZhbHVl"),
                "diagnostic message must not expose base64 Basic auth payload"
            );
        }
        other => panic!("expected WinHttpAuthentication error, got {other:?}"),
    }

    drop(remote);
    drop(repository);
}

#[test]
fn winhttp_rejection_message_redacts_url_credentials_and_handles_missing_fields() {
    let redacted = format_winhttp_rejection_message(
        "supermem613",
        Some("https://embedded-user:embedded-secret@github.com/scim-microsoft/ignition"),
    );
    assert!(redacted.contains("supermem613"));
    assert!(redacted.contains("https://github.com/scim-microsoft/ignition"));
    assert!(!redacted.contains("embedded-user"));
    assert!(!redacted.contains("embedded-secret"));

    let blank_user =
        format_winhttp_rejection_message("   ", Some("https://github.com/scim-microsoft/ignition"));
    assert!(blank_user.contains("https://github.com/scim-microsoft/ignition"));
    assert!(!blank_user.contains("for user"));

    let fallback = format_winhttp_rejection_message("", None);
    assert_eq!(
        fallback,
        "HTTPS authentication compatibility request was not accepted"
    );
}
