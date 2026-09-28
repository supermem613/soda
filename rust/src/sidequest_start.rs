use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::git_engine::GitRepository;
use crate::sidequest_registry::{
    mutate_global_sidequests, read_global_sidequests, sidequests_root, SidequestEntry,
};
use crate::stream::{register_sidequest_stream, DEFAULT_STREAM};
use crate::workspace::validate_changelist_name;
use crate::workspace_init::ensure_repo_identity;

#[derive(Debug)]
pub enum SidequestStartError {
    Invalid(String),
    Io { path: PathBuf, detail: String },
    Registry(String),
    Repository(String),
    Stream(String),
    Clock(String),
}

impl fmt::Display for SidequestStartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message)
            | Self::Registry(message)
            | Self::Repository(message)
            | Self::Stream(message)
            | Self::Clock(message) => formatter.write_str(message),
            Self::Io { path, detail } => write!(formatter, "{detail}: {}", path.display()),
        }
    }
}

impl std::error::Error for SidequestStartError {}

#[derive(Debug, Deserialize)]
struct StreamStateView {
    #[serde(default)]
    streams: BTreeMap<String, Value>,
    #[serde(default)]
    current: BTreeMap<String, String>,
}

pub fn run(
    args: &[String],
    repo_root: &Path,
    home_dir: &Path,
) -> Result<Value, SidequestStartError> {
    let name = match args {
        [verb, name] if verb == "start" => name,
        [verb] if verb == "start" => {
            return Err(SidequestStartError::Invalid(
                "usage: sidequest start <name>".to_owned(),
            ))
        }
        _ => {
            return Err(SidequestStartError::Invalid(
                "usage: sidequest start <name>".to_owned(),
            ))
        }
    };
    validate_changelist_name(name)
        .map_err(|error| SidequestStartError::Invalid(error.to_string()))?;
    if name == DEFAULT_STREAM {
        return Err(SidequestStartError::Invalid(
            "'default' is reserved; choose another sidequest name".to_owned(),
        ));
    }

    let timestamp = timestamp_now()?;
    let repository = GitRepository::discover(repo_root)
        .map_err(|error| SidequestStartError::Repository(error.to_string()))?;
    let origin_worktree = worktree_name(&repository)?;
    let origin_stream = read_origin_stream(repo_root, &origin_worktree)?;

    if stream_exists(repo_root, name)? {
        return Err(SidequestStartError::Invalid(format!(
            "stream {name} already exists"
        )));
    }
    let existing = read_global_sidequests(home_dir)
        .map_err(|error| SidequestStartError::Registry(error.to_string()))?;
    if existing.sidequests.contains_key(name) {
        return Err(SidequestStartError::Invalid(format!(
            "a sidequest named {name} already exists"
        )));
    }

    let worktree_path = sidequests_root(home_dir).join(name);
    if fs::symlink_metadata(&worktree_path).is_ok() {
        return Err(SidequestStartError::Invalid(format!(
            "sidequest path already exists: {}",
            worktree_path.display()
        )));
    }
    fs::create_dir_all(sidequests_root(home_dir)).map_err(|error| SidequestStartError::Io {
        path: sidequests_root(home_dir),
        detail: error.to_string(),
    })?;

    let base_sha = register_sidequest_stream(repo_root, name, &timestamp)
        .map_err(|error| SidequestStartError::Stream(error.to_string()))?;
    let target = Oid::from_str(&base_sha).map_err(|error| {
        SidequestStartError::Stream(format!(
            "stream {name} returned an invalid tip {base_sha}: {error}"
        ))
    })?;
    repository
        .worktree_add_detached(&worktree_path, target)
        .map_err(|error| SidequestStartError::Repository(error.to_string()))?;

    let repo_identity = ensure_repo_identity(repo_root)
        .map_err(|error| SidequestStartError::Repository(error.to_string()))?
        .into_inner();
    let entry = SidequestEntry {
        name: name.to_owned(),
        path: worktree_path.to_string_lossy().into_owned(),
        wt_name: name.to_owned(),
        origin_wt_name: origin_worktree,
        repo_root: repo_root.to_string_lossy().into_owned(),
        repo_identity: Some(repo_identity),
        stream: name.to_owned(),
        origin_stream: origin_stream.clone(),
        origin_ref: origin_ref(&repository, &origin_stream),
        base_sha: base_sha.clone(),
        owner: None,
        state: "active".to_owned(),
        created_at: timestamp,
        merged_commit: None,
        setup: None,
        metadata: None,
    };
    mutate_global_sidequests(home_dir, |registry| {
        registry.sidequests.insert(name.to_owned(), entry);
    })
    .map_err(|error| SidequestStartError::Registry(error.to_string()))?;

    Ok(json!([{
        "name": name,
        "path": worktree_path.to_string_lossy(),
        "stream": name,
        "state": "active",
        "baseSha": base_sha,
    }]))
}

fn stream_exists(repo_root: &Path, name: &str) -> Result<bool, SidequestStartError> {
    let path = repo_root.join(".sd").join("streams.json");
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(SidequestStartError::Io {
                path,
                detail: error.to_string(),
            })
        }
    };
    let state: StreamStateView = serde_json::from_str(&contents).map_err(|error| {
        SidequestStartError::Invalid(format!(
            "could not parse stream state {}: {error}",
            path.display()
        ))
    })?;
    Ok(state.streams.contains_key(name))
}

fn read_origin_stream(repo_root: &Path, worktree: &str) -> Result<String, SidequestStartError> {
    let path = repo_root.join(".sd").join("streams.json");
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DEFAULT_STREAM.to_owned())
        }
        Err(error) => {
            return Err(SidequestStartError::Io {
                path,
                detail: error.to_string(),
            })
        }
    };
    let state: StreamStateView = serde_json::from_str(&contents).map_err(|error| {
        SidequestStartError::Invalid(format!(
            "could not parse stream state {}: {error}",
            path.display()
        ))
    })?;
    Ok(state
        .current
        .get(worktree)
        .cloned()
        .unwrap_or_else(|| DEFAULT_STREAM.to_owned()))
}

