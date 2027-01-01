//! Damages every state file of a repository, one at a time, and proves that `sd doctor` reports it
//! and `sd doctor fix` repairs it.
//!
//! INVARIANT: `STATE` names every file that Soda keeps. A new state file fails
//! `every_state_file_is_in_the_matrix` until it is added here.

use crate::support::folder_image::FolderImage;
use git2::{Repository, RepositoryInitOptions};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Files that doctor must repair. `home/` is the profile folder.
const STATE: &[&str] = &[
    ".sd/config.json",
    ".sd/meta.json",
    ".sd/repo-id",
    ".sd/cl-counter",
    ".sd/streams.json",
    ".sd/resolution-cache.json",
    ".sd/git-hooks-meta.json",
    ".sd/shelves/index.json",
    ".sd/shelves/*.dpk",
    ".sd/journal/undo/history.json",
    ".sd/journal/undo/restore-transaction.json",
    ".sd/worktrees/main/pending.json",
    ".sd/worktrees/main/state.json",
    ".sd/worktrees/main/conflicts.json",
    ".sd/worktrees/main/merge-transaction.json",
    ".sd/worktrees/main/unsubmit-transaction.json",
    ".sd/worktrees/main/carry-journal.json",
    ".sd/worktrees/side/pending.json",
    ".sd/worktrees/side/state.json",
    ".sd/worktrees/side/conflicts.json",
    ".sd/worktrees/side/merge-transaction.json",
    "home/.sd/sidequests.json",
    "home/.sd/config.json",
];

/// Files that no command depends on, or that the next command replaces.
const DISPOSABLE: &[&str] = &[
    ".lock",
    ".soda-owner",
    ".sd/git-hooks/",
    ".sd/git-hooks-trusted/",
    ".sd/journal/undo/snapshots/",
    ".ndjson",
    ".sd/perf/",
    ".sd/locks/",
];

const READS: &[&[&str]] = &[
    &["status"],
    &["opened"],
    &["conflicts"],
    &["diff", "-v", "stat"],
    &["history", "-m", "2"],
    &["journal"],
    &["journal", "undoable"],
    &["shelf", "list"],
    &["sidequest", "list"],
    &["stream"],
    &["recovery", "scan"],
    &["config"],
    &["hooks", "status"],
];

type Fault = Box<dyn Fn(&Lab) + Send + Sync>;

struct Lab {
    root: PathBuf,
    main: PathBuf,
    home: PathBuf,
    side: PathBuf,
    healthy: Option<FolderImage>,
    /// Whether `sd doctor` found the last damage.
    reported: bool,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Lab {
    fn prepare() -> Self {
        let root = std::env::temp_dir().join(format!("soda-doctor-matrix-{}", Uuid::new_v4()));
        let main = root.join("main");
        let home = root.join("home");
        fs::create_dir_all(&home).expect("create the isolated home");
        fs::write(home.join("empty.gitconfig"), "").expect("write the isolated Git config");
        let repository =
            Repository::init_opts(&main, RepositoryInitOptions::new().initial_head("main"))
                .expect("create the repository");
        let mut config = repository
            .config()
            .and_then(|config| config.open_level(git2::ConfigLevel::Local))
            .expect("open the local Git config");
        for (key, value) in [
            ("user.name", "Soda Test"),
            ("user.email", "soda-test@example.invalid"),
            ("core.autocrlf", "false"),
        ] {
            config.set_str(key, value).expect("set the Git identity");
        }
        let mut lab = Self {
            side: home.join(".sd").join("sidequests").join("side"),
            root,
            main,
            home,
            healthy: None,
            reported: false,
        };
        lab.write("a.txt", "one\n");
        lab.write("b.txt", "one\n");
        lab.must(&["init"]);
        lab.must(&["submit", "-d", "base"]);
        lab.write("a.txt", "shelved\n");
        lab.must(&["shelf", "save", "default"]);
        lab.must(&["change", "work"]);
        lab.write("n.txt", "new\n");
        lab.must(&["assign", "-c", "work", "n.txt"]);
        // The undo copy of this submit is the only other record of the changelist.
        lab.write("b.txt", "two\n");
        lab.must(&["submit", "-d", "two"]);
        lab.must(&["stream", "create", "topic"]);
        let started = lab.must(&["sidequest", "start", "side", "-s", "off"]);
        lab.side = PathBuf::from(
            started[0]["path"]
                .as_str()
                .expect("read the sidequest path"),
        );
        lab.run_in(&lab.side, &["change", "inside"]);
        lab.must(&["config", "set", "sidequest.enabled", "true"]);
        lab.write("a.txt", "edited\n");
        lab.must(&["status"]);
        lab.healthy = Some(FolderImage::save(&lab.root));
        lab
    }

    fn restore(&mut self) {
        // A new worktree file has another identity in the index, so only a new setup is healthy.
        if self.side.join("a.txt").is_file() {
            self.healthy.as_ref().expect("a saved image").restore();
        } else {
            *self = Self::prepare();
        }
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.main.join(name), text).expect("write a user file");
    }

