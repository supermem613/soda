use git2::{Oid, Repository, Signature};
use serde_json::Value;
use soda_rs::{render_at, COMMAND_ERROR_EXIT_CODE, SUCCESS_EXIT_CODE};
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct OwnedRoot {
    path: PathBuf,
    cleaned: bool,
}

impl OwnedRoot {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("soda-relay-push-lease-binding-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).expect("create disposable push fixture root");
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
            eprintln!(
                "push fixture cleanup failed at {}: {error}",
                self.path.display()
            );
        }
    }
}

struct Fixture {
    owned: OwnedRoot,
    origin: PathBuf,
    client: PathBuf,
    t0: Oid,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let owned = OwnedRoot::new();
        let root = owned.path.clone();
        let origin = root.join("origin.git");
        let client = root.join("client");

        let origin_repository = Repository::init_bare(&origin)?;
        let t0 = commit(&origin_repository, "refs/heads/main", b"main t0\n", &[])?;
        origin_repository.set_head("refs/heads/main")?;
        commit(&origin_repository, "refs/heads/other", b"other t0\n", &[t0])?;

        let origin_str = origin.to_string_lossy();
        git2::build::RepoBuilder::new().clone(origin_str.as_ref(), &client)?;
        let client_repository = Repository::open(&client)?;
        let mut client_config = client_repository.config()?;
        client_config.set_str("user.name", "Soda push client")?;
        client_config.set_str("user.email", "push-client@example.invalid")?;

        let initialized = render_at(&client, ["init"]);
        assert_eq!(
            initialized.exit_code,
            SUCCESS_EXIT_CODE,
            "client init failed: {}",
            combined_output(&initialized)
        );
        let bound = render_at(&client, ["stream", "bind", "origin/main"]);
        assert_eq!(
            bound.exit_code,
            SUCCESS_EXIT_CODE,
            "default stream bind failed: {}",
            combined_output(&bound)
        );

        Ok(Self {
            owned,
            origin,
            client,
            t0,
        })
    }

    fn origin_repository(&self) -> TestResult<Repository> {
        Ok(Repository::open_bare(&self.origin)?)
    }
}

fn combined_output(output: &soda_rs::CliOutput) -> String {
    format!("stdout:\n{}\nstderr:\n{}", output.stdout, output.stderr)
}

fn commit(
    repository: &Repository,
    reference: &str,
    content: &[u8],
    parents: &[Oid],
) -> TestResult<Oid> {
    let blob = repository.blob(content)?;
    let mut builder = repository.treebuilder(None)?;
    builder.insert("tracked.txt", blob, 0o100644)?;
    let tree = repository.find_tree(builder.write()?)?;
    let signature = Signature::now("Soda push fixture", "push-fixture@example.invalid")?;
    let parents = parents
        .iter()
        .map(|id| repository.find_commit(*id))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(repository.commit(
        Some(reference),
        &signature,
        &signature,
        "push fixture commit",
        &tree,
        &parents.iter().collect::<Vec<_>>(),
    )?)
}

fn reset_hard(repository: &Repository, oid: Oid) -> TestResult {
    let object = repository.find_object(oid, None)?;
    repository.reset(&object, git2::ResetType::Hard, None)?;
    Ok(())
}

fn ref_tip(repository: &Repository, reference: &str) -> Option<Oid> {
    repository
        .find_reference(reference)
        .ok()
        .and_then(|reference| reference.target())
}

fn advance_sibling_remote(fixture: &Fixture) -> TestResult<Oid> {
    let sibling = fixture.owned.path.join("sibling");
    git2::build::RepoBuilder::new().clone(fixture.origin.to_string_lossy().as_ref(), &sibling)?;
    let sibling_repository = Repository::open(&sibling)?;
    let remote_tip = commit(
        &sibling_repository,
        "HEAD",
        b"sibling remote advance\n",
        &[fixture.t0],
    )?;
    reset_hard(&sibling_repository, remote_tip)?;
    let mut remote = sibling_repository.find_remote("origin")?;
    remote.push(&["HEAD:refs/heads/main"], None)?;
    Ok(remote_tip)
}

fn parse_schema(output: &soda_rs::CliOutput) -> TestResult<Value> {
    Ok(serde_json::from_str(&output.stdout)?)
}