fn worktree_name(repository: &GitRepository) -> Result<String, SidequestStartError> {
    let info = repository.info();
    if info.git_dir == info.common_git_dir {
        return Ok("main".to_owned());
    }
    info.git_dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            SidequestStartError::Repository("could not derive the current worktree name".to_owned())
        })
}

fn origin_ref(repository: &GitRepository, origin_stream: &str) -> String {
    if origin_stream != DEFAULT_STREAM {
        return format!("refs/sd/streams/{origin_stream}");
    }
    repository
        .info()
        .head_name
        .clone()
        .unwrap_or_else(|| format!("refs/sd/streams/{DEFAULT_STREAM}"))
}

fn timestamp_now() -> Result<String, SidequestStartError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SidequestStartError::Clock("system clock is before Unix epoch".to_owned()))?;
    let days = (elapsed.as_secs() / 86_400) as i64;
    let seconds = elapsed.as_secs() % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 {
        z / 146_097
    } else {
        (z - 146_096) / 146_097
    };
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = month_part + if month_part < 10 { 3 } else { -9 };
    let year = year + if month <= 2 { 1 } else { 0 };
    let hour = seconds / 3_600;
    let minute = (seconds % 3_600) / 60;
    let second = seconds % 60;
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use git2::{IndexAddOption, Repository, Signature};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        repo: PathBuf,
        home: PathBuf,
        head: String,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("soda-sidequest-start-{label}-{id}"));
            let repo = root.join("repo");
            let home = root.join("home");
            fs::create_dir_all(&repo).expect("repo directory");
            fs::create_dir_all(&home).expect("home directory");
            let repository = Repository::init(&repo).expect("git repository");
            fs::write(repo.join("README.md"), "initial\n").expect("file");
            let mut index = repository.index().expect("index");
            index
                .add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
                .expect("index file");
            let tree_id = index.write_tree().expect("tree");
            let tree = repository.find_tree(tree_id).expect("tree object");
            let signature = Signature::now("Soda Test", "soda-test@example.invalid").expect("sig");
            let commit = repository
                .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
                .expect("commit");
            Self {
                repo,
                home,
                head: commit.to_string(),
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.repo.parent().expect("fixture root"));
        }
    }

    fn args(name: &str) -> Vec<String> {
        vec!["start".to_owned(), name.to_owned()]
    }

    fn sample_entry(name: &str) -> SidequestEntry {
        SidequestEntry {
            name: name.to_owned(),
            path: format!(r"C:\sidequests\{name}"),
            wt_name: name.to_owned(),
            origin_wt_name: "main".to_owned(),
            repo_root: r"C:\repo".to_owned(),
            repo_identity: None,
            stream: name.to_owned(),
            origin_stream: DEFAULT_STREAM.to_owned(),
            origin_ref: "refs/heads/main".to_owned(),
            base_sha: "abc".to_owned(),
            owner: None,
            state: "active".to_owned(),
            created_at: "2026-09-27T00:00:00Z".to_owned(),
            merged_commit: None,
            setup: None,
            metadata: None,
        }
    }

    #[test]
    fn start_creates_detached_worktree_registry_entry_and_preserves_head() {
        let fixture = Fixture::new("success");
        let before = GitRepository::discover(&fixture.repo)
            .expect("discover")
            .info()
            .head
            .clone();
        let result = run(&args("alpha"), &fixture.repo, &fixture.home).expect("start");
        let after = GitRepository::discover(&fixture.repo)
            .expect("discover")
            .info()
            .head
            .clone();

        assert_eq!(before, after);
        assert_eq!(result[0]["name"], "alpha");
        assert_eq!(result[0]["stream"], "alpha");
        assert_eq!(result[0]["state"], "active");
        assert_eq!(result[0]["baseSha"], fixture.head);
        assert!(fixture
            .home
            .join(".sd")
            .join("sidequests")
            .join("alpha")
            .is_dir());
        let registry = read_global_sidequests(&fixture.home).expect("registry");
        let entry = &registry.sidequests["alpha"];
        assert_eq!(entry.base_sha, fixture.head);
        assert_eq!(entry.origin_stream, DEFAULT_STREAM);
        assert_eq!(entry.state, "active");
        assert!(entry.created_at.ends_with('Z'));
    }

    #[test]
    fn start_rejects_an_existing_global_sidequest_name() {
        let fixture = Fixture::new("duplicate");
        mutate_global_sidequests(&fixture.home, |registry| {
            registry
                .sidequests
                .insert("alpha".to_owned(), sample_entry("alpha"));
        })
        .expect("seed registry");

        let error = run(&args("alpha"), &fixture.repo, &fixture.home).expect_err("duplicate");
        assert!(error
            .to_string()
            .contains("sidequest named alpha already exists"));
        assert!(!error.to_string().starts_with("soda:"));
        assert!(!fixture
            .home
            .join(".sd")
            .join("sidequests")
            .join("alpha")
            .exists());
    }

    #[test]
    fn start_rejects_default_and_missing_names() {
        let fixture = Fixture::new("invalid");
        let default_error =
            run(&args(DEFAULT_STREAM), &fixture.repo, &fixture.home).expect_err("default");
        assert!(default_error.to_string().contains("'default' is reserved"));

        let missing_error =
            run(&["start".to_owned()], &fixture.repo, &fixture.home).expect_err("missing");
        assert!(missing_error
            .to_string()
            .contains("usage: sidequest start <name>"));
    }
}
