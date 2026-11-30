use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::Result;

struct Catalog {
    cli_version: String,
    commands: Vec<CommandPath>,
}

struct CommandPath {
    path: Vec<String>,
}

struct Case {
    group: String,
    args: Vec<String>,
    exit_code: i32,
    stdout: String,
    stderr: String,
}

impl Case {
    fn to_json(&self) -> Value {
        json!({
            "group": self.group,
            "args": self.args,
            "exitCode": self.exit_code,
            "stdout": self.stdout,
            "stderr": self.stderr,
        })
    }
}

fn parse_catalog(raw: &str) -> Result<Catalog> {
    let value: Value = serde_json::from_str(raw)?;
    let cli_version = value
        .get("cliVersion")
        .and_then(Value::as_str)
        .ok_or("reference schema missing `cliVersion`")?
        .to_owned();
    let commands = value
        .get("commands")
        .and_then(Value::as_array)
        .ok_or("reference schema missing `commands` array")?
        .iter()
        .map(|entry| {
            let path = entry
                .get("path")
                .and_then(Value::as_array)
                .ok_or("reference command missing `path` array")?
                .iter()
                .map(|part| {
                    part.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "non-string command path segment".into())
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(CommandPath { path })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Catalog {
        cli_version,
        commands,
    })
}

pub(crate) fn run(root: &Path, args: &[String]) -> Result<Value> {
    let Some((program, options)) = args.split_first() else {
        return Err("capture-cli-reference requires a reference executable and --write".into());
    };
    let program = PathBuf::from(program).canonicalize()?;
    let mut destination = root
        .join("tests")
        .join("fixtures")
        .join("cli-reference.json");
    let mut prefix = Vec::new();
    let mut write = false;
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--write" => write = true,
            "--reference-arg" => prefix.push(
                options
                    .next()
                    .ok_or("--reference-arg requires a value")?
                    .clone(),
            ),
            "--output" => {
                destination = PathBuf::from(options.next().ok_or("--output requires a path")?);
            }
            _ => return Err(format!("unknown capture option: {option}").into()),
        }
    }
    if !write {
        return Err("reference capture requires explicit --write".into());
    }
    let identity = identities(&program, &prefix)?;
    let schema = invoke(&program, &prefix, "schema", vec!["schema".into()])?;
    if schema.exit_code != 0 {
        return Err(format!(
            "reference schema failed: {}{}",
            schema.stdout, schema.stderr
        )
        .into());
    }
    let catalog = parse_catalog(&schema.stdout)?;
    let mut cases = Vec::new();
    let mut capture = |group, commands: &[&[&str]]| -> Result<()> {
        for args in commands {
            cases.push(invoke(
                &program,
                &prefix,
                group,
                args.iter().map(|arg| (*arg).to_owned()).collect(),
            )?);
        }
        Ok(())
    };
    capture(
        "arity",
        &[
            &["abort", "extra"],
            &["continue", "extra"],
            &["assign"],
            &["chunk"],
            &["doctor", "bogus"],
            &["dev", "bogus"],
            &["hooks", "bogus"],
            &["review", "bogus"],
            &["sidequest", "bogus"],
            &["status", "extra"],
        ],
    )?;
    capture(
        "global",
        &[
            &[],
            &["-h"],
            &["--help"],
            &["help"],
            &["help", "status"],
            &["help", "not-a-command"],
            &["status", "-h"],
            &["status", "--help"],
            &["schema", "--nope"],
            &["-ztag", "status"],
            &["-z", "-V"],
            &["-Z", "-V"],
            &["not-a-command"],
        ],
    )?;
    capture(
        "inventory",
        &[
            &["abort", "-h"],
            &["continue", "-h"],
            &["reopen"],
            &["reopen", "-h"],
        ],
    )?;
    capture(
        "schema",
        &[
            &["schema", "-s"],
            &["schema", "status"],
            &["schema", "shelf", "restore"],
        ],
    )?;
    cases.push(schema);
    for command in &catalog.commands {
        let mut args = command.path.clone();
        args.push("-h".into());
        cases.push(invoke(&program, &prefix, "help", args)?);
    }
    if identities(&program, &prefix)? != identity {
        return Err("reference executable or argument bundle changed during capture".into());
    }
    let case_count = cases.len();
    let case_values: Vec<Value> = cases.iter().map(Case::to_json).collect();
    let record = json!({
        "reference": {
            "capturedUnixMillis": SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
            "approvedBy": "Marcus Markiewicz",
            "provider": "explicit external CLI",
            "cliVersion": catalog.cli_version,
            "program": program,
            "arguments": prefix,
            "sourceFiles": identity,
            "refreshPolicy": "Explicit reviewed capture only. Tests never regenerate expectations.",
        },
        "cases": case_values,
    });
    fs::write(
        &destination,
        format!("{}\n", serde_json::to_string_pretty(&record)?),
    )?;
    Ok(json!({
        "destination": destination,
        "cases": case_count,
        "commands": catalog.commands.len(),
        "version": catalog.cli_version,
    }))
}