#[test]
fn push_expected_tip_lease_succeeds_on_matching_fast_forward() -> TestResult {
    let fixture = Fixture::new()?;
    let origin = fixture.origin_repository()?;
    assert_eq!(ref_tip(&origin, "refs/heads/main"), Some(fixture.t0));

    let client = Repository::open(&fixture.client)?;
    let t1 = commit(&client, "HEAD", b"local t1\n", &[fixture.t0])?;
    reset_hard(&client, t1)?;

    let pushed = render_at(
        &fixture.client,
        ["push", "-e", fixture.t0.to_string().as_str()],
    );
    assert_eq!(
        pushed.exit_code,
        SUCCESS_EXIT_CODE,
        "matching lease push should succeed: {}",
        combined_output(&pushed)
    );
    assert_eq!(
        ref_tip(&origin, "refs/heads/main"),
        Some(t1),
        "remote main must advance to the matching fast-forward tip"
    );
    Ok(())
}

#[test]
fn push_expected_tip_lease_refuses_stale_and_diverged_without_force() -> TestResult {
    let fixture = Fixture::new()?;
    let origin = fixture.origin_repository()?;
    let client = Repository::open(&fixture.client)?;
    let t1 = commit(&client, "HEAD", b"local diverged t1\n", &[fixture.t0])?;
    reset_hard(&client, t1)?;

    let t_remote = advance_sibling_remote(&fixture)?;
    assert_ne!(t_remote, fixture.t0);
    assert_eq!(ref_tip(&origin, "refs/heads/main"), Some(t_remote));

    let stale = render_at(
        &fixture.client,
        ["push", "-e", fixture.t0.to_string().as_str()],
    );
    let stale_out = combined_output(&stale);
    assert_eq!(
        stale.exit_code, COMMAND_ERROR_EXIT_CODE,
        "stale lease push must fail with command error: {stale_out}"
    );
    assert!(
        stale_out.to_ascii_lowercase().contains("expected")
            || stale_out.to_ascii_lowercase().contains("moved")
            || stale_out.to_ascii_lowercase().contains("lease"),
        "stale lease refusal must report expected-tip mismatch: {stale_out}"
    );
    assert_eq!(
        ref_tip(&origin, "refs/heads/main"),
        Some(t_remote),
        "stale lease push must leave the remote unchanged"
    );

    let diverged = render_at(
        &fixture.client,
        ["push", "-e", t_remote.to_string().as_str()],
    );
    let diverged_out = combined_output(&diverged);
    assert_eq!(
        diverged.exit_code, COMMAND_ERROR_EXIT_CODE,
        "diverged push must fail with command error: {diverged_out}"
    );
    assert!(
        diverged_out.to_ascii_lowercase().contains("fast-forward")
            || diverged_out.to_ascii_lowercase().contains("behind")
            || diverged_out.to_ascii_lowercase().contains("diverg")
            || diverged_out.to_ascii_lowercase().contains("pull")
            || diverged_out.to_ascii_lowercase().contains("-f"),
        "diverged refusal without -f must report divergence/non-fast-forward: {diverged_out}"
    );
    assert_eq!(
        ref_tip(&origin, "refs/heads/main"),
        Some(t_remote),
        "diverged push must leave the remote unchanged"
    );
    Ok(())
}

#[test]
fn push_expected_tip_none_creates_absent_and_refuses_existing() -> TestResult {
    let fixture = Fixture::new()?;
    let origin = fixture.origin_repository()?;
    assert_eq!(ref_tip(&origin, "refs/heads/feature-new"), None);

    let created = render_at(&fixture.client, ["stream", "create", "feature-new"]);
    assert_eq!(
        created.exit_code,
        SUCCESS_EXIT_CODE,
        "named stream create failed: {}",
        combined_output(&created)
    );
    fs::write(fixture.client.join("tracked.txt"), b"feature-new tip\n")?;
    let submitted = render_at(
        &fixture.client,
        ["submit", "-d", "create feature-new stream"],
    );
    assert_eq!(
        submitted.exit_code,
        SUCCESS_EXIT_CODE,
        "named stream submit failed: {}",
        combined_output(&submitted)
    );
    let stream_tip = ref_tip(
        &Repository::open(&fixture.client)?,
        "refs/sd/streams/feature-new",
    )
    .ok_or("named stream tip must exist")?;

    let first = render_at(&fixture.client, ["push", "feature-new", "-e", "none"]);
    assert_eq!(
        first.exit_code,
        SUCCESS_EXIT_CODE,
        "none lease must create an absent remote branch: {}",
        combined_output(&first)
    );
    assert_eq!(
        ref_tip(&origin, "refs/heads/feature-new"),
        Some(stream_tip),
        "none lease push must create origin/feature-new"
    );

    let second = render_at(&fixture.client, ["push", "feature-new", "-e", "none"]);
    assert_eq!(
        second.exit_code,
        1,
        "none lease must refuse an existing remote branch with runtime exit 1: {}",
        combined_output(&second)
    );
    assert_eq!(
        ref_tip(&origin, "refs/heads/feature-new"),
        Some(stream_tip),
        "existing none lease push must leave the remote unchanged"
    );
    Ok(())
}

