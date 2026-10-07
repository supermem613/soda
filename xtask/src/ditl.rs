use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Result;

const STORES: [&str; 4] = ["conflicts", "transaction", "index", "markers"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GapFile {
    frozen_before_run: bool,
    gaps: Vec<Gap>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Gap {
    checkpoint: String,
    store: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    rationale: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Checkpoint {
    id: String,
    exit_code: i32,
    stores: BTreeMap<String, String>,
}

#[derive(Serialize)]
struct Compared {
    blockers: Vec<Gap>,
    expected: Vec<Gap>,
}

pub(crate) fn run(root: &Path, args: &[String]) -> Result<(Value, i32)> {
    let mut left = None;
    let mut right = None;
    let mut gaps = root.join("scripts").join("ditl-gaps.json");
    let mut arguments = args.iter();
    while let Some(flag) = arguments.next() {
        let value = arguments
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--left" => left = Some(PathBuf::from(value).canonicalize()?),
            "--right" => right = Some(PathBuf::from(value).canonicalize()?),
            "--gaps" => gaps = PathBuf::from(value),
            _ => return Err(format!("unknown DITL option: {flag}").into()),
        }
    }
    let left = left.ok_or("DITL requires --left <sd-binary>")?;
    let right = right.ok_or("DITL requires --right <sd-binary>")?;
    let gaps: GapFile = serde_json::from_slice(&fs::read(gaps)?)?;
    if !gaps.frozen_before_run {
        return Err("gap list must set frozenBeforeRun true before the run".into());
    }
    let mut blockers = Vec::new();
    if left == right {
        blockers.push(Gap {
            checkpoint: "setup".into(),
            store: "executable".into(),
            rationale: Some("both lanes resolved to the same executable".into()),
        });
    }
    let left_run = capture_lane(&left)?;
    let right_run = capture_lane(&right)?;
    let mut checkpoints = Vec::new();
    for (left_checkpoint, right_checkpoint) in left_run.iter().zip(&right_run) {
        let compared = compare_pair(left_checkpoint, right_checkpoint, &gaps.gaps);
        blockers.extend(compared.blockers);
        checkpoints.push(serde_json::json!({
            "id": left_checkpoint.id,
            "lanes": { "left": left_checkpoint, "right": right_checkpoint },
            "expected": compared.expected,
        }));
    }
    let exit_code = i32::from(!blockers.is_empty());
    Ok((
        serde_json::json!({
            "gapsFrozen": true,
            "executable": { "left": left, "right": right },
            "checkpoints": checkpoints,
            "blockers": blockers,
        }),
        exit_code,
    ))
}

fn compare_pair(left: &Checkpoint, right: &Checkpoint, gaps: &[Gap]) -> Compared {
    let mut result = Compared {
        blockers: Vec::new(),
        expected: Vec::new(),
    };
    let mut classify = |store: &str| {
        if let Some(gap) = gaps
            .iter()
            .find(|gap| gap.checkpoint == left.id && gap.store == store)
        {
            result.expected.push(gap.clone());
        } else {
            result.blockers.push(Gap {
                checkpoint: left.id.clone(),
                store: store.into(),
                rationale: None,
            });
        }
    };
    if left.exit_code != right.exit_code {
        classify("exitCode");
    }
    for store in STORES {
        if left.stores.get(store) != right.stores.get(store) {
            classify(store);
        }
    }
    result
}

struct Lane {
    repo: PathBuf,
    home: PathBuf,
}

impl Lane {
    fn command(&self, program: &Path, args: &[&str], allow_failure: bool) -> Result<Output> {
        let empty_config = self.home.join("empty.gitconfig");
        let output = Command::new(program)
            .args(args)
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.home)
            .env("GIT_CONFIG_GLOBAL", &empty_config)
            .env("GIT_CONFIG_SYSTEM", &empty_config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "tester")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_AUTHOR_DATE", "2020-01-01T00:00:00Z")
            .env("GIT_COMMITTER_NAME", "tester")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
            .output()?;
        if output.status.code().is_none() || (!allow_failure && !output.status.success()) {
            return Err(format!(
                "{} {} failed: {}\n{}\n{}",
                program.display(),
                args.join(" "),
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            )
            .into());
        }
        Ok(output)
    }

    fn git(&self, args: &[&str]) -> Result<Output> {
        self.command(Path::new("git"), args, false)
    }

    fn sd(&self, binary: &Path, args: &[&str]) -> Result<()> {
        self.command(binary, args, false)?;
        Ok(())
    }

    fn snapshot(&self, id: &str, exit_code: i32) -> Result<Checkpoint> {
        let worktrees = self.repo.join(".sd").join("worktrees");
        let entries = fs::read_dir(&worktrees)?.collect::<std::io::Result<Vec<_>>>()?;
        if entries.len() != 1 {
            return Err(format!("expected one worktree under {}", worktrees.display()).into());
        }
        let worktree = entries[0].path();
        let read_store = |name: &str| -> Result<String> {
            match fs::read_to_string(worktree.join(name)) {
                Ok(text) => canonical_text(&text),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok("absent".into()),
                Err(error) => Err(error.into()),
            }
        };
        let markers = match fs::read_to_string(self.repo.join("conf.txt")) {
            Ok(text) => canonical_text(&text)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => "absent".into(),
            Err(error) => return Err(error.into()),
        };
        Ok(Checkpoint {
            id: id.into(),
            exit_code,
            stores: BTreeMap::from([
                ("conflicts".into(), read_store("conflicts.json")?),
                ("transaction".into(), read_store("merge-transaction.json")?),
                (
                    "index".into(),
                    canonical_text(&String::from_utf8(self.git(&["ls-files", "-u"])?.stdout)?)?,
                ),
                ("markers".into(), markers),
            ]),
        })
    }
}

fn capture_lane(binary: &Path) -> Result<Vec<Checkpoint>> {
    let fixture = tempfile::Builder::new().prefix("soda-ditl-").tempdir()?;
    let lane = Lane {
        repo: fixture.path().join("repo"),
        home: fixture.path().join("home"),
    };
    let captured = capture_fixture(binary, &lane);
    let cleaned = fixture.close();
    match (captured, cleaned) {
        (Ok(checkpoints), Ok(())) => Ok(checkpoints),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error.into()),
        (Err(error), Err(cleanup)) => {
            Err(format!("{error}; fixture cleanup also failed: {cleanup}").into())
        }
    }
}

