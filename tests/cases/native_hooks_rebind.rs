use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use soda_rs::hook_protocol::lifecycle_hook_path;
use soda_rs::interlock::install_git_interlock;
use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::Output;
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

fn paths_equivalent(left: &std::path::Path, right: &std::path::Path) -> bool {
    if left == right {
        return true;
    }
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

struct Fixture {
    base: PathBuf,
    root: PathBuf,
    original: PathBuf,
    prior: PathBuf,
}

impl Fixture {
    fn new(legacy: bool) -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("Soda-Hook-Rebind-{}", Uuid::new_v4()));
        let fixture = Self {
            root: base.join("repo"),
            original: base.join("original"),
            prior: base.join("original").join(if legacy {
                " prior hooks"
            } else {
                "prior hooks"
            }),
            base,
        };
        let home = fixture.base.join("home");
        fs::create_dir_all(&home)?;
        fs::write(home.join("gitconfig"), "")?;
        let repository = Repository::init_opts(
            &fixture.root,
            RepositoryInitOptions::new().initial_head("main"),
        )?;
        let mut config = repository.config()?;
        config.set_str("user.name", "Soda hook fixture")?;
        config.set_str("user.email", "hook-fixture@example.invalid")?;
        config.set_bool("core.autocrlf", false)?;
        fs::write(fixture.root.join("tracked.txt"), "original\n")?;
        let mut index = repository.index()?;
        index.add_all(["tracked.txt"], IndexAddOption::DEFAULT, None)?;
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let signature = Signature::now("Soda hook fixture", "hook-fixture@example.invalid")?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Seed fixture",
            &tree,
            &[],
        )?;
        fixture.cli(&["init"])?;
        fixture.cli(&["change", "rebind"])?;
        fs::write(fixture.root.join("tracked.txt"), "changed\n")?;
        fixture.cli(&["assign", "-c", "rebind", "tracked.txt"])?;

        let original = Repository::init(&fixture.original)?;
        original.config()?.set_str(
            "core.hooksPath",
            if legacy {
                " prior hooks"
            } else {
                "prior hooks"
            },
        )?;
        fs::create_dir(&fixture.prior)?;
        fs::write(fixture.prior.join("probe"), "prior hook\n")?;
        install_git_interlock(&fixture.original)?;
        let mut metadata: Value = serde_json::from_slice(&fs::read(
            fixture.original.join(".sd").join("git-hooks-meta.json"),
        )?)?;
        if legacy {
            metadata
                .as_object_mut()
                .ok_or("metadata object")?
                .remove("repositoryRoot");
            metadata["resolvedHooksPath"] =
                json!(fixture.prior.to_string_lossy().replace('\\', "/"));
            sign(&mut metadata, true)?;
        }
        fixture.write_metadata(&metadata)?;
        fs::write(
            fixture.active_hooks_dir()?.join("prior.path"),
            format!("{}\n", fixture.prior.to_string_lossy().replace('\\', "/")),
        )?;
        Ok(fixture)
    }

    fn active_hooks_dir(&self) -> TestResult<PathBuf> {
        let managed_root = self.root.join(".sd").join("git-hooks");
        if let Ok(repository) = Repository::open(&self.root) {
            if let Ok(config) = repository.config() {
                if let Ok(configured) = config.get_string("core.hooksPath") {
                    let path = PathBuf::from(&configured);
                    let resolved = if path.is_absolute() {
                        path
                    } else {
                        self.root.join(path)
                    };
                    if resolved.is_dir() && resolved.starts_with(&managed_root) {
                        return Ok(resolved);
                    }
                }
            }
        }
        if let Ok(entries) = fs::read_dir(&managed_root) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with("gen-"))
                {
                    return Ok(entry.path());
                }
            }
        }
        Ok(managed_root)
    }

    fn metadata_path(&self) -> PathBuf {
        self.root.join(".sd").join("git-hooks-meta.json")
    }

    fn backup(&self) -> PathBuf {
        self.base.join("original-hooks.json")
    }

    fn write_metadata(&self, metadata: &Value) -> TestResult {
        fs::write(self.metadata_path(), serde_json::to_vec_pretty(metadata)?)?;
        Ok(())
    }

    fn output(&self, args: &[&str]) -> TestResult<Output> {
        let home = self.base.join("home");
        Ok(crate::support::native_cli::run_in_process_output(
            &self.root, &home, args,
        ))
    }

    fn cli(&self, args: &[&str]) -> TestResult<Value> {
        let output = self.output(args)?;
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        let response: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(response["ok"], true);
        Ok(response["data"].clone())
    }

    fn snapshot(&self) -> TestResult<Vec<Vec<u8>>> {
        let active_hooks = self.active_hooks_dir()?;
        let mut paths: Vec<PathBuf> = [
            ".git/HEAD",
            ".git/refs/heads/main",
            ".git/index",
            ".git/config",
            ".sd/worktrees/main/pending.json",
            ".sd/worktrees/main/state.json",
            "tracked.txt",
        ]
        .into_iter()
        .map(|path| self.root.join(path))
        .collect();
        for name in [
            "pre-commit",
            "reference-transaction",
            "pre-push",
            "prior.path",
        ] {
            paths.push(active_hooks.join(name));
        }
        paths
            .into_iter()
            .map(|path| {
                fs::read(&path)
                    .map_err(|error| format!("snapshot {}: {error}", path.display()).into())
            })
            .collect()
    }

    fn rejected(&self, backup: &str, expected: &str) -> TestResult {
        let before = self.snapshot()?;
        let metadata = fs::read(self.metadata_path())?;
        let output = self.output(&["hooks", "rebind", "-o", backup])?;
        assert_eq!(output.status.code(), Some(1));
        let response: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(response["ok"], false);
        assert!(
            response["error"]
                .as_str()
                .ok_or("error text")?
                .contains(expected),
            "{response}"
        );
        assert_eq!(self.snapshot()?, before);
        assert_eq!(fs::read(self.metadata_path())?, metadata);
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.base) {
            eprintln!(
                "failed to remove hook fixture {}: {error}",
                self.base.display()
            );
        }
    }
}