    fn run_in(&self, folder: &Path, args: &[&str]) -> Value {
        let output = crate::support::native_cli::run_in_process_output(folder, &self.home, args);
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "sd {args:?} gave no JSON: {error}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        })
    }

    fn run(&self, args: &[&str]) -> Value {
        self.run_in(&self.main, args)
    }

    fn must(&self, args: &[&str]) -> Value {
        let result = self.run(args);
        assert_eq!(result["ok"], true, "sd {args:?}: {result}");
        result["data"].clone()
    }

    fn path(&self, name: &str) -> PathBuf {
        let path = match name.strip_prefix("home/") {
            Some(rest) => self.home.join(rest),
            None => self.main.join(name),
        };
        if !name.ends_with("*.dpk") {
            return path;
        }
        fs::read_dir(path.parent().expect("the shelf folder"))
            .expect("read the shelf folder")
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|extension| extension == "dpk"))
            .expect("the shelf file")
    }

    fn user_files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        [&self.main, &self.side]
            .into_iter()
            .flat_map(|folder| fs::read_dir(folder).into_iter().flatten().flatten())
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && !path.ends_with(".git"))
            .map(|path| {
                let bytes = fs::read(&path).expect("read a user file");
                (path, bytes)
            })
            .collect()
    }

    fn broken(&self) -> Vec<String> {
        READS
            .iter()
            .filter_map(|args| {
                let result = self.run(args);
                (result["ok"] != true).then(|| format!("sd {args:?}: {}", result["error"]))
            })
            .collect()
    }
}

fn findings(result: &Value) -> Vec<&Value> {
    result["data"]
        .as_array()
        .map(|list| list.iter().collect())
        .unwrap_or_default()
}

/// Damages one thing and returns what is wrong with the report of `sd doctor`.
fn detect(lab: &mut Lab, name: &str, damage: &dyn Fn(&Lab)) -> Vec<String> {
    lab.restore();
    damage(lab);
    let mut problems = Vec::new();
    let mut problem = |text: String| problems.push(format!("{name}: {text}"));

    let reported = lab.run(&["doctor"]);
    let mut paths = BTreeMap::new();
    for finding in findings(&reported) {
        if finding["ok"] == false {
            *paths.entry(finding["path"].to_string()).or_insert(0) += 1;
        }
        if finding["action"]
            .as_str()
            .unwrap_or_default()
            .contains("manual")
        {
            problem(format!("the next step is not exact: {finding}"));
        }
    }
    for (path, count) in paths.iter().filter(|(_, count)| **count > 1) {
        problem(format!("{count} findings for {path}"));
    }
    lab.reported = !paths.is_empty();
    if !lab.reported {
        for command in lab.broken() {
            problem(format!(
                "doctor reported nothing, but this fails: {command}"
            ));
        }
    }
    problems
}

/// Damages one thing and returns what is still wrong after `sd doctor fix`.
fn check(lab: &mut Lab, name: &str, damage: &dyn Fn(&Lab)) -> Vec<String> {
    let mut problems = detect(lab, name, damage);
    let files = lab.user_files();
    let mut problem = |text: String| problems.push(format!("{name}: {text}"));
    let fixed = lab.run(&["doctor", "fix"]);
    if fixed["ok"] != true {
        problem(format!("doctor fix failed: {fixed}"));
    }
    let again = lab.run(&["doctor"]);
    if again["ok"] != true || !findings(&again).is_empty() {
        problem(format!("doctor still reports: {again}"));
    }
    for command in lab.broken() {
        problem(format!("still fails: {command}"));
    }
    if lab.user_files() != files {
        problem("a user file changed".to_owned());
    }
    problems
}

