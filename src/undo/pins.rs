//! Git refs that keep the commits of saved operations reachable.

use super::*;

const OPERATION_REF_PREFIX: &str = "refs/sd/ops/";

fn pin_error(path: &Path, error: &git2::Error) -> UndoError {
    validation(path, "operationRef", error.message().to_owned())
}

/// The ref that protects the commit of a saved state.
pub(crate) fn saved_state_reference(image: &Path) -> Option<String> {
    let name = image.file_name()?.to_str()?;
    let reference = format!("{OPERATION_REF_PREFIX}{name}");
    git2::Reference::is_valid_name(&reference).then_some(reference)
}

/// Tells whether a ref to `commit` also keeps `other`. A missing `other` needs no ref.
pub(crate) fn protects(repository: &git2::Repository, commit: git2::Oid, other: git2::Oid) -> bool {
    commit == other
        || repository.find_commit(other).is_err()
        || repository
            .find_commit(commit)
            .is_ok_and(|commit| commit.parent_ids().any(|parent| parent == other))
}

/// Keeps `commit` reachable while `image` exists.
pub(crate) fn pin_image(
    repository: &git2::Repository,
    image: &Path,
    commit: git2::Oid,
) -> Result<(), UndoError> {
    let _sample = crate::perf::sample("undo:pin-commit");
    let name = saved_state_reference(image).ok_or_else(|| {
        validation(
            image,
            "operationRef",
            "the image name is not a valid ref name".to_owned(),
        )
    })?;
    repository
        .reference(&name, commit, true, "")
        .map_err(|error| pin_error(image, &error))?;
    Ok(())
}

/// Releases the commits of removed images. Call it after the image files are gone, so that a
/// crash leaves only an unused ref.
pub(crate) fn unpin_images(snapshot_root: &Path, images: &[PathBuf]) -> Result<(), UndoError> {
    if images.is_empty() {
        return Ok(());
    }
    // A snapshot root outside a repository never had pins.
    let Ok(repository) = git2::Repository::discover(snapshot_root) else {
        return Ok(());
    };
    for image in images {
        let Some(name) = saved_state_reference(image) else {
            continue;
        };
        match repository.find_reference(&name) {
            Ok(mut reference) => reference
                .delete()
                .map_err(|error| pin_error(image, &error))?,
            Err(error) if error.code() == git2::ErrorCode::NotFound => {}
            Err(error) => return Err(pin_error(image, &error)),
        }
    }
    Ok(())
}

/// An image and the commit that its missing ref must protect.
type MissingPins = Vec<(PathBuf, git2::Oid)>;

/// Compares the refs with the images in `folders`. Returns the images that lost their ref, and
/// the refs that no image uses.
pub(super) fn inspect_pins(
    repository: &git2::Repository,
    folders: &[PathBuf],
) -> Result<(MissingPins, Vec<String>), UndoError> {
    let mut images = BTreeMap::new();
    for folder in folders {
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(source) => {
                return Err(UndoError::HygieneIo {
                    path: folder.clone(),
                    operation: "read",
                    source,
                });
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(name) = saved_state_reference(&path) {
                images.insert(name, path);
            }
        }
    }
    let names = pin_names(repository).map_err(|error| pin_error(repository.path(), &error))?;
    let missing = images
        .iter()
        .filter(|(name, path)| !names.contains(*name) && path.is_file())
        .filter_map(|(_, path)| {
            let commit = image::Image::load(path).ok()?.commit()?;
            repository.find_commit(commit).ok()?;
            Some((path.clone(), commit))
        })
        .collect();
    let unused = names
        .into_iter()
        .filter(|name| !images.contains_key(name))
        .collect();
    Ok((missing, unused))
}

fn pin_names(repository: &git2::Repository) -> Result<BTreeSet<String>, git2::Error> {
    repository
        .references_glob(&format!("{OPERATION_REF_PREFIX}*"))?
        .map(|reference| Ok(String::from_utf8_lossy(reference?.name_bytes()).into_owned()))
        .collect()
}

/// Removes every operation ref after the workspace is gone.
pub(crate) fn remove_all_pins(repo_root: &Path) -> Result<(), UndoError> {
    git2::Repository::discover(repo_root)
        .and_then(|repository| {
            for name in pin_names(&repository)? {
                repository.find_reference(&name)?.delete()?;
            }
            Ok(())
        })
        .map_err(|error| pin_error(repo_root, &error))
}
