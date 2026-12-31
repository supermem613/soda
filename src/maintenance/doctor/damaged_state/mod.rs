//! Finds state that Soda cannot read, and replaces it so that every command works again.
//!
//! INVARIANT: `fix` leaves no damage behind. It takes the content from Git or a saved copy where
//! one of them proves it, and writes clean state where none does.
//! INVARIANT: A file goes to the backup folder before it changes, and files of the user's work
//! change only when the record of a merge names them.
//!
//! Each state file that Soda reads belongs to one of the passes below. The fault matrix in
//! `tests/cases/doctor_fault_matrix.rs` damages every one of them.

mod git;
mod git_files;
mod hooks;
mod records;
mod shelves;
mod sidequests;
mod streams;

use std::cell::RefCell;

use super::*;

pub(super) use hooks::{rebuild_hooks, set_aside};

const NAME: &str = "damaged-state";

type Repair = Box<dyn Fn(&Area) -> Result<String, String>>;

struct Damage {
    kind: &'static str,
    path: PathBuf,
    problem: String,
    repair: Repair,
}

impl Damage {
    fn new(
        kind: &'static str,
        path: &Path,
        problem: impl Into<String>,
        repair: impl Fn(&Area) -> Result<String, String> + 'static,
    ) -> Self {
        Self {
            kind,
            path: path.to_path_buf(),
            problem: problem.into(),
            repair: Box::new(repair),
        }
    }
}

/// The folders of one repository. They come from the file system, because Git itself can be
/// damaged.
struct Area {
    root: PathBuf,
    common: PathBuf,
    paths: WorkspacePaths,
    backup: RefCell<Option<PathBuf>>,
}

impl Area {
    fn locate(requested: &Path) -> Option<Self> {
        let marker = requested
            .ancestors()
            .map(|path| path.join(".git"))
            .find(|path| path.exists())?;
        let common = if marker.is_dir() {
            marker
        } else {
            // A linked worktree has a file that names `<common>/worktrees/<name>`.
            let text = fs::read_to_string(&marker).ok()?;
            let admin = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
            let admin = marker.parent()?.join(admin);
            admin
                .parent()
                .filter(|parent| parent.ends_with("worktrees"))?
                .parent()?
                .to_path_buf()
        };
        let root = common.parent()?.to_path_buf();
        let paths = WorkspacePaths::from_repo_root(&root);
        Some(Self {
            root,
            common,
            paths,
            backup: RefCell::new(None),
        })
    }

    /// Copies a file or a folder to the backup folder. The original stays.
    fn back_up(&self, path: &Path) -> Result<(), String> {
        if fs::symlink_metadata(path).is_err() {
            return Ok(());
        }
        let name = path
            .strip_prefix(&self.root)
            .map(Path::to_path_buf)
            .or_else(|_| path.file_name().map(PathBuf::from).ok_or("no name"))
            .map_err(str::to_owned)?;
        copy_tree(path, &self.backup_folder()?.join(name))
    }

    /// Copies a file or a folder to the backup folder, and removes the original.
    fn set_aside(&self, path: &Path) -> Result<(), String> {
        self.back_up(path)?;
        let removed = match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
            // A link to a folder is removed as a folder on Windows.
            Ok(_) => fs::remove_file(path).or_else(|_| fs::remove_dir(path)),
            Err(_) => Ok(()),
        };
        removed.map_err(|error| describe(path, &error))
    }

    fn backup_folder(&self) -> Result<PathBuf, String> {
        if let Some(folder) = self.backup.borrow().as_ref() {
            return Ok(folder.clone());
        }
        let folder = self
            .paths
            .damaged_state_root()
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&folder).map_err(|error| describe(&folder, &error))?;
        *self.backup.borrow_mut() = Some(folder.clone());
        Ok(folder)
    }

    /// The Git folder of each worktree, with the name that Soda uses for it.
    fn worktrees(&self) -> Vec<(String, PathBuf)> {
        let mut found = vec![("main".to_owned(), self.common.clone())];
        let mut linked = fs::read_dir(self.common.join("worktrees"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    entry.path(),
                )
            })
            .collect::<Vec<_>>();
        linked.sort();
        found.append(&mut linked);
        found
    }

    /// The folder with the user's files of a worktree.
    fn worktree_folder(&self, name: &str) -> Option<PathBuf> {
        if name == "main" {
            return Some(self.root.clone());
        }
        let text = fs::read_to_string(self.common.join("worktrees").join(name).join("gitdir"));
        let marker = PathBuf::from(text.ok()?.trim());
        marker
            .parent()
            .filter(|path| path.is_dir())
            .map(Path::to_path_buf)
    }

    fn repository(&self) -> Result<git2::Repository, String> {
        git2::Repository::open(&self.common).map_err(|error| error.message().to_owned())
    }

    fn profile(&self) -> Result<PathBuf, String> {
        profile_store_path(&self.root)
    }

    /// The newest saved copy of a state file that `accept` can use.
    fn saved<T>(&self, payload: &str, accept: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
        undo::newest_saved_payload(&self.paths, payload, accept)
    }
}

fn describe(path: &Path, error: &std::io::Error) -> String {
    format!("{}: {error}", path.display())
}