fn sign(metadata: &mut Value, legacy: bool) -> TestResult {
    let mut fields = [
        metadata["priorHooksPath"]
            .as_str()
            .ok_or("prior path")?
            .to_owned(),
        metadata["resolvedHooksPath"]
            .as_str()
            .ok_or("resolved path")?
            .to_owned(),
        metadata["scope"].as_str().ok_or("scope")?.to_owned(),
        metadata["generation"].to_string(),
        metadata["capturedAt"]
            .as_str()
            .ok_or("capture time")?
            .to_owned(),
        metadata["currentConfig"]
            .as_str()
            .ok_or("configuration")?
            .to_owned(),
    ];
    if !legacy {
        fields[1] = fields[1].replace('\\', "/");
    }
    let mut text = fields.join("\0");
    if !legacy {
        text.push('\0');
    }
    metadata["restorationToken"] = json!(Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>());
    Ok(())
}

#[test]
fn rebind_preserves_authenticated_native_and_legacy_prior_hooks_then_allows_submit() -> TestResult {
    for legacy in [true, false] {
        let fixture = Fixture::new(legacy)?;
        let blocked = fixture.output(&["submit", "-c", "rebind", "-d", "Before recovery"])?;
        let error: Value = serde_json::from_slice(&blocked.stdout)?;
        assert_eq!(blocked.status.code(), Some(1));
        let expected_submit_error = if legacy {
            "legacy Git interlock provenance format is unsupported"
        } else {
            "invalid Git interlock provenance"
        };
        assert!(
            error["error"]
                .as_str()
                .ok_or("submit error")?
                .contains(expected_submit_error),
            "{error}"
        );
        let before = fixture.snapshot()?;
        let original = fs::read(fixture.metadata_path())?;
        let source = fs::read(fixture.original.join(".sd").join("git-hooks-meta.json"))?;
        let backup = fixture.backup();
        let result = fixture.cli(&[
            "hooks",
            "rebind",
            "-o",
            backup.to_str().ok_or("backup path")?,
        ])?;
        assert_eq!(result["action"], "rebind");
        assert_eq!(result["generation"], 2);
        assert_eq!(fs::read(&backup)?, original);
        assert_eq!(fixture.snapshot()?, before);
        assert_eq!(
            fs::read(fixture.original.join(".sd").join("git-hooks-meta.json"))?,
            source
        );
        let rebound: Value = serde_json::from_slice(&fs::read(fixture.metadata_path())?)?;
        let rebound_root = PathBuf::from(rebound["repositoryRoot"].as_str().ok_or("root")?);
        assert!(
            paths_equivalent(&rebound_root, &fixture.root),
            "rebound root mismatch: observed={}, expected={}",
            rebound_root.display(),
            fixture.root.display()
        );
        let probe_path = lifecycle_hook_path(&fixture.root, "probe")?.ok_or("probe hook path")?;
        assert!(
            paths_equivalent(&probe_path, &fixture.prior.join("probe")),
            "probe hook path mismatch: observed={}, expected={}",
            probe_path.display(),
            fixture.prior.join("probe").display()
        );
        assert_eq!(fixture.cli(&["hooks", "status"])?["protected"], true);
        let submitted = fixture.cli(&[
            "submit",
            "-c",
            "rebind",
            "-d",
            "After authenticated recovery",
        ])?;
        assert_eq!(
            submitted[0]["commit"],
            Repository::open(&fixture.root)?
                .head()?
                .target()
                .ok_or("submitted HEAD")?
                .to_string(),
        );
    }
    Ok(())
}