fn damage_file(lab: &Lab, name: &str, how: &str) {
    let path = lab.path(name);
    if path.is_dir() {
        fs::remove_dir_all(&path).expect("remove a state folder");
    } else if path.exists() {
        fs::remove_file(&path).expect("remove a state file");
    }
    fs::create_dir_all(path.parent().expect("a parent folder")).expect("create the folder");
    let bytes: &[u8] = match how {
        "missing" => return,
        "folder" => {
            fs::create_dir(&path).expect("create a folder");
            return;
        }
        "partial" => b"{\"version\":",
        "empty" => b"",
        "zeros" => &[0; 64],
        "newer" => b"{\"version\":999,\"schemaVersion\":999,\"formatVersion\":999}",
        _ => unreachable!("unknown damage {how}"),
    };
    fs::write(&path, bytes).expect("write damaged state");
}

const WORKERS: usize = 4;

/// Divides the faults between workers that each keep one repository, because its setup is slow.
fn run_all<T: Sync>(items: &[T], run: impl Fn(&mut Lab, &T) -> Vec<String> + Sync) {
    let run = &run;
    let problems = std::thread::scope(|scope| {
        let workers = (0..WORKERS)
            .map(|worker| {
                scope.spawn(move || {
                    let mut lab = Lab::prepare();
                    let problems = items
                        .iter()
                        .skip(worker)
                        .step_by(WORKERS)
                        .flat_map(|item| run(&mut lab, item))
                        .collect::<Vec<_>>();
                    check_restored(&mut lab);
                    problems
                })
            })
            .collect::<Vec<_>>();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("finish the checks"))
            .collect::<Vec<_>>()
    });
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Proves that the restored repository was healthy, so each check had only its own damage.
fn check_restored(lab: &mut Lab) {
    lab.restore();
    let found = lab.run(&["doctor"]);
    assert_eq!(found["data"], serde_json::json!([]), "{found}");
}

/// All worktrees share the state folder, so doctor must find its damage from each of them.
#[test]
fn doctor_repairs_shared_state_from_a_sidequest_folder() {
    let lab = Lab::prepare();
    fs::remove_file(lab.path(".sd/meta.json")).expect("remove the metadata");
    fs::remove_dir_all(lab.path(".sd/git-hooks")).expect("remove the hooks");
    lab.write(".sd/unknown-entry.txt", "text");

    let found = lab.run_in(&lab.side, &["doctor"]);
    let mut names = findings(&found)
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    let expected = ["git-interlock", "repo-meta", "repo-sd-structure"];
    assert_eq!(names, expected, "{found}");

    let fixed = lab.run_in(&lab.side, &["doctor", "fix"]);
    assert!(
        findings(&fixed).iter().all(|entry| entry["ok"] == true),
        "{fixed}"
    );
    for folder in [&lab.side, &lab.main] {
        let after = lab.run_in(folder, &["doctor"]);
        assert_eq!(after["data"], serde_json::json!([]), "{after}");
    }
}

#[test]
fn doctor_finds_nothing_in_a_healthy_repository() {
    let mut lab = Lab::prepare();
    assert!(findings(&lab.run(&["doctor"])).is_empty());
    assert_eq!(check(&mut lab, "healthy", &|_| {}), Vec::<String>::new());
    check_restored(&mut lab);
}

#[test]
fn every_state_file_is_in_the_matrix() {
    let lab = Lab::prepare();
    let mut unknown = Vec::new();
    let mut folders = vec![lab.main.join(".sd"), lab.home.join(".sd")];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder)
            .expect("read a state folder")
            .flatten()
        {
            let path = entry.path();
            if path == lab.home.join(".sd").join("sidequests") {
                continue;
            }
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let name = path
                .strip_prefix(&lab.main)
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .or_else(|_| {
                    path.strip_prefix(&lab.home)
                        .map(|path| format!("home/{}", path.to_string_lossy().replace('\\', "/")))
                })
                .expect("a path in the lab");
            let known = STATE.iter().any(|state| match state.split_once('*') {
                Some((start, end)) => name.starts_with(start) && name.ends_with(end),
                None => name == *state,
            });
            if !known && !DISPOSABLE.iter().any(|part| name.contains(part)) {
                unknown.push(name);
            }
        }
    }
    assert_eq!(
        unknown,
        Vec::<String>::new(),
        "add these files to STATE or DISPOSABLE"
    );
}

