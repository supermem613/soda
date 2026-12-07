use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path};
use std::process::{Command, Output};

use serde_json::{json, Value};

const REGISTRY: &str = "golden_paths.json";
const ORACLE: &str = "tests/support/oracle.rs";
const SUITE_FILTERS: [(&str, &str); 2] = [
    ("tests/cases/golden_e2e_and_fuzz.rs", "golden_e2e_and_fuzz"),
    (
        "tests/cases/golden_oracle_harness.rs",
        "golden_oracle_harness",
    ),
];

#[derive(Debug)]
struct GoldenRegistry {
    version: u64,
    core_paths: Vec<String>,
    guard_paths: Vec<String>,
    paths: Vec<GoldenPath>,
}

#[derive(Debug)]
struct GoldenPath {
    id: String,
    name: String,
    commands: Vec<String>,
    mutated_state: Vec<String>,
    owner_files: Vec<String>,
    drift_watch_files: Vec<String>,
    entry_points: Vec<String>,
    spec_module: String,
    spec_filter: String,
    e2e_filter: String,
    fuzz_filter: String,
}

impl GoldenPath {
    fn entries(&self) -> impl Iterator<Item = &String> {
        self.owner_files
            .iter()
            .chain(&self.drift_watch_files)
            .chain(&self.entry_points)
            .chain(std::iter::once(&self.spec_module))
    }

    fn filters(&self) -> [&str; 3] {
        [&self.spec_filter, &self.e2e_filter, &self.fuzz_filter]
    }
}

fn invalid_registry(problem: &str, fix: &str) -> String {
    format!("{REGISTRY}: {problem}. Fix: {fix}")
}

fn load_registry(root: &Path) -> Result<GoldenRegistry, String> {
    let text = fs::read_to_string(root.join(REGISTRY)).map_err(|error| {
        invalid_registry(
            &error.to_string(),
            "restore the readable repository registry",
        )
    })?;
    let value = serde_json::from_str(&text)
        .map_err(|error| invalid_registry(&error.to_string(), "correct the JSON syntax"))?;
    parse_registry(root, &value)
}

fn parse_registry(root: &Path, value: &Value) -> Result<GoldenRegistry, String> {
    let version = value["version"].as_u64().ok_or_else(|| {
        invalid_registry("missing or invalid version", "set version to the integer 1")
    })?;
    let paths = json_array(value, "paths", "registry")?
        .iter()
        .enumerate()
        .map(|(index, path)| parse_path(root, path, &format!("paths[{index}]")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(GoldenRegistry {
        version,
        core_paths: path_list(root, value, "core_paths", "registry")?,
        guard_paths: path_list(root, value, "guard_paths", "registry")?,
        paths,
    })
}

fn parse_path(root: &Path, value: &Value, location: &str) -> Result<GoldenPath, String> {
    Ok(GoldenPath {
        id: json_string(value, "id", location)?.into(),
        name: json_string(value, "name", location)?.into(),
        commands: string_list(value, "commands", location)?,
        mutated_state: string_list(value, "mutated_state", location)?,
        owner_files: path_list(root, value, "owner_files", location)?,
        drift_watch_files: path_list(root, value, "drift_watch_files", location)?,
        entry_points: path_list(root, value, "entry_points", location)?,
        spec_module: normalized_path(json_string(value, "spec_module", location)?),
        spec_filter: json_string(value, "spec_filter", location)?.into(),
        e2e_filter: json_string(value, "e2e_filter", location)?.into(),
        fuzz_filter: json_string(value, "fuzz_filter", location)?.into(),
    })
}

fn string_list(value: &Value, field: &str, location: &str) -> Result<Vec<String>, String> {
    json_array(value, field, location)?
        .iter()
        .map(|entry| {
            entry.as_str().map(str::to_owned).ok_or_else(|| {
                invalid_registry(
                    &format!("{location}.{field} contains a non-string entry"),
                    &format!("use only non-empty strings in {location}.{field}"),
                )
            })
        })
        .collect()
}

fn json_string<'a>(value: &'a Value, field: &str, location: &str) -> Result<&'a str, String> {
    value[field].as_str().ok_or_else(|| {
        invalid_registry(
            &format!("{location}.{field} is not a string"),
            &format!("set {location}.{field} to a string"),
        )
    })
}

fn json_array<'a>(value: &'a Value, field: &str, location: &str) -> Result<&'a [Value], String> {
    value[field].as_array().map(Vec::as_slice).ok_or_else(|| {
        invalid_registry(
            &format!("{location}.{field} is not an array"),
            &format!("set {location}.{field} to an array"),
        )
    })
}

fn path_list(
    root: &Path,
    value: &Value,
    field: &str,
    location: &str,
) -> Result<Vec<String>, String> {
    json_array(value, field, location)?
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(|path| registry_entry(root, path))
                .ok_or_else(|| {
                    invalid_registry(
                        &format!("{location}.{field} contains a non-string entry"),
                        &format!("use only relative path strings in {location}.{field}"),
                    )
                })
        })
        .collect()
}