#[test]
fn push_expected_binding_matches_and_refuses_drift_or_invalid() -> TestResult {
    let fixture = Fixture::new()?;
    let origin = fixture.origin_repository()?;
    let before_main = ref_tip(&origin, "refs/heads/main");
    let before_other = ref_tip(&origin, "refs/heads/other");

    let matching = render_at(&fixture.client, ["push", "-b", "origin/main"]);
    assert_eq!(
        matching.exit_code,
        SUCCESS_EXIT_CODE,
        "push matching default binding should succeed: {}",
        combined_output(&matching)
    );

    let drift = render_at(&fixture.client, ["push", "-b", "origin/other"]);
    assert_eq!(
        drift.exit_code,
        1,
        "push with a remote drift must fail with runtime exit 1 before pushing: {}",
        combined_output(&drift)
    );
    assert_eq!(
        (
            ref_tip(&origin, "refs/heads/main"),
            ref_tip(&origin, "refs/heads/other"),
        ),
        (before_main, before_other),
        "drift refusal must leave remotes unchanged"
    );

    let rebound = render_at(&fixture.client, ["stream", "bind", "origin/other"]);
    assert_eq!(
        rebound.exit_code,
        SUCCESS_EXIT_CODE,
        "stream rebind failed: {}",
        combined_output(&rebound)
    );
    let stale_binding = render_at(&fixture.client, ["push", "-b", "origin/main"]);
    assert_eq!(
        stale_binding.exit_code,
        1,
        "push with an outdated binding expectation must fail with runtime exit 1 before pushing: {}",
        combined_output(&stale_binding)
    );
    assert_eq!(
        (
            ref_tip(&origin, "refs/heads/main"),
            ref_tip(&origin, "refs/heads/other"),
        ),
        (before_main, before_other),
        "binding mismatch must leave remotes unchanged"
    );

    // A plain branch uses the bound remote. The error shows both full names.
    let plain_mismatch = render_at(&fixture.client, ["push", "-b", "main"]);
    let message = combined_output(&plain_mismatch);
    assert_eq!(plain_mismatch.exit_code, 1, "{message}");
    assert!(
        message.contains("origin/main") && message.contains("origin/other"),
        "{message}"
    );
    // `topic` is not a configured remote, so the whole value is the branch.
    let slash_branch = render_at(&fixture.client, ["push", "-b", "topic/other"]);
    let message = combined_output(&slash_branch);
    assert_eq!(slash_branch.exit_code, 1, "{message}");
    assert!(message.contains("origin/topic/other"), "{message}");
    assert_eq!(
        (
            ref_tip(&origin, "refs/heads/main"),
            ref_tip(&origin, "refs/heads/other"),
        ),
        (before_main, before_other),
        "a refused binding must leave remotes unchanged"
    );
    let plain = render_at(&fixture.client, ["push", "-b", "other", "-n"]);
    assert_eq!(
        plain.exit_code,
        SUCCESS_EXIT_CODE,
        "{}",
        combined_output(&plain)
    );

    let malformed = render_at(&fixture.client, ["push", "-b", "bad..name"]);
    assert_ne!(malformed.exit_code, SUCCESS_EXIT_CODE);
    Ok(())
}

#[test]
fn push_help_and_schema_expose_e_and_b_flags() -> TestResult {
    let fixture = Fixture::new()?;

    let help = render_at(&fixture.client, ["push", "-h"]);
    let help_text = format!("{}{}", help.stdout, help.stderr);
    assert_eq!(
        help.exit_code,
        SUCCESS_EXIT_CODE,
        "push help failed: {}",
        combined_output(&help)
    );
    assert!(
        help_text.contains("-e"),
        "push help must mention -e: {help_text}"
    );
    assert!(
        help_text.contains("-b"),
        "push help must mention -b: {help_text}"
    );

    let schema_output = render_at(&fixture.client, ["schema", "push"]);
    assert_eq!(
        schema_output.exit_code,
        SUCCESS_EXIT_CODE,
        "push schema failed: {}",
        combined_output(&schema_output)
    );
    let schema = parse_schema(&schema_output)?;
    let schema_text = serde_json::to_string(&schema)?;
    assert!(
        schema_text.contains("-e"),
        "push schema JSON must include -e: {schema_text}"
    );
    assert!(
        schema_text.contains("-b"),
        "push schema JSON must include -b: {schema_text}"
    );
    Ok(())
}