fn capture_fixture(binary: &Path, lane: &Lane) -> Result<Vec<Checkpoint>> {
    fs::create_dir(&lane.repo)?;
    fs::create_dir(&lane.home)?;
    fs::write(lane.home.join("empty.gitconfig"), "")?;
    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.name", "tester"],
        vec!["config", "user.email", "t@t"],
        vec!["config", "core.autocrlf", "false"],
    ] {
        lane.git(&args)?;
    }
    let file = lane.repo.join("conf.txt");
    fs::write(&file, "BASE\n")?;
    lane.git(&["add", "conf.txt"])?;
    lane.git(&["commit", "-m", "seed"])?;
    lane.sd(binary, &["init"])?;
    fs::write(&file, "PINNED\n")?;
    lane.sd(binary, &["assign", "-c", "default", "conf.txt"])?;
    lane.sd(binary, &["submit", "-d", "base"])?;
    let happy = lane.snapshot("happy-path", 0)?;
    lane.sd(binary, &["stream", "create", "left"])?;
    fs::write(&file, "LEFT\n")?;
    lane.sd(binary, &["assign", "-c", "default", "conf.txt"])?;
    lane.sd(binary, &["submit", "-d", "left"])?;
    lane.sd(binary, &["stream", "switch", "default"])?;
    lane.sd(binary, &["stream", "create", "right"])?;
    fs::write(&file, "RIGHT\n")?;
    lane.sd(binary, &["assign", "-c", "default", "conf.txt"])?;
    lane.sd(binary, &["submit", "-d", "right"])?;
    let merge = lane.command(binary, &["merge", "left"], true)?;
    let conflict = lane.snapshot(
        "edit-edit",
        merge
            .status
            .code()
            .ok_or("merge terminated without an exit code")?,
    )?;
    Ok(vec![happy, conflict])
}

fn canonical_text(text: &str) -> Result<String> {
    let text = text.replace("\r\n", "\n");
    let ids = Regex::new("(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")?;
    let hashes = Regex::new("(?i)[0-9a-f]{7,40}")?;
    let times = Regex::new(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z")?;
    let text = ids.replace_all(&text, "<ID>");
    let text = hashes.replace_all(&text, "<HASH>");
    Ok(times.replace_all(&text, "<TIME>").into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkpoint(conflicts: &str) -> Checkpoint {
        Checkpoint {
            id: "edit-edit".into(),
            exit_code: 0,
            stores: BTreeMap::from([
                ("conflicts".into(), conflicts.into()),
                ("transaction".into(), "{\"origin\":\"stream-merge\"}".into()),
                ("index".into(), "conf.txt".into()),
                ("markers".into(), "<<<<<<<".into()),
            ]),
        }
    }

    #[test]
    fn durable_conflict_difference_is_a_blocker() {
        let compared = compare_pair(&checkpoint("absent"), &checkpoint("[\"conf.txt\"]"), &[]);
        assert_eq!(
            compared.blockers,
            vec![Gap {
                checkpoint: "edit-edit".into(),
                store: "conflicts".into(),
                rationale: None,
            }]
        );
    }

    #[test]
    fn frozen_gap_is_reported_with_its_rationale() {
        let gap = Gap {
            checkpoint: "edit-edit".into(),
            store: "conflicts".into(),
            rationale: Some("fixture gap".into()),
        };
        let compared = compare_pair(
            &checkpoint("absent"),
            &checkpoint("[\"conf.txt\"]"),
            std::slice::from_ref(&gap),
        );
        assert_eq!(compared.expected, vec![gap]);
    }

    #[test]
    fn canonicalizes_identifiers_hashes_and_times() {
        assert_eq!(
            canonical_text("abcdef01-2345-6789-abcd-0123456789ab\r\n1234567 2020-01-01T00:00:00Z")
                .expect("canonical text"),
            "<ID>\n<HASH> <TIME>"
        );
    }
}