fn normalized_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.trim_start_matches("./").to_owned()
}

fn is_relative_entry(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(':')
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn registry_entry(root: &Path, entry: &str) -> String {
    let mut entry = normalized_path(entry);
    if !entry.ends_with('/') && is_relative_entry(&entry) && root.join(&entry).is_dir() {
        entry.push('/');
    }
    entry
}

fn check_registry(root: &Path, registry: &GoldenRegistry) -> Result<(), String> {
    if registry.version != 1 {
        return Err(invalid_registry("unsupported version", "set version to 1"));
    }
    let expected_ids = BTreeSet::from(["P1", "P2", "P3", "P4", "P5", "P6", "P7", "P8"]);
    let actual_ids: BTreeSet<_> = registry.paths.iter().map(|path| path.id.as_str()).collect();
    if registry.paths.len() != expected_ids.len() || actual_ids != expected_ids {
        return Err(invalid_registry(
            "expected exactly eight unique IDs P1 through P8",
            "list each of P1 through P8 exactly once in paths",
        ));
    }
    let mut seen_commands = BTreeSet::new();
    for path in &registry.paths {
        let id = &path.id;
        for (field, empty) in [
            ("name", path.name.trim().is_empty()),
            (
                "commands",
                path.commands.is_empty() || path.commands.iter().any(|c| c.trim().is_empty()),
            ),
            (
                "mutated_state",
                path.mutated_state.is_empty()
                    || path.mutated_state.iter().any(|s| s.trim().is_empty()),
            ),
            ("entry_points", path.entry_points.is_empty()),
            ("owner_files", path.owner_files.is_empty()),
            ("drift_watch_files", path.drift_watch_files.is_empty()),
            ("spec_filter", path.spec_filter.trim().is_empty()),
            ("e2e_filter", path.e2e_filter.trim().is_empty()),
            ("fuzz_filter", path.fuzz_filter.trim().is_empty()),
        ] {
            if empty {
                return Err(invalid_registry(
                    &format!("{id} has an empty {field}"),
                    &format!("supply {field} for {id}"),
                ));
            }
        }
        for command in &path.commands {
            if !seen_commands.insert(command.as_str()) {
                return Err(invalid_registry(
                    &format!("duplicate command {command:?} in {id}"),
                    "assign each command to exactly one golden path",
                ));
            }
        }
        if path.spec_module.ends_with('/')
            || !is_relative_entry(&path.spec_module)
            || !root.join(&path.spec_module).is_file()
        {
            return Err(invalid_registry(
                &format!(
                    "{id} spec_module {:?} is not an existing file",
                    path.spec_module
                ),
                &format!("set {id}.spec_module to a repository-relative Rust spec file"),
            ));
        }
        for watched in &path.drift_watch_files {
            if !path.owner_files.contains(watched) {
                return Err(invalid_registry(
                    &format!("{id} watches {watched} without owning it"),
                    &format!("add {watched} to owner_files for {id}"),
                ));
            }
        }
    }
    for entry in registry
        .core_paths
        .iter()
        .chain(&registry.guard_paths)
        .chain(registry.paths.iter().flat_map(GoldenPath::entries))
    {
        let path = root.join(entry);
        if !is_relative_entry(entry) || (entry.ends_with('/') && !path.is_dir()) || !path.exists() {
            return Err(invalid_registry(
                &format!("{entry:?} is not an existing repository-relative entry"),
                &format!("replace {entry:?} with the correct relative file or directory"),
            ));
        }
    }
    Ok(())
}

fn matches_pattern(changed_rel: &str, entry: &str) -> bool {
    let changed_rel = normalized_path(changed_rel);
    let entry = normalized_path(entry);
    changed_rel.trim_end_matches('/') == entry.trim_end_matches('/')
        || (entry.ends_with('/') && changed_rel.starts_with(&entry))
}

fn matches_any<'a>(file: &str, entries: impl IntoIterator<Item = &'a String>) -> bool {
    entries
        .into_iter()
        .any(|entry| matches_pattern(file, entry))
}

