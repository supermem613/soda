//! The managed Git hooks of each worktree that has them.

use super::*;

/// Returns what was rebuilt and the backup folder.
pub(in crate::maintenance::doctor) fn rebuild_hooks(
    repo_root: &Path,
) -> Result<(String, Option<PathBuf>), String> {
    let area = Area::locate(repo_root).ok_or("this folder is not in a Git repository")?;
    // Each worktree has its own record of the managed hooks, and all worktrees share one Git setting.
    // The main worktree comes last, so that setting names its hooks if it named none before.
    let mut roots = Vec::new();
    for (name, _) in area.worktrees() {
        let Some(folder) = area.worktree_folder(&name) else {
            continue;
        };
        let own = WorkspacePaths::from_repo_root(&folder);
        let has_hooks =
            own.git_interlock_hooks_dir().exists() || own.git_interlock_meta_path().exists();
        if has_hooks && name != "main" {
            roots.push(folder);
        }
    }
    roots.push(area.root.clone());
    area.back_up(&area.common.join("config"))?;
    let prior = interlock::rebuild_git_interlock(&roots, |path| area.set_aside(path))?;
    let backup = area.backup.borrow().clone();
    Ok((
        format!(
            "Rebuilt the managed Git hooks. Your own hooks are in {}",
            prior.display()
        ),
        backup,
    ))
}

/// Moves something that does not belong in the state folder to the backup folder.
pub(in crate::maintenance::doctor) fn set_aside(
    repo_root: &Path,
    path: &Path,
) -> Result<PathBuf, String> {
    let area = Area::locate(repo_root).ok_or("this folder is not in a Git repository")?;
    area.set_aside(path)?;
    area.backup_folder()
}