#[test]
fn invalid_tokens_and_ambiguous_legacy_roots_keep_the_original_state() -> TestResult {
    for ambiguous in [false, true] {
        let fixture = Fixture::new(true)?;
        let mut metadata: Value = serde_json::from_slice(&fs::read(fixture.metadata_path())?)?;
        if ambiguous {
            metadata["currentConfig"] = json!(".sd/git-hooks");
            sign(&mut metadata, true)?;
        } else {
            metadata["restorationToken"] = json!("invalid");
        }
        fixture.write_metadata(&metadata)?;
        fixture.rejected(
            fixture.backup().to_str().ok_or("backup path")?,
            if ambiguous {
                "absolute captured"
            } else {
                "invalid Git interlock provenance"
            },
        )?;
    }
    Ok(())
}

#[test]
fn backup_overwrite_and_repository_outputs_keep_the_original_state() -> TestResult {
    let fixture = Fixture::new(true)?;
    fs::write(fixture.backup(), "existing backup\n")?;
    fixture.rejected(fixture.backup().to_str().ok_or("backup path")?, "backup")?;
    assert_eq!(fs::read(fixture.backup())?, b"existing backup\n");
    for root in [&fixture.root, &fixture.original] {
        fixture.rejected(
            root.join("backup.json").to_str().ok_or("output path")?,
            "outside",
        )?;
    }
    Ok(())
}

#[test]
fn unmanaged_or_disabled_hooks_keep_the_original_state() -> TestResult {
    for disabled in [false, true] {
        let fixture = Fixture::new(true)?;
        if disabled {
            fs::write(
                fixture
                    .root
                    .join(".sd")
                    .join("git-hooks")
                    .join(".developer-disabled"),
                "fixture\n",
            )?;
        } else {
            Repository::open(&fixture.root)?
                .config()?
                .set_str("core.hooksPath", "custom-hooks")?;
        }
        fixture.rejected(
            fixture.backup().to_str().ok_or("backup path")?,
            "healthy enabled",
        )?;
    }
    Ok(())
}

#[test]
fn mismatched_prior_pointer_and_generation_overflow_keep_the_original_state() -> TestResult {
    for overflow in [false, true] {
        let fixture = Fixture::new(true)?;
        if overflow {
            let mut metadata: Value = serde_json::from_slice(&fs::read(fixture.metadata_path())?)?;
            metadata["generation"] = json!(u64::MAX);
            sign(&mut metadata, true)?;
            fixture.write_metadata(&metadata)?;
        } else {
            fs::write(
                fixture.active_hooks_dir()?.join("prior.path"),
                "different-hooks\n",
            )?;
        }
        fixture.rejected(
            fixture.backup().to_str().ok_or("backup path")?,
            if overflow {
                "generation overflow"
            } else {
                "prior-hook pointer"
            },
        )?;
    }
    Ok(())
}