fn normalized_changes(changed_files: &[String]) -> BTreeSet<String> {
    changed_files
        .iter()
        .map(|file| normalized_path(file))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum AffectedPlan {
    Skip {
        reason: &'static str,
    },
    Targeted {
        paths: Vec<String>,
        filters: Vec<String>,
    },
    FullRun {
        triggers: Vec<String>,
    },
}

impl AffectedPlan {
    fn summary(&self) -> Value {
        match self {
            Self::Skip { reason } => json!({ "mode": "skip", "reason": reason }),
            Self::Targeted { paths, filters } => {
                json!({ "mode": "targeted", "paths": paths, "filters": filters })
            }
            Self::FullRun { triggers } => json!({ "mode": "full-run", "triggers": triggers }),
        }
    }
}

fn plan_affected(registry: &GoldenRegistry, changed_files: &[String]) -> AffectedPlan {
    let changed = normalized_changes(changed_files);
    let triggers: Vec<_> = changed
        .iter()
        .filter(|file| {
            file.as_str() == REGISTRY
                || file.as_str() == ORACLE
                || matches_any(
                    file,
                    registry.core_paths.iter().chain(&registry.guard_paths),
                )
        })
        .cloned()
        .collect();
    if !triggers.is_empty() {
        return AffectedPlan::FullRun { triggers };
    }

    let mut filters: BTreeSet<_> = SUITE_FILTERS
        .into_iter()
        .filter_map(|(file, filter)| changed.contains(file).then_some(filter))
        .collect();
    let mut paths = Vec::new();
    for path in &registry.paths {
        if changed.iter().any(|file| matches_any(file, path.entries())) {
            paths.push(path.id.clone());
            filters.extend(path.filters());
        }
    }
    if filters.is_empty() {
        return AffectedPlan::Skip {
            reason: if changed.is_empty() {
                "no changed files"
            } else {
                "no golden paths affected"
            },
        };
    }
    paths.sort();
    AffectedPlan::Targeted {
        paths,
        filters: filters.into_iter().map(str::to_owned).collect(),
    }
}

fn check_drift_lock(
    registry: &GoldenRegistry,
    changed_files: &[String],
    protect_guards: bool,
) -> Result<(), Vec<String>> {
    let changed = normalized_changes(changed_files);
    let mut errors = Vec::new();
    for path in &registry.paths {
        let spec = path.spec_module.trim_end_matches('/');
        if !changed.contains(spec) {
            for file in changed
                .iter()
                .filter(|file| matches_any(file, &path.drift_watch_files))
            {
                errors.push(format!(
                    "{}: modified {file} without updating {spec}\nFix: update {spec} to keep the formal spec aligned with {file}, then run cargo xtask test-affected",
                    path.id
                ));
            }
        }
    }
    if protect_guards {
        for file in changed
            .iter()
            .filter(|file| matches_any(file, &registry.guard_paths))
        {
            errors.push(format!(
                "Modified protected guard file {file}\nFix: revert edits to protected guard file {file} or obtain explicit guard-change review before bypassing protection"
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[derive(Debug, Default)]
struct ChangeArgs<'a> {
    base: Option<&'a str>,
    files: Option<&'a str>,
    flag_set: bool,
}

fn parse_args<'a>(args: &'a [String], command: &str, flag: &str) -> Result<ChangeArgs<'a>, String> {
    let mut options = ChangeArgs::default();
    let invalid = |problem: &str| {
        format!("{problem}. Fix: use cargo xtask {command} [--base <ref>] [--files <csv>] [{flag}]")
    };
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--base" if options.base.is_none() => {
                options.base = Some(
                    args.next()
                        .filter(|value| !value.is_empty() && !value.starts_with('-'))
                        .ok_or_else(|| invalid("--base requires a Git ref"))?,
                );
            }
            "--files" if options.files.is_none() => {
                options.files = Some(
                    args.next()
                        .filter(|value| !value.starts_with("--"))
                        .ok_or_else(|| invalid("--files requires a comma-separated path list"))?,
                );
            }
            arg if arg == flag && !options.flag_set => options.flag_set = true,
            _ => return Err(invalid(&format!("unexpected or repeated argument {arg}"))),
        }
    }
    Ok(options)
}

fn changed_files(root: &Path, options: &ChangeArgs<'_>) -> Result<Vec<String>, String> {
    if let Some(files) = options.files {
        return Ok(files
            .split(',')
            .map(str::trim)
            .filter(|file| !file.is_empty())
            .map(normalized_path)
            .collect());
    }
    if let Some(base) = options.base {
        let diff = |range: String| {
            git_output(
                root,
                &["diff", "--name-only", "--no-renames", "-z", &range, "--"],
            )
        };
        let mut output = diff(format!("{base}...HEAD"))?;
        if !output.status.success() {
            output = diff(format!("{base}..HEAD"))?;
        }
        return Ok(git_paths(
            output,
            "fetch or supply an existing --base ref, or pass --files <csv>",
        )?
        .split_terminator('\0')
        .map(normalized_path)
        .collect());
    }
    let output = git_output(
        root,
        &[
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=all",
            "--find-renames",
        ],
    )?;
    parse_status(&git_paths(
        output,
        "run from a valid Git worktree or pass --files <csv>",
    )?)
}

fn git_output(root: &Path, args: &[&str]) -> Result<Output, String> {
    Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .map_err(|error| {
            format!(
                "could not run git: {error}. Fix: make Git available on PATH or pass --files <csv>"
            )
        })
}