fn copy_tree(source: &Path, target: &Path) -> Result<(), String> {
    let kind = fs::symlink_metadata(source).map_err(|error| describe(source, &error))?;
    if kind.is_dir() {
        fs::create_dir_all(target).map_err(|error| describe(target, &error))?;
        for entry in fs::read_dir(source).map_err(|error| describe(source, &error))? {
            let entry = entry.map_err(|error| describe(source, &error))?;
            copy_tree(&entry.path(), &target.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| describe(parent, &error))?;
    }
    if kind.is_symlink() {
        let link = fs::read_link(source).map_err(|error| describe(source, &error))?;
        return fs::write(target, link.to_string_lossy().as_bytes())
            .map_err(|error| describe(target, &error));
    }
    // One backup folder can receive the same file twice, and the first copy is the original.
    if target.exists() {
        return Ok(());
    }
    fs::copy(source, target)
        .map(drop)
        .map_err(|error| describe(source, &error))
}

/// The order matters: each pass can use what the earlier passes repaired.
const PASSES: &[fn(&Area) -> Vec<Damage>] = &[
    git_files::inspect_config,
    git::inspect_heads,
    git_files::inspect_packed_references,
    git::inspect_references,
    git_files::inspect_objects,
    records::inspect_layout,
    records::inspect_configs,
    records::inspect_identity,
    records::inspect_undo_history,
    streams::inspect,
    records::inspect_worktrees,
    shelves::inspect,
    records::inspect_caches,
    sidequests::inspect,
];

/// The main worktree, if `repo_root` is a linked worktree of an initialized repository.
pub(super) fn other_main_root(repo_root: &Path) -> Option<PathBuf> {
    let area = Area::locate(repo_root)?;
    let is_linked = repo_root
        .ancestors()
        .map(|path| path.join(".git"))
        .find(|path| path.exists())?
        .is_file();
    (is_linked && area.paths.meta_path().parent()?.is_dir()).then_some(area.root)
}

/// The passes at the start of the list that repair Git itself.
const GIT_PASSES: usize = 5;

/// Returns `None` if all state is readable. Otherwise the caller must not run the other checks
/// before the repair, because each of them would report the same damage again.
pub(super) fn damaged_state_check(repo_root: &Path, fix: bool) -> Option<Check> {
    let _sample = crate::perf::sample("doctor:damaged-state");
    let area = Area::locate(repo_root)?;
    let adopted = fs::symlink_metadata(area.paths.root()).is_ok();
    let mut records = Vec::new();
    let mut reported = BTreeSet::new();
    for (index, inspect) in PASSES.iter().enumerate() {
        if index == GIT_PASSES {
            if let Err(error) = GitRepository::discover(&area.root) {
                return Some(repository_error_check("git-repository", error));
            }
            if !adopted {
                break;
            }
        }
        let damages = inspect(&area);
        // Without its Git data, a repository would report damage in state that is intact.
        let stop = index < GIT_PASSES && !damages.is_empty();
        for damage in damages {
            // One damaged file can fail in more than one pass.
            if !fix && !reported.insert(damage.path.clone()) {
                continue;
            }
            records.push(if fix {
                repair(&area, &damage)
            } else {
                record(
                    "issue",
                    NAME,
                    false,
                    Some(damage.kind),
                    &damage.problem,
                    "run `sd doctor fix`",
                    Some(&damage.path),
                )
            });
        }
        if stop && !fix {
            break;
        }
        if fix {
            for remaining in inspect(&area) {
                let path = remaining.path.to_string_lossy();
                let failed = |entry: &Value| entry["ok"] == false && entry["path"] == *path;
                if records.iter().any(failed) {
                    continue;
                }
                records.push(record(
                    "issue",
                    NAME,
                    false,
                    Some(remaining.kind),
                    &format!("the repair did not hold: {}", remaining.problem),
                    "run `sd doctor fix` again, then `sd report create` if it stays",
                    Some(&remaining.path),
                ));
            }
        }
    }
    if records.is_empty() {
        return None;
    }
    let backup = area.backup.borrow();
    for entry in &mut records {
        if let (Some(folder), true) = (backup.as_ref(), entry["recordType"] == "fix") {
            entry["backup"] = Value::String(folder.to_string_lossy().into_owned());
        }
    }
    Some(Check {
        name: NAME,
        ok: records.iter().all(|entry| entry["ok"] == true),
        detail: format!("{} damaged state file(s)", records.len()),
        hint: Some("run `sd doctor fix`".to_owned()),
        records,
    })
}

fn repair(area: &Area, damage: &Damage) -> Value {
    match (damage.repair)(area) {
        Ok(result) => fixed_record(
            NAME,
            Some(damage.kind),
            &format!("{}. {result}", damage.problem.trim_end_matches('.')),
            "repaired",
            Some(&damage.path),
            "repaired",
        ),
        Err(error) => record(
            "issue",
            NAME,
            false,
            Some(damage.kind),
            &format!("{}. The repair stopped: {error}", damage.problem),
            "resolve the reported cause, then run `sd doctor fix` again",
            Some(&damage.path),
        ),
    }
}