fn identities(program: &Path, prefix: &[String]) -> Result<BTreeMap<PathBuf, String>> {
    let mut files = BTreeMap::new();
    files.insert(program.to_path_buf(), fs::read(program)?);
    for argument in prefix {
        let path = Path::new(argument);
        if path.is_file() {
            let path = path.canonicalize()?;
            files.insert(path.clone(), fs::read(&path)?);
            if path.extension().is_some_and(|extension| extension == "js") {
                let parent = path
                    .parent()
                    .ok_or("reference script has no bundle directory")?;
                for entry in fs::read_dir(parent)? {
                    let path = entry?.path();
                    if path.extension().is_some_and(|extension| extension == "js") {
                        files.insert(path.clone(), fs::read(&path)?);
                    }
                }
            }
        }
    }
    Ok(files
        .into_iter()
        .map(|(path, bytes)| {
            let digest = Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            (path, digest)
        })
        .collect())
}

fn invoke(program: &Path, prefix: &[String], group: &str, args: Vec<String>) -> Result<Case> {
    let fixture = tempfile::Builder::new()
        .prefix("soda-cli-reference-")
        .tempdir()?;
    let captured = invoke_fixture(program, prefix, group, args, fixture.path());
    let cleaned = fixture.close();
    match (captured, cleaned) {
        (Ok(case), Ok(())) => Ok(case),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error.into()),
        (Err(error), Err(cleanup)) => {
            Err(format!("{error}; fixture cleanup also failed: {cleanup}").into())
        }
    }
}

fn invoke_fixture(
    program: &Path,
    prefix: &[String],
    group: &str,
    args: Vec<String>,
    base: &Path,
) -> Result<Case> {
    let cwd = base.join("repo");
    let home = base.join("home");
    fs::create_dir(&cwd)?;
    fs::create_dir(&home)?;
    let config = home.join("empty.gitconfig");
    fs::write(&config, "")?;
    let command = |program: &Path| {
        let mut command = Command::new(program);
        command
            .current_dir(&cwd)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("LOCALAPPDATA", &home)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("GIT_CONFIG_SYSTEM", &config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_DATE", "1700000000 +0000")
            .env("GIT_COMMITTER_DATE", "1700000000 +0000");
        command
    };
    for args in [
        vec!["init", "-q", "-b", "main"],
        vec!["config", "user.name", "Soda Contract"],
        vec!["config", "user.email", "soda-contract@example.invalid"],
        vec!["config", "core.autocrlf", "false"],
        vec!["commit", "-q", "--allow-empty", "-m", "CLI contract base"],
    ] {
        let result = command(Path::new("git")).args(&args).output()?;
        if !result.status.success() {
            return Err(format!(
                "Git fixture setup failed: {}",
                String::from_utf8_lossy(&result.stderr)
            )
            .into());
        }
    }
    let init = command(program).args(prefix).arg("init").output()?;
    if !init.status.success() {
        return Err(format!(
            "reference init failed: {}{}",
            String::from_utf8_lossy(&init.stdout),
            String::from_utf8_lossy(&init.stderr),
        )
        .into());
    }
    let output = command(program).args(prefix).args(&args).output()?;
    let stdout = normalize_captured_paths(&String::from_utf8(output.stdout)?, &cwd, &home);
    let stderr = normalize_captured_paths(&String::from_utf8(output.stderr)?, &cwd, &home);
    Ok(Case {
        group: group.into(),
        args,
        exit_code: output
            .status
            .code()
            .ok_or("reference terminated without an exit code")?,
        stdout,
        stderr,
    })
}

fn normalize_captured_paths(text: &str, cwd: &Path, home: &Path) -> String {
    let cwd = cwd.to_string_lossy();
    let home = home.to_string_lossy();
    let mut normalized = text.to_owned();
    for (path, replacement) in [
        (cwd.as_ref(), "<fixture-repo>"),
        (home.as_ref(), "<fixture-home>"),
    ] {
        normalized = normalized
            .replace(&path.replace('\\', "\\\\"), replacement)
            .replace(path, replacement)
            .replace(&path.replace('\\', "/"), replacement);
    }
    normalized
}

#[cfg(test)]
mod tests {
    #[test]
    fn captures_sha256_identity_of_explicit_reference() {
        let directory = tempfile::tempdir().expect("reference fixture");
        let path = directory.path().join("reference");
        std::fs::write(&path, "abc").expect("reference bytes");
        let identity = super::identities(&path, &[]).expect("reference identity");
        assert_eq!(
            identity.get(&path).expect("reference entry"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        directory.close().expect("reference cleanup");
    }
}