fn git_paths(output: Output, fix: &str) -> Result<String, String> {
    if !output.status.success() {
        return Err(format!(
            "git failed ({}): {}. Fix: {fix}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| {
        format!(
            "Git returned a non-UTF-8 path: {error}. Fix: supply affected paths via --files <csv>"
        )
    })
}

fn parse_status(status: &str) -> Result<Vec<String>, String> {
    let malformed = "malformed Git porcelain status. Fix: update Git or pass --files <csv>";
    let mut files = Vec::new();
    let mut records = status.split_terminator('\0');
    while let Some(record) = records.next() {
        let codes = record.get(..2).ok_or(malformed)?;
        let path = record
            .get(2..)
            .and_then(|rest| rest.strip_prefix(' '))
            .ok_or(malformed)?;
        files.push(normalized_path(path));
        if codes.bytes().any(|code| matches!(code, b'R' | b'C')) {
            files.push(normalized_path(records.next().ok_or(malformed)?));
        }
    }
    Ok(files)
}

fn run_tests(root: &Path, args: &[&str]) -> Result<(), String> {
    let invocation = args.join(" ");
    let status = super::clean_cargo_command()
        .args(args)
        .current_dir(root)
        .status()
        .map_err(|error| {
            format!(
                "could not start cargo {invocation}: {error}. Fix: make Cargo available on PATH"
            )
        })?;
    if !status.success() {
        return Err(format!(
            "cargo {invocation} failed ({status}). Fix: correct the reported build or test failures, then rerun cargo xtask test-affected"
        ));
    }
    Ok(())
}

pub(super) fn run_test_affected(root: &Path, args: &[String]) -> Result<i32, String> {
    let options = parse_args(args, "test-affected", "--dry-run")?;
    let registry = load_registry(root)?;
    check_registry(root, &registry)?;
    let plan = plan_affected(&registry, &changed_files(root, &options)?);
    if options.flag_set {
        println!("{}", plan.summary());
        return Ok(0);
    }
    match plan {
        AffectedPlan::Skip { reason } => println!("Skipping tests: {reason}."),
        AffectedPlan::Targeted { filters, .. } => {
            let mut args = vec!["test", "--test", "integration", "--"];
            args.extend(filters.iter().map(String::as_str));
            run_tests(root, &args)?;
        }
        AffectedPlan::FullRun { .. } => {
            run_tests(root, &["test", "--workspace", "--lib"])?;
            run_tests(root, &["test", "--test", "integration"])?;
        }
    }
    Ok(0)
}

pub(super) fn run_check_golden_paths(root: &Path, args: &[String]) -> Result<i32, String> {
    let options = parse_args(args, "check-golden-paths", "--protect-guards")?;
    let registry = load_registry(root)?;
    check_drift_lock(&registry, &changed_files(root, &options)?, options.flag_set)
        .map_err(|errors| errors.join("\n"))?;
    check_registry(root, &registry)?;
    println!("Golden paths registry and drift lock passed.");
    Ok(0)
}

const CI_BYPASS_TOKENS: [&str; 8] = [
    "continue-on-error: true",
    "--no-verify",
    "|| true",
    "; true",
    "-- --skip",
    "SKIP_GOLDEN",
    "BYPASS_GOLDEN",
    "SODA_SKIP_LINTS",
];

const REQUIRED_GOLDEN_LINT_RULES: [&str; 6] = [
    "no-lint-suppression",
    "no-ignored-tests",
    "single-owner-pending-write",
    "single-owner-streams-schema",
    "single-owner-config-write",
    "single-owner-conflict-write",
];

fn check_no_bypass_tokens(path: &str, text: &str) -> std::result::Result<(), String> {
    for bypass in CI_BYPASS_TOKENS {
        if text.contains(bypass) {
            return Err(static_guard_error(
                path,
                &format!("no-ci-bypass token {bypass:?} is present"),
                &format!("remove {bypass:?} and keep CI and lint enforcement authoritative"),
            ));
        }
    }
    Ok(())
}

pub(crate) fn check_static_guards(root: &Path) -> std::result::Result<(), String> {
    let registry = load_registry(root)?;
    check_registry(root, &registry)?;

    for required in [
        ".github/workflows/ci.yml",
        "golden_paths.json",
        "xtask/src/golden.rs",
        "xtask/src/main.rs",
        "tools/soda-lints/src/main.rs",
        "tools/soda-lints/src/golden_guards.rs",
        "tools/soda-lints/src/test_sleep.rs",
    ] {
        if !registry.guard_paths.iter().any(|entry| entry == required) {
            return Err(static_guard_error(
                REGISTRY,
                &format!("missing required guard path {required:?}"),
                &format!("add {required:?} to golden_paths.json guard_paths"),
            ));
        }
    }

    let ci_text = read_static_guard(root, ".github/workflows/ci.yml")?;
    check_no_bypass_tokens(".github/workflows/ci.yml", &ci_text)?;

    for (job_name, marker) in [("windows", "\n  windows:"), ("linux", "\n  linux:")] {
        let job = ci_text
            .split_once(marker)
            .map(|(_, rest)| rest)
            .ok_or_else(|| {
                static_guard_error(
                    ".github/workflows/ci.yml",
                    &format!("missing {job_name} CI job"),
                    &format!("restore the top-level {job_name}: job"),
                )
            })?;
        let job = if job_name == "windows" {
            job.split_once("\n  linux:")
                .map(|(windows, _)| windows)
                .unwrap_or(job)
        } else {
            job
        };
        let has_xtask_ci = job.contains("cargo xtask ci") || job.contains("xtask.exe ci");
        if !has_xtask_ci {
            return Err(static_guard_error(
                ".github/workflows/ci.yml",
                &format!("{job_name} job does not invoke xtask CI"),
                &format!("add cargo xtask ci or xtask.exe ci to the {job_name} job"),
            ));
        }
        if !job.contains("check-golden-paths") || !job.contains("--protect-guards") {
            return Err(static_guard_error(
                ".github/workflows/ci.yml",
                &format!("{job_name} job omits protected check-golden-paths"),
                &format!(
                    "add cargo xtask check-golden-paths --protect-guards to the {job_name} job"
                ),
            ));
        }
    }

    let main_text = read_static_guard(root, "xtask/src/main.rs")?;
    check_no_bypass_tokens("xtask/src/main.rs", &main_text)?;
    if !main_text.contains("golden::check_static_guards(") {
        return Err(static_guard_error(
            "xtask/src/main.rs",
            "run_static_ci_gates omits golden::check_static_guards",
            "call golden::check_static_guards(root)? immediately after catalogs::check(root)?",
        ));
    }
    if !main_text.contains("run_soda_lints(") {
        return Err(static_guard_error(
            "xtask/src/main.rs",
            "xtask CI omits run_soda_lints",
            "restore the run_soda_lints(root, ...) CI gate",
        ));
    }
    if !((main_text.contains("-Dwarnings") || main_text.contains("-D warnings"))
        && main_text.contains("warnings"))
    {
        return Err(static_guard_error(
            "xtask/src/main.rs",
            "Clippy gate does not pass -D warnings",
            "set the Clippy warning policy to -Dwarnings or -D warnings",
        ));
    }

    let golden_guards_path = "tools/soda-lints/src/golden_guards.rs";
    let golden_guards_text = read_static_guard(root, golden_guards_path)?;
    check_no_bypass_tokens(golden_guards_path, &golden_guards_text)?;
    for rule in REQUIRED_GOLDEN_LINT_RULES {
        if !golden_guards_text.contains(&format!("\"{rule}\"")) {
            return Err(static_guard_error(
                golden_guards_path,
                &format!("required golden lint rule {rule:?} is missing"),
                &format!("restore rule {rule:?} in tools/soda-lints/src/golden_guards.rs"),
            ));
        }
    }
    let lints_main = read_static_guard(root, "tools/soda-lints/src/main.rs")?;
    check_no_bypass_tokens("tools/soda-lints/src/main.rs", &lints_main)?;
    if !lints_main.contains("mod golden_guards;") {
        return Err(static_guard_error(
            "tools/soda-lints/src/main.rs",
            "golden_guards module is not declared",
            "add mod golden_guards; to tools/soda-lints/src/main.rs",
        ));
    }
    if !lints_main.contains("golden_guards::lint(") {
        return Err(static_guard_error(
            "tools/soda-lints/src/main.rs",
            "golden_guards::lint is not invoked",
            "restore the golden_guards::lint(...) lint dispatch",
        ));
    }
    let test_sleep = read_static_guard(root, "tools/soda-lints/src/test_sleep.rs")?;
    check_no_bypass_tokens("tools/soda-lints/src/test_sleep.rs", &test_sleep)?;
    if !test_sleep.contains("golden_guards::lint(") {
        return Err(static_guard_error(
            "tools/soda-lints/src/test_sleep.rs",
            "golden_guards::lint is not invoked",
            "restore the golden_guards::lint(...) integration in test_sleep.rs",
        ));
    }

    Ok(())
}

fn static_guard_error(path: &str, problem: &str, fix: &str) -> String {
    format!("{path}: {problem}. Fix: {fix}")
}

fn read_static_guard(root: &Path, relative: &str) -> std::result::Result<String, String> {
    fs::read_to_string(root.join(relative)).map_err(|error| {
        static_guard_error(
            relative,
            &format!("could not read guarded file: {error}"),
            &format!("restore the readable repository file {relative}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_LAYOUT: AtomicU64 = AtomicU64::new(0);

    struct SyntheticLayout {
        root: PathBuf,
    }

    impl SyntheticLayout {
        fn write(&self, relative: &str, text: &str) {
            let path = self.root.join(relative);
            fs::create_dir_all(path.parent().expect("synthetic file has a parent"))
                .expect("create synthetic parent");
            fs::write(path, text).expect("write synthetic file");
        }
    }

    impl Drop for SyntheticLayout {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn synthetic_layout() -> SyntheticLayout {
        let id = NEXT_LAYOUT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "soda-xtask-static-guards-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create synthetic root");
        SyntheticLayout { root }
    }

    fn valid_ci() -> &'static str {
        "jobs:\n  windows:\n    steps:\n      - run: cargo xtask ci\n      - run: cargo xtask check-golden-paths --protect-guards --files \"\"\n  linux:\n    steps:\n      - run: cargo xtask ci\n      - run: cargo xtask check-golden-paths --protect-guards --base origin/main\n"
    }

    fn valid_layout() -> SyntheticLayout {
        let layout = synthetic_layout();
        fs::create_dir_all(layout.root.join("tests/cases"))
            .expect("create synthetic spec directory");
        fs::write(
            layout.root.join("tests/cases/static_guard_spec.rs"),
            "pub const STATIC_GUARD_SPEC: &str = \"valid\";\n",
        )
        .expect("write synthetic spec");

        let guard_paths = [
            "golden_paths.json",
            ".github/workflows/ci.yml",
            "xtask/src/golden.rs",
            "xtask/src/main.rs",
            "tools/soda-lints/src/main.rs",
            "tools/soda-lints/src/golden_guards.rs",
            "tools/soda-lints/src/test_sleep.rs",
        ];
        let paths = (1..=8)
            .map(|index| {
                json!({
                    "id": format!("P{index}"),
                    "name": format!("Synthetic golden path {index}"),
                    "commands": [format!("synthetic-{index}")],
                    "mutated_state": ["synthetic state"],
                    "owner_files": ["xtask/src/golden.rs"],
                    "drift_watch_files": ["xtask/src/golden.rs"],
                    "entry_points": ["xtask/src/golden.rs"],
                    "spec_module": "tests/cases/static_guard_spec.rs",
                    "spec_filter": "synthetic_spec",
                    "e2e_filter": "synthetic_e2e",
                    "fuzz_filter": "synthetic_fuzz"
                })
            })
            .collect::<Vec<_>>();
        let registry = json!({
            "version": 1,
            "core_paths": [],
            "guard_paths": guard_paths,
            "paths": paths
        });
        layout.write(
            "golden_paths.json",
            &serde_json::to_string_pretty(&registry).expect("serialize synthetic registry"),
        );
        layout.write(".github/workflows/ci.yml", valid_ci());
        layout.write(
            "xtask/src/golden.rs",
            "pub(crate) fn check_static_guards() {}\n",
        );
        layout.write(
            "xtask/src/main.rs",
            "fn run_static_ci_gates(root: &Path) {\n    catalogs::check(root)?;\n    golden::check_static_guards(root)?;\n    run_soda_lints(root)?;\n    let clippy = \"-Dwarnings warnings\";\n}\n",
        );
        layout.write(
            "tools/soda-lints/src/main.rs",
            "mod golden_guards;\ngolden_guards::lint(path, syntax);\n",
        );
        layout.write(
            "tools/soda-lints/src/golden_guards.rs",
            "pub(super) fn lint() {\n    let _ = [\n        super::diagnostic(\"no-lint-suppression\", \"msg\", span),\n        super::diagnostic(\"no-ignored-tests\", \"msg\", span),\n        super::diagnostic(\"single-owner-pending-write\", \"msg\", span),\n        super::diagnostic(\"single-owner-streams-schema\", \"msg\", span),\n        super::diagnostic(\"single-owner-config-write\", \"msg\", span),\n        super::diagnostic(\"single-owner-conflict-write\", \"msg\", span),\n    ];\n}\n",
        );
        layout.write(
            "tools/soda-lints/src/test_sleep.rs",
            "crate::golden_guards::lint(path, syntax);\n",
        );
        layout
    }

    fn assert_static_fix(layout: &SyntheticLayout) {
        let error = check_static_guards(&layout.root).expect_err("synthetic guard mutation");
        assert!(
            error.contains("Fix:"),
            "static guard error must name an exact fix: {error}"
        );
    }

    fn root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent")
    }

    fn registry() -> GoldenRegistry {
        load_registry(root()).expect("read golden registry")
    }

    fn files(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|path| (*path).to_owned()).collect()
    }

    #[test]
    fn validates_repository_registry() {
        check_registry(root(), &registry()).expect("validate repository registry");
    }

    #[test]
    fn static_guards_pass_on_valid_synthetic_layout() {
        let layout = valid_layout();
        check_static_guards(&layout.root).expect("valid synthetic static guards");
    }

    #[test]
    fn static_guards_pass_on_repository() {
        check_static_guards(root()).expect("repository static guards");
    }

    #[test]
    fn static_guards_reject_bypass_in_xtask_and_missing_lint_rules() {
        let layout = valid_layout();
        layout.write(
            "xtask/src/main.rs",
            "fn run_static_ci_gates(root: &Path) {\n    catalogs::check(root)?;\n    golden::check_static_guards(root)?;\n    run_soda_lints(root)?;\n    let clippy = \"-Dwarnings warnings SKIP_GOLDEN\";\n}\n",
        );
        assert_static_fix(&layout);

        let layout = valid_layout();
        layout.write(
            "tools/soda-lints/src/golden_guards.rs",
            "pub(super) fn lint() {\n    let _ = super::diagnostic(\"no-lint-suppression\", \"msg\", span);\n}\n",
        );
        assert_static_fix(&layout);
    }

    #[test]
    fn static_guards_reject_ci_bypass_tokens() {
        for bypass in ["continue-on-error: true", "|| true", "--no-verify"] {
            let layout = valid_layout();
            layout.write(
                ".github/workflows/ci.yml",
                &format!("{}\n{}", valid_ci(), bypass),
            );
            assert_static_fix(&layout);
        }
    }

    #[test]
    fn static_guards_reject_missing_ci_check() {
        let layout = valid_layout();
        layout.write(
            ".github/workflows/ci.yml",
            "jobs:\n  windows:\n    steps:\n      - run: cargo xtask ci\n  linux:\n    steps:\n      - run: cargo xtask ci\n",
        );
        assert_static_fix(&layout);
    }

    #[test]
    fn static_guards_reject_dropped_xtask_guards() {
        let layout = valid_layout();
        layout.write(
            "xtask/src/main.rs",
            "fn run_static_ci_gates(root: &Path) {\n    catalogs::check(root)?;\n    run_soda_lints(root)?;\n    let clippy = \"-Dwarnings warnings\";\n}\n",
        );
        assert_static_fix(&layout);

        let layout = valid_layout();
        layout.write(
            "xtask/src/main.rs",
            "fn run_static_ci_gates(root: &Path) {\n    catalogs::check(root)?;\n    golden::check_static_guards(root)?;\n    run_soda_lints(root)?;\n    let clippy = \"warnings\";\n}\n",
        );
        assert_static_fix(&layout);
    }

    #[test]
    fn static_guards_reject_dropped_soda_lint_dispatch() {
        let layout = valid_layout();
        layout.write("tools/soda-lints/src/main.rs", "mod golden_guards;\n");
        assert_static_fix(&layout);

        let layout = valid_layout();
        layout.write("tools/soda-lints/src/test_sleep.rs", "fn test_sleep() {}\n");
        assert_static_fix(&layout);
    }

    #[test]
    fn rejects_bad_versions_ids_and_watch_ownership() {
        let mut registry = registry();
        registry.version = 2;
        assert!(check_registry(root(), &registry)
            .expect_err("bad version")
            .contains("version"));
        registry.version = 1;
        registry.paths[0].id = "P2".into();
        assert!(check_registry(root(), &registry)
            .expect_err("duplicate ID")
            .contains("unique IDs"));
        registry.paths[0].id = "P1".into();
        registry.paths[0].drift_watch_files.push("README.md".into());
        assert!(check_registry(root(), &registry)
            .expect_err("unowned watch")
            .contains("add README.md to owner_files for P1"));
        registry.paths[0].drift_watch_files.pop();

        registry.paths[0].name = " ".into();
        assert!(check_registry(root(), &registry)
            .expect_err("empty name")
            .contains("empty name"));
        registry.paths[0].name = "Lifecycle".into();

        let original_cmd = registry.paths[0].commands[0].clone();
        registry.paths[1].commands.push(original_cmd);
        assert!(check_registry(root(), &registry)
            .expect_err("duplicate command")
            .contains("duplicate command"));
        registry.paths[1].commands.pop();

        registry.paths[0].mutated_state.clear();
        assert!(check_registry(root(), &registry)
            .expect_err("empty mutated_state")
            .contains("empty mutated_state"));
        registry.paths[0].mutated_state.push(".sd/".into());

        registry.paths[0].spec_module = "tests/cases".into();
        assert!(check_registry(root(), &registry)
            .expect_err("directory spec_module")
            .contains("not an existing file"));
    }

    #[test]
    fn skips_empty_and_unrelated_changes() {
        let registry = registry();
        for changed in [vec![], files(&["README.md"])] {
            assert!(matches!(
                plan_affected(&registry, &changed),
                AffectedPlan::Skip { .. }
            ));
        }
    }

    #[test]
    fn merge_only_targets_p4() {
        assert_eq!(
            plan_affected(&registry(), &files(&[r"src\ops\merge.rs"])),
            AffectedPlan::Targeted {
                paths: files(&["P4"]),
                filters: files(&[
                    "golden_e2e_and_fuzz::p4_e2e",
                    "golden_e2e_and_fuzz::p4_fuzz",
                    "golden_specs_p1_p4::p4_",
                ]),
            }
        );
    }

    #[test]
    fn unions_paths_filters_and_suite_changes() {
        let mut registry = registry();
        registry.paths[4].e2e_filter = registry.paths[3].e2e_filter.clone();
        let changed = files(&[
            "src/ops/stream.rs",
            "src/ops/merge.rs",
            "tests/cases/golden_oracle_harness.rs",
            "tests/cases/golden_e2e_and_fuzz.rs",
            "src/ops/stream.rs",
        ]);
        assert_eq!(
            plan_affected(&registry, &changed),
            AffectedPlan::Targeted {
                paths: files(&["P4", "P5"]),
                filters: files(&[
                    "golden_e2e_and_fuzz",
                    "golden_e2e_and_fuzz::p4_e2e",
                    "golden_e2e_and_fuzz::p4_fuzz",
                    "golden_e2e_and_fuzz::p5_fuzz",
                    "golden_oracle_harness",
                    "golden_specs_p1_p4::p4_",
                    "golden_specs_p5_p8::p5::",
                ]),
            }
        );
    }

    #[test]
    fn spec_edits_target_every_path_sharing_the_module() {
        let plan = plan_affected(&registry(), &files(&["tests/cases/golden_specs_p1_p4.rs"]));
        assert!(matches!(plan, AffectedPlan::Targeted { paths, filters }
            if paths == ["P1", "P2", "P3", "P4"] && filters.len() == 12));
    }

    #[test]
    fn full_run_triggers_take_priority() {
        let registry = registry();
        for trigger in ["src/lib.rs", "xtask/src/main.rs", REGISTRY, ORACLE] {
            assert_eq!(
                plan_affected(&registry, &files(&["src/ops/merge.rs", trigger])),
                AffectedPlan::FullRun {
                    triggers: files(&[trigger])
                }
            );
        }
    }

    #[test]
    fn matches_directories_at_component_boundaries() {
        let mut registry = registry();
        for directory in ["tools/soda-lints/src", "tools/soda-lints/src/"] {
            registry.guard_paths = vec![registry_entry(root(), directory)];
            let child = "tools/soda-lints/src/structure/rules.rs";
            assert_eq!(
                plan_affected(&registry, &files(&[child])),
                AffectedPlan::FullRun {
                    triggers: files(&[child])
                },
            );
            assert!(!matches_pattern(
                "tools/soda-lints/src_backup/lib.rs",
                &registry.guard_paths[0]
            ));
        }
        assert!(!matches_pattern("src/ops/merge.rs.bak", "src/ops/merge.rs"));
        assert!(!matches_pattern("src/ops/merge.rs/x", "src/ops/merge.rs"));
    }

    #[test]
    fn drift_lock_names_the_missing_spec_and_exact_fix() {
        let errors = check_drift_lock(&registry(), &files(&["src/ops/merge.rs"]), false)
            .expect_err("editing a watched file requires a spec change");
        assert_eq!(errors, [
            "P4: modified src/ops/merge.rs without updating tests/cases/golden_specs_p1_p4.rs\nFix: update tests/cases/golden_specs_p1_p4.rs to keep the formal spec aligned with src/ops/merge.rs, then run cargo xtask test-affected"
        ]);
    }

    #[test]
    fn drift_lock_passes_when_the_spec_is_changed() {
        assert_eq!(
            check_drift_lock(
                &registry(),
                &files(&["src/ops/merge.rs", r"tests\cases\golden_specs_p1_p4.rs",]),
                false
            ),
            Ok(())
        );
    }

    #[test]
    fn guard_protection_is_opt_in_and_names_the_exact_fix() {
        let registry = registry();
        let changed = files(&["xtask/src/main.rs"]);
        assert_eq!(check_drift_lock(&registry, &changed, false), Ok(()));
        assert_eq!(check_drift_lock(&registry, &changed, true).expect_err("protected guard"), [
            "Modified protected guard file xtask/src/main.rs\nFix: revert edits to protected guard file xtask/src/main.rs or obtain explicit guard-change review before bypassing protection"
        ]);
    }

    #[test]
    fn parses_status_renames_and_preserves_spaces_and_arrows() {
        assert_eq!(
            parse_status("R  new name.rs\0old name.rs\0?? dir\\file -> name.rs\0"),
            Ok(files(&[
                "new name.rs",
                "old name.rs",
                "dir/file -> name.rs"
            ]))
        );
        assert!(parse_status("R  new.rs\0").is_err());
    }

    #[test]
    fn explicit_files_override_base_and_allow_an_empty_list() {
        for (csv, expected) in [
            (
                r"src\ops\merge.rs, README.md",
                files(&["src/ops/merge.rs", "README.md"]),
            ),
            ("", vec![]),
        ] {
            let args = files(&["--base", "nonexistent", "--files", csv, "--dry-run"]);
            let options = parse_args(&args, "test-affected", "--dry-run").expect("parse args");
            assert!(options.flag_set);
            assert_eq!(changed_files(root(), &options), Ok(expected));
        }
        assert!(parse_args(
            &files(&["--base", "--dry-run"]),
            "test-affected",
            "--dry-run"
        )
        .is_err());
    }
}