#[test]
fn empty_prior_setting_keeps_the_current_default_hook_policy() -> TestResult {
    let fixture = Fixture::new(true)?;
    let mut metadata: Value = serde_json::from_slice(&fs::read(fixture.metadata_path())?)?;
    metadata["priorHooksPath"] = json!("");
    metadata["resolvedHooksPath"] = json!(fixture.original.to_string_lossy().replace('\\', "/"));
    sign(&mut metadata, true)?;
    fixture.write_metadata(&metadata)?;
    fs::remove_file(fixture.active_hooks_dir()?.join("prior.path"))?;
    let probe = fixture.root.join(".git").join("hooks").join("probe");
    fs::write(&probe, "current default hook\n")?;
    let original = fs::read(fixture.metadata_path())?;
    fixture.cli(&[
        "hooks",
        "rebind",
        "-o",
        fixture.backup().to_str().ok_or("backup path")?,
    ])?;
    assert_eq!(fs::read(fixture.backup())?, original);
    let resolved_probe = lifecycle_hook_path(&fixture.root, "probe")?.ok_or("probe hook path")?;
    assert!(
        paths_equivalent(&resolved_probe, &probe),
        "probe hook path mismatch: observed={}, expected={}",
        resolved_probe.display(),
        probe.display()
    );
    assert_eq!(fixture.cli(&["hooks", "status"])?["protected"], true);
    Ok(())
}

#[test]
fn authenticated_captured_path_aliases_keep_the_original_binding_and_prior_hooks() -> TestResult {
    for legacy in [true, false] {
        let fixture = Fixture::new(legacy)?;
        let mut metadata: Value = serde_json::from_slice(&fs::read(fixture.metadata_path())?)?;
        let gen_suffix = metadata["currentConfig"]
            .as_str()
            .and_then(|value| std::path::Path::new(value).file_name())
            .and_then(|name| name.to_str())
            .filter(|name| name.starts_with("gen-"))
            .map(|name| format!("/{name}"))
            .unwrap_or_default();
        metadata["currentConfig"] = json!(format!(
            "{}/.sd/unused/../git-hooks{gen_suffix}",
            fixture.original.to_string_lossy().replace('\\', "/"),
        ));
        sign(&mut metadata, legacy)?;
        fixture.write_metadata(&metadata)?;
        let result = fixture.cli(&[
            "hooks",
            "rebind",
            "-o",
            fixture.backup().to_str().ok_or("backup path")?,
        ])?;
        let previous_root = PathBuf::from(
            result["previousRepositoryRoot"]
                .as_str()
                .ok_or("original root")?,
        );
        assert!(
            paths_equivalent(&previous_root, &fixture.original),
            "previousRepositoryRoot mismatch: observed={}, expected={}",
            previous_root.display(),
            fixture.original.display()
        );
        let resolved_probe =
            lifecycle_hook_path(&fixture.root, "probe")?.ok_or("probe hook path")?;
        assert!(
            paths_equivalent(&resolved_probe, &fixture.prior.join("probe")),
            "probe hook path mismatch: observed={}, expected={}",
            resolved_probe.display(),
            fixture.prior.join("probe").display()
        );
    }
    Ok(())
}

#[test]
fn repeated_rebind_reports_the_current_binding_and_preserves_the_record() -> TestResult {
    let fixture = Fixture::new(true)?;
    fixture.cli(&[
        "hooks",
        "rebind",
        "-o",
        fixture.backup().to_str().ok_or("backup path")?,
    ])?;
    fixture.rejected(
        fixture.backup().to_str().ok_or("backup path")?,
        "already bound",
    )?;
    let metadata: Value = serde_json::from_slice(&fs::read(fixture.metadata_path())?)?;
    assert_eq!(metadata["generation"], 2);
    assert_eq!(fixture.cli(&["hooks", "status"])?["protected"], true);
    Ok(())
}
