//! Rebuilds the managed hooks when their provenance is lost or damaged.
//!
//! INVARIANT: The hooks of the user keep running. Each managed hook folder names them in
//! `prior.path`, and has no such file only when they are in the default `.git/hooks`. The first sd
//! versions kept them beside the managed hooks with the name `<hook>.old`.

use super::*;

const DISABLED: &str = ".developer-disabled";

/// Installs the managed hooks of each worktree in `roots` again. Git uses the hooks of
/// the worktree that it used before, or of the last one.
/// `set_aside` must move a path to a backup. Returns the folder with the hooks of the user.
pub(crate) fn rebuild_git_interlock(
    roots: &[PathBuf],
    set_aside: impl Fn(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let main = roots.last().ok_or("no worktree has managed hooks")?;
    let (repository, main) = open_repository(main).map_err(|error| error.to_string())?;
    let worktree_value = release_worktree_values(roots, &set_aside)?;
    let active = repository
        .local_config_value("core.hooksPath")
        .map_err(|error| error.to_string())?
        .filter(|value| !value.trim().is_empty())
        .map(|value| normalize_configured_path(&main, &value));
    let hooks_dirs = roots
        .iter()
        .map(|root| WorkspacePaths::from_repo_root(root).git_interlock_hooks_dir())
        .collect::<Vec<_>>();
    let owned_by_user = |path: &PathBuf| !roots.iter().any(|root| is_inside_state(path, root));
    let prior = worktree_value
        .map(|value| normalize_configured_path(&main, &value))
        .filter(owned_by_user)
        .or_else(|| active.clone().filter(owned_by_user))
        .or_else(|| {
            let is_active = |folder: &&PathBuf| {
                active
                    .as_deref()
                    .is_some_and(|path| is_managed_hooks_path_for(path, folder))
            };
            // The folder that Git uses now has the value that is in effect.
            let (first, other): (Vec<_>, Vec<_>) = hooks_dirs.iter().rev().partition(is_active);
            first
                .into_iter()
                .chain(other)
                .find_map(|folder| recorded_prior(folder, active.as_deref()))
        })
        .or_else(|| {
            // The settings of the user apply only while the repository has none.
            let value = active.is_none().then(|| user_level_value(&repository))??;
            Some(normalize_configured_path(&main, &value)).filter(owned_by_user)
        });
    let user_hooks = prior
        .clone()
        .unwrap_or_else(|| repository.info().common_git_dir.join("hooks"));
    for hooks_dir in &hooks_dirs {
        keep_old_hooks(hooks_dir, &user_hooks)?;
    }
    // A managed hook in the folder of the user would start itself again.
    for entry in fs::read_dir(&user_hooks).into_iter().flatten().flatten() {
        let body = fs::read_to_string(entry.path()).unwrap_or_default();
        let is_managed =
            |(name, _, _): &(&str, _, _)| inspection::is_any_managed_hook_body(name, &body);
        if REQUIRED_HOOKS.iter().any(is_managed) {
            set_aside(&entry.path())?;
        }
    }
    // The hooks that Git used before stay in use, because a bypass applies to one folder.
    let owner = active.as_deref().and_then(managed_hooks_owner);
    let is_owner = |root: &&PathBuf| owner.as_ref().is_some_and(|owner| paths_equal(owner, root));
    let (last, first): (Vec<_>, Vec<_>) = roots.iter().partition(is_owner);
    for root in first.into_iter().chain(last) {
        reinstall(root, prior.as_deref(), &user_hooks, &set_aside)?;
    }
    Ok(user_hooks)
}

/// Git reads `config.worktree` last, so a value there would hide the managed hooks. Returns the value
/// of the last worktree.
fn release_worktree_values(
    roots: &[PathBuf],
    set_aside: &impl Fn(&Path) -> Result<(), String>,
) -> Result<Option<String>, String> {
    let mut last = None;
    for root in roots {
        let (repository, _) = open_repository(root).map_err(|error| error.to_string())?;
        let info = repository.info();
        let values = read_worktree_config_hooks_paths(&info.common_git_dir, &info.git_dir)
            .map_err(|error| error.to_string())?;
        last = values.last().cloned();
        if last.is_none() {
            continue;
        }
        let path = info.git_dir.join("config.worktree");
        let bytes = fs::read(&path).map_err(|error| io_error(&path, error).to_string())?;
        set_aside(&path)?;
        fs::write(&path, bytes).map_err(|error| io_error(&path, error).to_string())?;
        git2::Config::open(&path)
            .and_then(|mut config| config.remove_multivar("core.hooksPath", ".*"))
            .map_err(|error| error.message().to_owned())?;
    }
    Ok(last)
}

fn user_level_value(repository: &GitRepository) -> Option<String> {
    // libgit2 does not read the file that GIT_CONFIG_GLOBAL names.
    let named = gix_config::Source::User
        .storage_location(&mut gix_path::env::var)
        .and_then(|path| git2::Config::open(&path).ok())
        .and_then(|config| config.get_string("core.hooksPath").ok());
    named
        .or_else(|| repository.config_value("core.hooksPath").ok().flatten())
        .filter(|value| !value.trim().is_empty())
}

/// A link can lead to the managed hooks under another name.
fn is_inside_state(path: &Path, root: &Path) -> bool {
    let state = WorkspacePaths::from_repo_root(root).git_interlock_hooks_dir();
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let state = fs::canonicalize(&state).unwrap_or(state);
    managed_hooks_owner(path).is_some() || resolved.starts_with(state)
}

/// The other worktree that owns the hooks in use, if a developer disabled the interlock there.
pub(crate) fn other_worktree_bypass(repository_root: &Path) -> Option<PathBuf> {
    let (repository, root) = open_repository(repository_root).ok()?;
    let value = repository.local_config_value("core.hooksPath").ok()??;
    let owner = managed_hooks_owner(&normalize_configured_path(&root, &value))?;
    let hooks_dir = WorkspacePaths::from_repo_root(&owner).git_interlock_hooks_dir();
    let disabled = inspection::developer_disabled_state(&hooks_dir)
        .ok()?
        .disabled;
    (disabled && !paths_equal(&owner, &root)).then_some(owner)
}

fn keep_old_hooks(hooks_dir: &Path, user_hooks: &Path) -> Result<(), String> {
    for (name, _, _) in REQUIRED_HOOKS {
        let old = hooks_dir.join(format!("{name}.old"));
        let target = user_hooks.join(name);
        if old.is_file() && !target.exists() {
            fs::create_dir_all(user_hooks)
                .and_then(|()| fs::copy(&old, &target))
                .map_err(|error| io_error(&target, error).to_string())?;
        }
    }
    Ok(())
}

fn reinstall(
    root: &Path,
    prior: Option<&Path>,
    user_hooks: &Path,
    set_aside: &impl Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let workspace = WorkspacePaths::from_repo_root(root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    let disabled = fs::read(hooks_dir.join(DISABLED)).ok();
    for path in [&hooks_dir, &workspace.git_interlock_meta_path()] {
        set_aside(path)?;
    }
    match prior {
        Some(path) => set_effective_hooks_path(root, &slash_path(path)),
        // An included file can hold the setting, and only an explicit value replaces that.
        None => unset_effective_hooks_path(root)
            .or_else(|_| set_effective_hooks_path(root, &slash_path(user_hooks))),
    }
    .map_err(|error| error.to_string())?;
    let mut installed = install_git_interlock(root).map_err(|error| error.to_string())?;
    // A conditional include at the end of the config has priority over the new setting.
    let (repository, _) = open_repository(root).map_err(|error| error.to_string())?;
    let written = repository
        .local_config_value("core.hooksPath")
        .map_err(|error| error.to_string())?;
    let effective = repository
        .config_value("core.hooksPath")
        .map_err(|error| error.to_string())?;
    if let Some(written) = written.filter(|value| Some(value) != effective.as_ref()) {
        repository
            .append_local_config_value("core.hooksPath", &written)
            .map_err(|error| error.to_string())?;
        installed = inspect_git_interlock(root).map_err(|error| error.to_string())?;
    }
    if !installed.healthy {
        return Err(format!(
            "the managed hooks were written, but their state is {:?}",
            installed.status
        ));
    }
    if let Some(reason) = disabled {
        let marker = hooks_dir.join(DISABLED);
        fs::write(&marker, reason).map_err(|error| io_error(&marker, error).to_string())?;
    }
    Ok(())
}

/// Reads the active hook folder first, then the newest one.
fn recorded_prior(hooks_dir: &Path, active: Option<&Path>) -> Option<PathBuf> {
    let mut generations = fs::read_dir(hooks_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(is_generation_dir_name)
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect::<Vec<_>>();
    generations.sort();
    let newest = generations.pop().map(|(_, path)| path);
    let folder = active
        .filter(|path| is_managed_hooks_path_for(path, hooks_dir) && path.is_dir())
        .map(Path::to_path_buf)
        .or(newest)
        .unwrap_or_else(|| hooks_dir.to_path_buf());
    let text = fs::read_to_string(folder.join("prior.path")).ok()?;
    let path = PathBuf::from(text.trim());
    (path.is_absolute() && managed_hooks_owner(&path).is_none()).then_some(path)
}