/// Each kind of damage to each file must be found on its own. Two kinds are also repaired on their
/// own, and the others with all files damaged at once, because a repair of each pair took more than
/// two minutes of processor time.
#[test]
fn doctor_fix_repairs_every_kind_of_damage_to_every_state_file() {
    let mut damages = ["empty", "zeros", "newer", "folder"]
        .map(|how| (how, None))
        .to_vec();
    for how in ["partial", "missing", "empty", "zeros", "newer", "folder"] {
        damages.extend(STATE.iter().map(|name| (how, Some(*name))));
    }
    run_all(&damages, |lab, (how, name)| match name {
        None => check(lab, &format!("{how} state"), &|lab| {
            for name in STATE {
                damage_file(lab, name, how);
            }
        }),
        Some(name) => {
            let alone = ["partial", "missing"].contains(how);
            let run = if alone { check } else { detect };
            run(lab, &format!("{how} {name}"), &|lab| {
                damage_file(lab, name, how);
            })
        }
    });
}

#[test]
fn doctor_fix_repairs_git_references_and_worktrees() {
    let write = |lab: &Lab, name: &str, text: &str| {
        fs::write(lab.main.join(name), text).expect("write damaged Git data");
    };
    let remove = |path: PathBuf| {
        if path.is_dir() {
            fs::remove_dir_all(path).expect("remove Git data");
        } else {
            fs::remove_file(path).expect("remove Git data");
        }
    };
    let faults: Vec<(&str, Fault)> = vec![
        ("HEAD", Box::new(move |lab| write(lab, ".git/HEAD", "junk"))),
        (
            "empty HEAD",
            Box::new(move |lab| write(lab, ".git/HEAD", "")),
        ),
        (
            "missing HEAD",
            Box::new(move |lab| remove(lab.main.join(".git/HEAD"))),
        ),
        (
            "branch",
            Box::new(move |lab| write(lab, ".git/refs/heads/main", "")),
        ),
        (
            "missing branch",
            Box::new(move |lab| remove(lab.main.join(".git/refs/heads/main"))),
        ),
        (
            "stream",
            Box::new(move |lab| write(lab, ".git/refs/sd/streams/topic", &"a".repeat(40))),
        ),
        (
            "missing stream",
            Box::new(move |lab| remove(lab.main.join(".git/refs/sd/streams/topic"))),
        ),
        (
            "missing sidequest stream",
            Box::new(move |lab| remove(lab.main.join(".git/refs/sd/streams/side"))),
        ),
        (
            "sidequest HEAD",
            Box::new(move |lab| write(lab, ".git/worktrees/side/HEAD", "junk")),
        ),
        (
            "sidequest link",
            Box::new(move |lab| remove(lab.side.join(".git"))),
        ),
        (
            "sidequest data",
            Box::new(move |lab| remove(lab.main.join(".git/worktrees/side"))),
        ),
        (
            "sidequest folder",
            Box::new(move |lab| remove(lab.side.clone())),
        ),
        (
            "Git config",
            Box::new(move |lab| write(lab, ".git/config", "[core\nbroken")),
        ),
        (
            "missing Git config",
            Box::new(move |lab| remove(lab.main.join(".git/config"))),
        ),
        (
            "packed references",
            Box::new(move |lab| write(lab, ".git/packed-refs", "# pack-refs\nbroken\n")),
        ),
        (
            "missing objects of the current commit",
            Box::new(move |lab| {
                let repository = Repository::open(&lab.main).expect("open the lab");
                let tree = repository
                    .head()
                    .and_then(|head| head.peel_to_tree())
                    .expect("read the current tree");
                let blob = tree.get_name("b.txt").expect("find b.txt").id();
                let lost = [tree.id(), blob];
                let store = repository.odb().expect("open the objects");
                let mut ids = Vec::new();
                store
                    .foreach(|id| {
                        ids.push(*id);
                        true
                    })
                    .expect("list the objects");
                let objects = ids
                    .iter()
                    .map(|id| {
                        let object = store.read(*id).expect("read an object");
                        (object.kind(), object.data().to_vec())
                    })
                    .collect::<Vec<_>>();
                // Windows keeps an open pack, so the repository must close first.
                drop((store, tree));
                drop(repository);
                // Single files make it possible to lose one object.
                let packs = lab.main.join(".git/objects/pack");
                for entry in fs::read_dir(packs).expect("read the packs").flatten() {
                    remove(entry.path());
                }
                let emptied = Repository::open(&lab.main).expect("open the lab again");
                let store = emptied.odb().expect("open the empty store");
                for (kind, data) in objects {
                    store.write(kind, &data).expect("write a single object");
                }
                for id in lost {
                    let id = id.to_string();
                    let folder = lab.main.join(".git/objects").join(&id[..2]);
                    remove(folder.join(&id[2..]));
                }
            }),
        ),
        (
            "folder in the place of a lock",
            Box::new(move |lab| {
                for name in ["index.lock", "HEAD.lock", "config.lock"] {
                    fs::create_dir(lab.main.join(".git").join(name)).expect("create a folder");
                }
            }),
        ),
        (
            "unknown state file",
            Box::new(move |lab| write(lab, ".sd/from-a-newer-version.json", "{}")),
        ),
        (
            "stale lock and damaged reference",
            Box::new(move |lab| {
                write(lab, ".git/refs/heads/main", "");
                write(lab, ".git/refs/heads/main.lock", "");
                let old = std::time::SystemTime::now() - std::time::Duration::from_secs(200_000);
                fs::File::options()
                    .write(true)
                    .open(lab.main.join(".git/refs/heads/main.lock"))
                    .and_then(|file| file.set_modified(old))
                    .expect("age the lock");
            }),
        ),
        (
            "index",
            Box::new(move |lab| write(lab, ".git/index", "junk")),
        ),
        (
            "missing index",
            Box::new(move |lab| remove(lab.main.join(".git/index"))),
        ),
        (
            "missing .sd/worktrees",
            Box::new(move |lab| remove(lab.main.join(".sd/worktrees"))),
        ),
        (
            "missing hooks",
            Box::new(move |lab| remove(lab.main.join(".sd/git-hooks"))),
        ),
        (
            "journal is a file",
            Box::new(move |lab| {
                remove(lab.main.join(".sd/journal"));
                write(lab, ".sd/journal", "x");
            }),
        ),
        (
            "damaged undo images",
            Box::new(move |lab| {
                let folder = lab.main.join(".sd/journal/undo/snapshots");
                for entry in fs::read_dir(folder)
                    .expect("read the undo images")
                    .flatten()
                {
                    fs::write(entry.path(), "bad").expect("damage an undo image");
                }
            }),
        ),
        (
            "pending path outside the repository",
            Box::new(move |lab| {
                let path = lab.path(".sd/worktrees/main/pending.json");
                let text = fs::read_to_string(&path).expect("read the changelists");
                assert!(text.contains("n.txt"));
                fs::write(&path, text.replace("n.txt", "../n.txt")).expect("damage the path");
            }),
        ),
        (
            "shelf without an entry",
            Box::new(move |lab| {
                write(
                    lab,
                    ".sd/shelves/index.json",
                    "{\"formatVersion\":1,\"shelves\":{}}",
                );
            }),
        ),
    ];
    run_all(&faults, |lab, (name, damage)| {
        let mut problems = check(lab, name, damage.as_ref());
        if !lab.reported {
            problems.push(format!("{name}: doctor reported nothing"));
        }
        let opened = lab.run(&["opened"]);
        // This fault replaces the only file of the changelist.
        let replaced = *name == "pending path outside the repository";
        if !replaced && !opened.to_string().contains("\"cl\":\"work\"") {
            problems.push(format!("{name}: the changelist is lost: {opened}"));
        }
        problems
    });
}
