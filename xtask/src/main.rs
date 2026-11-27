use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

mod capture;
mod catalogs;
mod ditl;
mod vcs;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(2) => ExitCode::from(2),
        Ok(_) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<i32> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask has no repository parent")?;
    let Some((command, rest)) = args.split_first() else {
        help();
        return Ok(0);
    };
    match command.as_str() {
        "ci" if rest.is_empty() => ci(root),
        "ci-lint" if rest.is_empty() => ci_lint(root),
        "ci-unit" if rest.is_empty() => ci_unit(root),
        "ci-integration" if rest.is_empty() => ci_integration(root),
        "check-catalogs" if rest.is_empty() => {
            let commands = catalogs::check(root)?;
            println!("Validated {commands} native command contracts.");
            Ok(0)
        }
        "check-test-targets" if rest.is_empty() => {
            let _ = check_test_targets(root)?;
            println!("Validated workspace integration-test targets.");
            Ok(0)
        }
        "capture-cli-reference" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&capture::run(root, rest)?)?
            );
            Ok(0)
        }
        "ditl" => {
            let (report, code) = ditl::run(root, rest)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(code)
        }
        "vcs-mode" => {
            let (report, code) = vcs::run(root, rest)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(i32::from(code))
        }
        "-h" | "--help" | "help" if rest.is_empty() => {
            help();
            Ok(0)
        }
        _ => Err(format!("unknown command or arguments: {}", args.join(" ")).into()),
    }
}

fn help() {
    println!(
        "Usage: cargo xtask <command>\n\n  ci    Run all native Rust CI checks\n  ci-lint    Run Rust formatting, Clippy, catalogs, test-target guard, and soda-lints\n  ci-unit    Run workspace Rust unit tests\n  ci-integration    Run workspace Rust integration tests\n  check-catalogs    Validate the native schema and command contracts\n  check-test-targets    Reject direct workspace integration-test targets\n  capture-cli-reference <reference-executable> --write [--reference-arg <arg>] [--output <json>]\n  ditl --left <sd-binary> --right <sd-binary> [--gaps <json>]\n  vcs-mode [--cwd <path>] [--sd <native-sd>]"
    );
}

fn validate_test_targets(metadata: &serde_json::Value) -> std::result::Result<(), String> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or_else(|| "cargo metadata missing packages".to_string())?;
    let approved = [
        ("soda-rs", "integration"),
        ("soda-lints", "integration"),
        ("soda-windows", "integration"),
        ("git2", "integration"),
    ];

    for package in packages {
        let package_name = package["name"].as_str().unwrap_or("<unknown>");
        let test_targets: Vec<_> = package["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|target| {
                target["kind"]
                    .as_array()
                    .is_some_and(|kind| kind.iter().any(|value| value == "test"))
            })
            .collect();
        if test_targets.is_empty() {
            continue;
        }
        let approved_name = approved
            .iter()
            .find_map(|(name, target)| (*name == package_name).then_some(*target));
        let Some(approved_name) = approved_name else {
            return Err(format!(
                "workspace package {package_name} owns direct test targets outside an approved umbrella"
            ));
        };
        if test_targets.len() != 1 {
            return Err(format!(
                "workspace package {package_name} owns {} test targets; expected one {approved_name}",
                test_targets.len()
            ));
        }
        let target = test_targets[0];
        if target["name"].as_str() != Some(approved_name) {
            return Err(format!(
                "workspace package {package_name} test target must be named {approved_name}"
            ));
        }
        let src_path = target["src_path"].as_str().unwrap_or("");
        let normalized = src_path.replace('\\', "/");
        if !normalized.ends_with("/tests/integration.rs") {
            return Err(format!(
                "workspace package {package_name} test target must use tests/integration.rs"
            ));
        }
    }
    Ok(())
}

