use git2::{Repository, RepositoryInitOptions};
use serde_json::Value;
use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct Fixture {
    directory: PathBuf,
    root: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let directory = std::env::temp_dir().join(format!("soda-submit-unborn-{}", Uuid::new_v4()));
        let root = directory.join("repo");
        let home = directory.join("home");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(&home)?;

        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(&root, &options)?;
        {
            let mut config = repository.config()?;
            config.set_str("user.name", "Soda Submit Test")?;
            config.set_str("user.email", "submit-test@example.invalid")?;
            config.set_bool("core.autocrlf", false)?;
        }

        fs::write(root.join(".gitignore"), b"target/\n")?;

        let fixture = Self {
            directory,
            root,
            home,
        };
        fixture.success(&["init"])?;
        Ok(fixture)
    }

    fn run(&self, args: &[&str]) -> TestResult<Output> {
        Ok(Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(args)
            .current_dir(&self.root)
            .arg("--home")
            .arg(&self.home)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.home)
            .env("GIT_CONFIG_GLOBAL", self.home.join("gitconfig"))
            .env("GIT_CONFIG_SYSTEM", self.home.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()?)
    }

    fn success(&self, args: &[&str]) -> TestResult<Value> {
        let output = self.run(args)?;
        assert!(
            output.status.success(),
            "{args:?}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(serde_json::from_slice(&output.stdout)?)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.directory) {
            eprintln!(
                "submit unborn fixture cleanup failed at {}: {error}",
                self.directory.display()
            );
        }
    }
}

#[test]
fn submit_creates_root_commit_and_allows_sidequest_start() -> TestResult {
    let fixture = Fixture::new()?;

    let repository = Repository::open(&fixture.root)?;
    assert!(
        repository.head().is_err(),
        "fixture must begin with an unborn HEAD"
    );

    let submit = fixture.run(&["submit", "-d", "Root"])?;
    let submit_json = serde_json::from_slice::<Value>(&submit.stdout);
    let submit_json_output = match &submit_json {
        Ok(value) => format!("{value:#}"),
        Err(error) => format!(
            "invalid JSON stdout: {error}; stdout: {}",
            String::from_utf8_lossy(&submit.stdout)
        ),
    };
    assert!(
        submit.status.success(),
        "sd submit -d Root must succeed; parsed JSON/error: {submit_json_output}; expected diagnostic: cannot list commits without a committed HEAD (UnbornHead)"
    );

    let repository = Repository::open(&fixture.root)?;
    let head = repository.head()?.peel_to_commit()?;
    assert_eq!(
        head.parent_count(),
        0,
        "submit must create a parentless root commit"
    );

    let mut revwalk = repository.revwalk()?;
    revwalk.push(head.id())?;
    assert_eq!(
        revwalk.count(),
        1,
        "the unborn repository must gain exactly one root commit"
    );

    let status = fixture.success(&["status"])?;
    assert_eq!(status["data"]["summary"]["stream"], "default");
    assert_eq!(status["data"]["summary"]["clean"], true);
    assert_eq!(
        status["data"]["files"].as_array().map(Vec::len),
        Some(0),
        "the default changelist must be drained after root submit"
    );

    let started = fixture.success(&["sidequest", "start", "root-submit", "-s", "off"])?;
    assert_eq!(started["data"][0]["stream"], "root-submit");
    assert_eq!(started["data"][0]["bootstrapStatus"], "skipped");

    Ok(())
}
