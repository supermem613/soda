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
    let threads = std::thread::available_parallelism()
        .map(|cpus| (cpus.get() / 2).max(1))
        .unwrap_or(1);
    let mut commands: Vec<Vec<String>> = vec![
        vec!["fmt", "--all", "--", "--check"],
        vec![
            "clippy",
            "--workspace",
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
            "check",
            "--baseline",
            "rust/soda-lints-baseline.tsv",
            "rust/src",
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
    let cargo = PathBuf::from(std::env::var_os("CARGO").ok_or("Cargo did not supply CARGO")?);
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
    #[test]
    fn ci_covers_workspace_and_native_semantic_baseline() {
        let commands = super::ci_commands();
        let cpus = std::thread::available_parallelism()
            .expect("available CPU count")
            .get();
        let threads = (cpus / 2).max(1).to_string();
        assert_eq!(commands[0], ["fmt", "--all", "--", "--check"]);
        assert_eq!(
            commands[2],
            [
                "test",
                "--workspace",
                "--no-fail-fast",
                "--",
                "--test-threads",
                &threads,
            ]
        );
        assert_eq!(
            commands[3],
            [
                "run",
                "--quiet",
                "--package",
                "soda-lints",
                "--",
                "check",
                "--baseline",
                "rust/soda-lints-baseline.tsv",
                "rust/src",
            ]
        );
    }
}