fn check_test_targets(root: &Path) -> std::result::Result<PathBuf, Box<dyn std::error::Error>> {
    let output = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(root)
        .output()?;
    if !output.status.success() {
        return Err(format!("cargo metadata failed: {}", output.status).into());
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    validate_test_targets(&metadata).map_err(std::io::Error::other)?;
    let target_dir = metadata["target_directory"]
        .as_str()
        .map(PathBuf::from)
        .ok_or("cargo metadata missing target_directory")?;

    let approved_roots = [
        (root.to_path_buf(), "soda-rs"),
        (root.join("tools").join("soda-lints"), "soda-lints"),
        (root.join("windows"), "soda-windows"),
        (root.join("vendor").join("git2"), "git2"),
    ];
    for (package_root, package_name) in approved_roots {
        let tests = package_root.join("tests");
        let mut direct_rs = std::fs::read_dir(&tests)?
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let path = entry.path();
                (path.is_file() && path.extension().is_some_and(|ext| ext == "rs")).then(|| {
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string()
                })
            })
            .collect::<Vec<_>>();
        direct_rs.sort();
        if direct_rs != ["integration.rs"] {
            return Err(format!(
                "package {package_name} must own only tests/integration.rs; found {direct_rs:?}"
            )
            .into());
        }
    }

    let windows_tests = root.join("windows").join("tests");
    for entry in std::fs::read_dir(windows_tests)? {
        let path = entry?.path();
        if path.is_file()
            && path.extension().is_some_and(|ext| ext == "rs")
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("native_"))
        {
            let source = std::fs::read_to_string(&path)?;
            let test_count = source.matches("#[test]").count();
            let reservation_count = source.matches("ActiveDesktop::reserve").count();
            if test_count > 0 && reservation_count == 0 {
                return Err(format!(
                    "native GUI test file {} is missing ActiveDesktop::reserve serialization",
                    path.display()
                )
                .into());
            }
        }
    }
    Ok(target_dir)
}

fn available_cpus() -> usize {
    std::thread::available_parallelism()
        .map(|cpus| cpus.get())
        .unwrap_or(1)
}

fn ci_thread_counts(available_cpus: usize) -> (usize, usize) {
    // Measured on 2-CPU Windows (dpk_sidequest, 47 unit tests): 1t=66.0s, 2t=36.9s, 4t=34.2s, 6t=37.7s, 8t=40.3s.
    // Measured on 2-CPU Windows (native_branch_workflows, 18 integration tests): 1t=22.2s, 2t=13.7s, 4t=12.1s, 6t=12.2s.
    const MIN_CI_TEST_THREADS: usize = 4;
    // Measured on soda-rs --lib (22-CPU Windows): 4t=59.2s, 8t=42.1s, 12t=52.8s, 16t=57.5s.
    const MAX_UNIT_TEST_THREADS: usize = 8;
    // Measured on soda-rs --test integration (excl live): 8t=206.2s; 12t regresses above 200s.
    const MAX_INTEGRATION_TEST_THREADS: usize = 8;

    let threads = if available_cpus <= 1 {
        1
    } else {
        (available_cpus / 2).max(MIN_CI_TEST_THREADS)
    };
    (
        threads.min(MAX_UNIT_TEST_THREADS),
        threads.min(MAX_INTEGRATION_TEST_THREADS),
    )
}

