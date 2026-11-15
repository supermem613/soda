use git2::{ObjectType, Repository, RepositoryInitOptions, Signature};
use serde_json::{json, Value};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct Fixture {
    base: PathBuf,
    root: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
struct RefSnapshot {
    name: String,
    symbolic_target: Option<String>,
    target: Option<String>,
    peeled_commit: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct ProtectedState {
    head: String,
    refs: Vec<RefSnapshot>,
    index: Vec<u8>,
    tracked_txt: Vec<u8>,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("Soda-Describe-Revisions-{}", Uuid::new_v4()));
        fs::create_dir_all(&base)?;
        let fixture = Self {
            root: base.join("repo"),
            base,
        };
        fs::create_dir_all(&fixture.root)?;
        let home = fixture.base.join("home");
        fs::create_dir_all(&home)?;
        fs::write(home.join("gitconfig"), "")?;
        fs::write(fixture.root.join("tracked.txt"), "first revision\n")?;

        let repository = Repository::init_opts(
            &fixture.root,
            RepositoryInitOptions::new().initial_head("main"),
        )?;
        {
            let mut config = repository.config()?;
            config.set_str("user.name", "Soda describe fixture")?;
            config.set_str("user.email", "describe-fixture@example.invalid")?;
            config.set_bool("core.autocrlf", false)?;
        }
        let signature =
            Signature::now("Soda describe fixture", "describe-fixture@example.invalid")?;

        let mut index = repository.index()?;
        index.add_path(Path::new("tracked.txt"))?;
        index.write()?;
        let first_tree = repository.find_tree(index.write_tree()?)?;
        let first_oid = repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "first revision",
            &first_tree,
            &[],
        )?;
        let first_commit = repository.find_commit(first_oid)?;
        repository.branch("describe-target", &first_commit, false)?;
        let first_object = repository.find_object(first_oid, None)?;
        repository.tag_lightweight("describe-lightweight", &first_object, false)?;
        let annotated_tag_oid = repository.tag(
            "describe-annotated",
            &first_object,
            &signature,
            "annotated describe fixture tag",
            false,
        )?;

        fs::write(fixture.root.join("tracked.txt"), "second revision\n")?;
        index.add_path(Path::new("tracked.txt"))?;
        index.write()?;
        let second_tree = repository.find_tree(index.write_tree()?)?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "second revision",
            &second_tree,
            &[&first_commit],
        )?;

        fixture.cli(&["init"])?;

        let _ = annotated_tag_oid;
        Ok(fixture)
    }

    fn output(&self, args: &[&str]) -> TestResult<Output> {
        let home = self.base.join("home");
        Ok(Command::new(env!("CARGO_BIN_EXE_sd"))
            .current_dir(&self.root)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("LOCALAPPDATA", &home)
            .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
            .env("GIT_CONFIG_SYSTEM", home.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()?)
    }

    fn cli(&self, args: &[&str]) -> TestResult<Value> {
        let output = self.output(args)?;
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}\n{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        let response: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(response["ok"], true);
        Ok(response)
    }

    fn protected_state(&self) -> TestResult<ProtectedState> {
        let repository = Repository::open(&self.root)?;
        let head = repository.head()?.peel_to_commit()?.id().to_string();
        let mut refs = Vec::new();
        let head_ref = repository.find_reference("HEAD")?;
        refs.push(RefSnapshot {
            name: "HEAD".to_owned(),
            symbolic_target: head_ref.symbolic_target()?.map(str::to_owned),
            target: head_ref.target().map(|target| target.to_string()),
            peeled_commit: Some(head.clone()),
        });
        for name in [
            "refs/heads/main",
            "refs/heads/describe-target",
            "refs/tags/describe-lightweight",
            "refs/tags/describe-annotated",
        ] {
            let reference = repository.find_reference(name)?;
            let target = reference
                .target()
                .ok_or("fixture ref must have a direct target")?;
            let peeled_commit = reference.peel_to_commit()?.id().to_string();
            refs.push(RefSnapshot {
                name: name.to_owned(),
                symbolic_target: reference.symbolic_target()?.map(str::to_owned),
                target: Some(target.to_string()),
                peeled_commit: Some(peeled_commit),
            });
        }
        Ok(ProtectedState {
            head,
            refs,
            index: fs::read(repository.path().join("index"))?,
            tracked_txt: fs::read(self.root.join("tracked.txt"))?,
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn assert_describe_success(fixture: &Fixture, revision: &str, expected_commit: &str) -> TestResult {
    let output = fixture.output(&["describe", revision])?;
    assert_eq!(
        output.status.code(),
        Some(0),
        "native describe must resolve standard revisions"
    );
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(response["ok"], true);
    assert_eq!(response["command"], "describe");
    let data = response["data"]
        .as_array()
        .ok_or("describe data must be an array")?;
    assert_eq!(data.len(), 1);
    assert_eq!(data[0]["cl"], expected_commit);
    assert_eq!(data[0]["commit"], expected_commit);
    let body = data[0]["body"]
        .as_str()
        .ok_or("describe body must be a string")?;
    assert!(
        body.starts_with(&format!("commit {expected_commit}\n")),
        "describe body must start with the expected commit header"
    );
    Ok(())
}

fn assert_describe_rejects_non_commit(fixture: &Fixture, revision: &str) -> TestResult {
    let output = fixture.output(&["describe", revision])?;
    assert_eq!(output.status.code(), Some(1));
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(response["ok"], false);
    assert_eq!(response["command"], "describe");
    assert!(
        response
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|error| !error.is_empty()),
        "describe failure must include a nonempty top-level error"
    );
    Ok(())
}

#[test]
fn describe_resolves_standard_commitish_forms() -> TestResult {
    let fixture = Fixture::new()?;
    let repository = Repository::open(&fixture.root)?;
    let second_commit = repository.head()?.peel_to_commit()?;
    let second_oid = second_commit.id();
    let expected_head = second_oid.to_string();
    let first_oid = second_commit.parent_id(0)?;
    let expected_first = first_oid.to_string();
    let second_object = repository.find_object(second_oid, None)?;
    let abbreviation = second_object.short_id()?.as_str()?.to_owned();
    let annotated_tag_oid = repository
        .find_reference("refs/tags/describe-annotated")?
        .target()
        .ok_or("annotated tag ref must have a direct target")?
        .to_string();
    let tree = second_commit.tree()?;
    let tree_oid = tree.id().to_string();
    assert_eq!(
        repository.find_object(tree.id(), None)?.kind(),
        Some(ObjectType::Tree)
    );
    let blob_oid = tree.get_path(Path::new("tracked.txt"))?.id().to_string();
    assert_eq!(
        repository
            .find_object(tree.get_path(Path::new("tracked.txt"))?.id(), None)?
            .kind(),
        Some(ObjectType::Blob)
    );
    let protected = fixture.protected_state()?;
    assert_eq!(protected.head, expected_head);

    for (revision, expected_commit) in [
        ("HEAD", expected_head.as_str()),
        (expected_head.as_str(), expected_head.as_str()),
        (abbreviation.as_str(), expected_head.as_str()),
        ("main", expected_head.as_str()),
        ("describe-target", expected_first.as_str()),
        ("describe-lightweight", expected_first.as_str()),
        ("describe-annotated", expected_first.as_str()),
        (annotated_tag_oid.as_str(), expected_first.as_str()),
        ("HEAD~1", expected_first.as_str()),
        ("HEAD^", expected_first.as_str()),
    ] {
        assert_describe_success(&fixture, revision, expected_commit)?;
    }

    assert_describe_rejects_non_commit(&fixture, &tree_oid)?;
    assert_describe_rejects_non_commit(&fixture, &blob_oid)?;
    assert_describe_rejects_non_commit(&fixture, "HEAD:tracked.txt")?;
    assert_eq!(
        fixture.protected_state()?,
        protected,
        "describe must not mutate protected Git or worktree state"
    );
    Ok(())
}

#[test]
fn describe_returns_submitted_changelists_in_requested_order() -> TestResult {
    let fixture = Fixture::new()?;
    let repository = Repository::open(&fixture.root)?;
    let head = repository.head()?.peel_to_commit()?;
    let second = head.id().to_string();
    let first = head.parent_id(0)?.to_string();
    let output = fixture.output(&["describe", &second, &first, &second])?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    let records = response["data"].as_array().map(|records| {
        records
            .iter()
            .map(|record| json!({"cl": record["cl"], "commit": record["commit"]}))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        json!({
            "exitCode": output.status.code(),
            "ok": response["ok"],
            "command": response["command"],
            "records": records,
        }),
        json!({
            "exitCode": 0,
            "ok": true,
            "command": "describe",
            "records": [
                {"cl": second, "commit": second},
                {"cl": first, "commit": first},
                {"cl": second, "commit": second},
            ],
        }),
        "describe must return every submitted CL in input order, including repeated IDs"
    );
    Ok(())
}

#[test]
fn describe_accepts_end_of_options_before_or_between_changelists() -> TestResult {
    let fixture = Fixture::new()?;
    let repository = Repository::open(&fixture.root)?;
    let head = repository.head()?.peel_to_commit()?;
    let second = head.id().to_string();
    let first = head.parent_id(0)?.to_string();
    let mut observed = Vec::new();
    for args in [
        vec!["describe", "--", &second, &first],
        vec!["describe", &second, "--", &first],
    ] {
        let output = fixture.output(&args)?;
        let response: Value = serde_json::from_slice(&output.stdout)?;
        observed.push(json!({
            "exitCode": output.status.code(),
            "ok": response["ok"],
            "cls": response["data"].as_array().map(|records| {
                records.iter().map(|record| record["cl"].clone()).collect::<Vec<_>>()
            }),
        }));
    }
    let expected = json!({"exitCode": 0, "ok": true, "cls": [second, first]});
    assert_eq!(
        observed,
        vec![expected.clone(), expected],
        "the first -- must be syntax before or between submitted CL IDs"
    );
    Ok(())
}

#[test]
fn describe_reports_unknown_changelists_in_a_batch_as_command_errors() -> TestResult {
    let fixture = Fixture::new()?;
    let head = Repository::open(&fixture.root)?
        .head()?
        .peel_to_commit()?
        .id()
        .to_string();
    let output = fixture.output(&["describe", &head, "missing-submitted-cl", &head])?;
    let response: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        json!({
            "exitCode": output.status.code(),
            "ok": response["ok"],
            "command": response["command"],
            "error": response["error"],
        }),
        json!({
            "exitCode": 1,
            "ok": false,
            "command": "describe",
            "error": "soda: unknown changelist missing-submitted-cl",
        }),
        "a batch must report the actual unknown CL as a command error"
    );
    Ok(())
}

#[test]
fn describe_catalog_matches_submitted_changelist_command() -> TestResult {
    let fixture = Fixture::new()?;
    let help = fixture.output(&["help", "describe"])?;
    let help_text = String::from_utf8_lossy(&help.stderr);
    let direct_help = fixture.output(&["describe", "-h"])?;
    let schema_output = fixture.output(&["schema", "describe"])?;
    let schema: Value = serde_json::from_slice(&schema_output.stdout)?;
    let commands = schema["commands"]
        .as_array()
        .ok_or("schema commands must be an array")?;
    let describe = commands
        .iter()
        .find(|command| command["path"] == json!(["describe"]))
        .ok_or("schema must include the describe command")?;
    assert_eq!(
        json!({
            "helpExitCode": help.status.code(),
            "helpNamesSubmittedCls": help_text.contains("Describe one or more submitted changelists."),
            "helpShowsPluralUsage": help_text.contains("sd describe <cls...>"),
            "directHelpExitCode": direct_help.status.code(),
            "directHelp": String::from_utf8_lossy(&direct_help.stderr),
            "schemaExitCode": schema_output.status.code(),
            "usage": describe["usage"],
            "summary": describe["summary"],
            "description": describe["description"],
            "positionals": describe["input"]["positionals"],
            "arguments": describe["arguments"],
            "examples": describe["examples"],
        }),
        json!({
            "helpExitCode": 0,
            "helpNamesSubmittedCls": true,
            "helpShowsPluralUsage": true,
            "directHelpExitCode": 0,
            "directHelp": "Usage: sd describe [options] <cls...>\n\nDescribe one or more submitted changelists.\n\nOptions:\n  -h  display help for command\n",
            "schemaExitCode": 0,
            "usage": "describe <cls...>",
            "summary": "Describe one or more submitted changelists.",
            "description": "Describe one or more submitted changelists.",
            "positionals": [{"name": "cls", "required": true}],
            "arguments": [{"name": "cls", "summary": "Submitted changelist IDs to describe."}],
            "examples": ["describe <cl>"],
        }),
        "all describe metadata must expose the plural submitted CL contract"
    );
    Ok(())
}
