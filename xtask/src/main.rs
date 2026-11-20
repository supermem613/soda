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
        "check-catalogs" if rest.is_empty() => {
            let commands = catalogs::check(root)?;
            println!("Validated {commands} native command contracts.");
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
        "Usage: cargo xtask <command>\n\n  ci    Run all native Rust CI checks\n  check-catalogs    Validate the native schema and command contracts\n  capture-cli-reference <reference-executable> --write [--reference-arg <arg>] [--output <json>]\n  ditl --left <sd-binary> --right <sd-binary> [--gaps <json>]\n  vcs-mode [--cwd <path>] [--sd <native-sd>]"
    );
}

fn ci_commands() -> Vec<Vec<String>> {
    let available_cpus = std::thread::available_parallelism()
        .map(|cpus| cpus.get())
        .unwrap_or(1);
    ci_commands_for_cpu_count(available_cpus)
}

fn ci_commands_for_cpu_count(available_cpus: usize) -> Vec<Vec<String>> {
    let threads = (available_cpus / 2).max(1);
    let mut commands: Vec<Vec<String>> = vec![
        vec!["fmt", "--all", "--", "--check"],
        vec![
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
        ],
        vec!["test", "--workspace", "--no-fail-fast"],
        vec![
            "run",
            "--quiet",
            "--package",
            "soda-lints",
            "--",
            "check-env",
            "src",
            "tests",
            "windows-ui",
            "xtask",
        ],
        vec![
            "run",
            "--quiet",
            "--package",
            "soda-lints",
            "--",
            "check",
            "src",
        ],
        vec![
            "run",
            "--quiet",
            "--package",
            "soda-lints",
            "--",
            "check",
            "windows-ui/src",
        ],
        vec![
            "run",
            "--quiet",
            "--package",
            "soda-lints",
            "--",
            "check-tests",
            "src",
            "tests",
            "windows-ui",
            "ui-contract",
            "xtask",
        ],
    ]
    .into_iter()
    .map(|args| args.into_iter().map(str::to_owned).collect())
    .collect();
    commands[2].extend([
        "--".to_owned(),
        "--test-threads".to_owned(),
        threads.to_string(),
    ]);
    commands
}

fn ci(root: &Path) -> Result<i32> {
    catalogs::check(root)?;
    let cargo = PathBuf::from("cargo");
    for args in ci_commands() {
        eprintln!("cargo {}", args.join(" "));
        let status = Command::new(&cargo)
            .args(&args)
            .current_dir(root)
            .status()?;
        if !status.success() {
            return Err(format!("cargo {} failed: {status}", args.join(" ")).into());
        }
    }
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
            commands[3],
            [
                "run",
                "--quiet",
                "--package",
                "soda-lints",
                "--",
                "check-env",
                "src",
                "tests",
                "windows-ui",
                "xtask",
            ]
        );
        assert_eq!(
            commands[4],
            [
                "run",
                "--quiet",
                "--package",
                "soda-lints",
                "--",
                "check",
                "src",
            ]
        );
        assert_eq!(
            commands[5],
            [
                "run",
                "--quiet",
                "--package",
                "soda-lints",
                "--",
                "check",
                "windows-ui/src",
            ]
        );
    }

    #[test]
    fn ci_uses_half_available_cpus_for_test_threads() {
        let actual =
            [1, 2, 3, 4, 15, 16, 32].map(|cpus| super::ci_commands_for_cpu_count(cpus)[2].clone());
        // CI uses half the logical CPUs, rounded down, with at least one worker.
        let expected = ["1", "1", "1", "2", "7", "8", "16"].map(|threads| {
            [
                "test",
                "--workspace",
                "--no-fail-fast",
                "--",
                "--test-threads",
                threads,
            ]
        });
        assert_eq!(actual, expected);
    }

    #[test]
    fn ci_runs_the_test_sleep_source_lint() {
        let commands = super::ci_commands();
        let expected = [
            "run",
            "--quiet",
            "--package",
            "soda-lints",
            "--",
            "check-tests",
            "src",
            "tests",
            "windows-ui",
            "ui-contract",
            "xtask",
        ];
        let actual = commands
            .iter()
            .find(|command| command.iter().any(|arg| arg == "check-tests"));
        assert_eq!(
            actual.map(|command| command.iter().map(String::as_str).collect::<Vec<_>>()),
            Some(expected.to_vec())
        );
    }
}