fn owned_args(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn ci_commands() -> Vec<Vec<String>> {
    ci_commands_for_cpu_count(available_cpus())
}

fn ci_commands_for_cpu_count(available_cpus: usize) -> Vec<Vec<String>> {
    let (unit_threads, integration_threads) = ci_thread_counts(available_cpus);
    let mut commands: Vec<Vec<String>> = vec![
        owned_args(&["fmt", "--all", "--", "--check"]),
        owned_args(&[
            "clippy",
            "--no-deps",
            "--workspace",
            "--exclude",
            "git2",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ]),
        // Build all unit and integration test targets plus bin artifacts (sd, soda-lints) in one
        // unified workspace graph so feature resolution stays identical and cold-target xtask
        // process tests find target/debug/sd.exe before unit tests execute.
        owned_args(&[
            "test",
            "--workspace",
            "--lib",
            "--bins",
            "--test",
            "integration",
            "--no-run",
        ]),
        owned_args(&["test", "--workspace", "--lib", "--bins", "--no-fail-fast"]),
        owned_args(&[
            "test",
            "--workspace",
            "--test",
            "integration",
            "--no-fail-fast",
        ]),
    ];
    commands[3].extend([
        "--".to_owned(),
        "--test-threads".to_owned(),
        unit_threads.to_string(),
    ]);
    commands[4].extend([
        "--".to_owned(),
        "--test-threads".to_owned(),
        integration_threads.to_string(),
    ]);
    commands
}

fn ci_lint_commands() -> Vec<Vec<String>> {
    vec![
        owned_args(&["fmt", "--all", "--", "--check"]),
        owned_args(&[
            "clippy",
            "--no-deps",
            "--workspace",
            "--exclude",
            "git2",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ]),
        owned_args(&["build", "--package", "soda-lints", "--bin", "soda-lints"]),
    ]
}

fn ci_unit_commands_for_cpu_count(available_cpus: usize) -> Vec<Vec<String>> {
    let (unit_threads, _) = ci_thread_counts(available_cpus);
    vec![
        // xtask process tests launch target/debug/sd.exe directly on cold targets.
        owned_args(&["build", "--package", "soda-rs", "--bin", "sd"]),
        owned_args(&["test", "--workspace", "--lib", "--bins", "--no-run"]),
        vec![
            "test".to_owned(),
            "--workspace".to_owned(),
            "--lib".to_owned(),
            "--bins".to_owned(),
            "--no-fail-fast".to_owned(),
            "--".to_owned(),
            "--test-threads".to_owned(),
            unit_threads.to_string(),
        ],
    ]
}

fn ci_integration_commands_for_cpu_count(available_cpus: usize) -> Vec<Vec<String>> {
    let (_, integration_threads) = ci_thread_counts(available_cpus);
    vec![
        owned_args(&["test", "--workspace", "--test", "integration", "--no-run"]),
        vec![
            "test".to_owned(),
            "--workspace".to_owned(),
            "--test".to_owned(),
            "integration".to_owned(),
            "--no-fail-fast".to_owned(),
            "--".to_owned(),
            "--test-threads".to_owned(),
            integration_threads.to_string(),
        ],
    ]
}

fn run_cargo_commands(root: &Path, commands: &[Vec<String>]) -> Result<()> {
    let cargo = PathBuf::from("cargo");
    for args in commands {
        eprintln!("cargo {}", args.join(" "));
        let status = Command::new(&cargo).args(args).current_dir(root).status()?;
        if !status.success() {
            return Err(format!("cargo {} failed: {status}", args.join(" ")).into());
        }
    }
    Ok(())
}

fn run_soda_lints(root: &Path, target_dir: &Path) -> Result<()> {
    // Run the soda-lints binary directly instead of `cargo run --package soda-lints`,
    // which breaks workspace feature unification and recompiles soda-lints on cold targets (~12s).
    let soda_lints = soda_lints_binary(target_dir);
    for args in ci_soda_lints_commands() {
        eprintln!("{} {}", soda_lints.display(), args.join(" "));
        let status = Command::new(&soda_lints)
            .args(&args)
            .current_dir(root)
            .status()?;
        if !status.success() {
            return Err(format!("soda-lints {} failed: {status}", args.join(" ")).into());
        }
    }
    Ok(())
}

fn ci_soda_lints_commands() -> Vec<Vec<String>> {
    // Parse each workspace Rust file once across env, source, UI, and test-sleep lints.
    vec![vec![
        "check-ci",
        "src",
        "tests",
        "windows",
        "ui-contract",
        "xtask",
    ]]
    .into_iter()
    .map(|args| args.into_iter().map(str::to_owned).collect())
    .collect()
}

fn soda_lints_binary(target_dir: &Path) -> PathBuf {
    target_dir.join("debug").join(if cfg!(windows) {
        "soda-lints.exe"
    } else {
        "soda-lints"
    })
}

fn ci(root: &Path) -> Result<i32> {
    let target_dir = check_test_targets(root)?;
    catalogs::check(root)?;
    run_cargo_commands(root, &ci_commands())?;
    run_soda_lints(root, &target_dir)?;
    Ok(0)
}

fn ci_lint(root: &Path) -> Result<i32> {
    let target_dir = check_test_targets(root)?;
    catalogs::check(root)?;
    run_cargo_commands(root, &ci_lint_commands())?;
    run_soda_lints(root, &target_dir)?;
    Ok(0)
}

fn ci_unit(root: &Path) -> Result<i32> {
    let commands = ci_unit_commands_for_cpu_count(available_cpus());
    run_cargo_commands(root, &commands)?;
    Ok(0)
}

fn ci_integration(root: &Path) -> Result<i32> {
    let commands = ci_integration_commands_for_cpu_count(available_cpus());
    run_cargo_commands(root, &commands)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use tempfile::tempdir;

    #[test]
    fn quality_ci_rejects_warning() {
        let fixture = tempdir().expect("temporary warning fixture");
        fs::write(
            fixture.path().join("Cargo.toml"),
            "[package]\nname = \"lint-warning-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .expect("write warning fixture manifest");
        fs::create_dir(fixture.path().join("src"))
            .expect("create warning fixture source directory");
        fs::write(
            fixture.path().join("src").join("lib.rs"),
            "fn lint_probe() { let unused_probe = 1; }\n",
        )
        .expect("write warning fixture source");

        let cargo = PathBuf::from("cargo");
        let warning_status = Command::new(cargo)
            .arg("clippy")
            .arg("--manifest-path")
            .arg(fixture.path().join("Cargo.toml"))
            .arg("--target-dir")
            .arg(fixture.path().join("target"))
            .arg("--config")
            .arg("build.rustflags=[]")
            .arg("--")
            .arg("-D")
            .arg("warnings")
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env("CARGO_HOME", fixture.path())
            .status()
            .expect("run warning fixture");
        assert!(
            !warning_status.success(),
            "warning fixture must fail under -D warnings"
        );
    }

    #[test]
    fn ci_covers_workspace_and_native_semantic_gate() {
        let commands = super::ci_commands();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let cargo_config = fs::read_to_string(root.join(".cargo").join("config.toml"))
            .expect("repository Cargo config");
        assert!(
            !cargo_config
                .lines()
                .any(|line| line.trim_start().starts_with("rustflags")),
            "repository rustflags must not cap Clippy warnings"
        );
        let clippy = commands
            .iter()
            .find(|command| command.first().is_some_and(|arg| arg == "clippy"))
            .expect("CI owns a Clippy command");
        assert!(clippy.contains(&"--no-deps".to_owned()));
        assert!(clippy.contains(&"--exclude".to_owned()));
        assert!(clippy.contains(&"git2".to_owned()));
        assert!(clippy.contains(&"-D".to_owned()));
        assert!(clippy.contains(&"warnings".to_owned()));
        assert_eq!(commands[0], ["fmt", "--all", "--", "--check"]);
        assert_eq!(
            commands[2],
            [
                "test",
                "--workspace",
                "--lib",
                "--bins",
                "--test",
                "integration",
                "--no-run",
            ]
        );
        let lint_commands = super::ci_soda_lints_commands();
        assert_eq!(
            lint_commands,
            vec![vec![
                "check-ci",
                "src",
                "tests",
                "windows",
                "ui-contract",
                "xtask",
            ]]
        );
    }

    #[test]
    fn ci_rejects_direct_integration_test_targets() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let _ =
            super::check_test_targets(root).expect("workspace integration targets must be grouped");
    }

    #[test]
    fn ci_serializes_every_native_live_test() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let source = fs::read_to_string(
            root.join("tests")
                .join("cases")
                .join("review_native_live.rs"),
        )
        .expect("read native live integration tests");
        let mut missing = Vec::new();
        let lines = source.lines().collect::<Vec<_>>();
        let mut i = 0;
        while i < lines.len() {
            if lines[i].trim() == "#[test]" {
                let mut j = i + 1;
                while j < lines.len() && !lines[j].trim().starts_with("fn ") {
                    j += 1;
                }
                if j < lines.len() {
                    let name = lines[j]
                        .trim()
                        .strip_prefix("fn ")
                        .and_then(|rest| rest.split(['(', '<']).next())
                        .unwrap_or("<unknown>")
                        .to_owned();
                    let mut k = j + 1;
                    while k < lines.len() && lines[k].trim() != "#[test]" {
                        k += 1;
                    }
                    let block = lines[j..k].join("\n");
                    if !block.contains("ActiveDesktop::reserve") {
                        missing.push(name);
                    }
                    i = k;
                    continue;
                }
            }
            i += 1;
        }
        assert!(
            missing.is_empty(),
            "native live tests missing ActiveDesktop::reserve: {missing:?}"
        );
    }

    #[test]
    fn test_target_guard_accepts_approved_umbrella_shapes() {
        let metadata = serde_json::json!({
            "workspace_members": ["soda-rs"],
            "packages": [{
                "id": "soda-rs",
                "name": "soda-rs",
                "targets": [{
                    "kind": ["test"],
                    "name": "integration",
                    "src_path": "C:\\repo\\tests\\integration.rs"
                }]
            }]
        });
        assert_eq!(super::validate_test_targets(&metadata), Ok(()));
    }

    #[test]
    fn test_target_guard_rejects_direct_test_shapes() {
        let metadata = serde_json::json!({
            "workspace_members": ["soda-rs"],
            "packages": [{
                "id": "soda-rs",
                "name": "soda-rs",
                "targets": [
                    {
                        "kind": ["test"],
                        "name": "first",
                        "src_path": "C:\\repo\\tests\\first.rs"
                    },
                    {
                        "kind": ["test"],
                        "name": "second",
                        "src_path": "C:\\repo\\tests\\second.rs"
                    }
                ]
            }]
        });
        let error = super::validate_test_targets(&metadata).expect_err("direct targets must fail");
        assert!(error.contains("2 test targets"));
    }

    #[test]
    fn ci_caps_unit_tests_at_measured_thread_floor() {
        let actual =
            [1, 2, 3, 4, 15, 16, 32].map(|cpus| super::ci_commands_for_cpu_count(cpus)[3].clone());
        let expected = ["1", "4", "4", "4", "7", "8", "8"].map(|threads| {
            [
                "test",
                "--workspace",
                "--lib",
                "--bins",
                "--no-fail-fast",
                "--",
                "--test-threads",
                threads,
            ]
        });
        assert_eq!(actual, expected);
    }

    #[test]
    fn ci_uses_fixture_thread_cap_for_integration_buckets() {
        let commands = super::ci_commands_for_cpu_count(32);
        assert_eq!(commands[3].last().map(String::as_str), Some("8"));
        assert_eq!(
            commands[4],
            [
                "test",
                "--workspace",
                "--test",
                "integration",
                "--no-fail-fast",
                "--",
                "--test-threads",
                "8",
            ]
        );
    }

    #[test]
    fn ci_runs_the_test_sleep_source_lint() {
        let commands = super::ci_soda_lints_commands();
        let expected = [
            "check-ci",
            "src",
            "tests",
            "windows",
            "ui-contract",
            "xtask",
        ];
        let actual = commands
            .iter()
            .find(|command| command.iter().any(|arg| arg == "check-ci"));
        assert_eq!(
            actual.map(|command| command.iter().map(String::as_str).collect::<Vec<_>>()),
            Some(expected.to_vec())
        );
    }

    #[test]
    fn ci_split_subcommands_cover_full_ci_gates_and_workflow() {
        let lint = super::ci_lint_commands();
        let unit = super::ci_unit_commands_for_cpu_count(16);
        let integration = super::ci_integration_commands_for_cpu_count(16);
        let full = super::ci_commands_for_cpu_count(16);

        assert_eq!(lint[0], full[0], "ci-lint must run fmt check");
        assert_eq!(lint[1], full[1], "ci-lint must run workspace clippy");
        assert_eq!(
            lint[2],
            ["build", "--package", "soda-lints", "--bin", "soda-lints"]
        );
        assert_eq!(
            unit[0],
            ["build", "--package", "soda-rs", "--bin", "sd"],
            "ci-unit must build sd binary for cold-target xtask process tests"
        );
        assert_eq!(unit[2], full[3], "ci-unit must run workspace unit tests");
        assert_eq!(
            integration[1], full[4],
            "ci-integration must run workspace integration tests"
        );

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let workflow = fs::read_to_string(root.join(".github").join("workflows").join("ci.yml"))
            .expect("read CI workflow");
        assert!(
            workflow.contains("cargo xtask ci\n") || workflow.contains("cargo xtask ci\r\n"),
            "CI workflow must run unified `cargo xtask ci` in one job"
        );
    }

    #[test]
    fn windows_install_wrapper_targets_existing_build_install_script() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        for script in ["build.cmd", "test.cmd", "build-install.cmd", "install.cmd"] {
            assert!(
                root.join(script).is_file(),
                "expected root Windows script {script} to exist"
            );
        }
        let install_cmd =
            fs::read_to_string(root.join("install.cmd")).expect("read root install.cmd");
        assert!(
            install_cmd.contains("build-install.cmd"),
            "install.cmd must delegate to build-install.cmd, got: {install_cmd}"
        );
    }
}
