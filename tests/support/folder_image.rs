use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(PartialEq)]
struct SavedFile {
    bytes: Vec<u8>,
    modified: SystemTime,
    permissions: Permissions,
}

/// The content of a prepared repository. A restore in place takes much less time than a new setup.
///
/// WHY: Soda state holds absolute paths and hashes of them, so a copy in another folder is damaged.
pub(crate) struct FolderImage {
    root: PathBuf,
    /// A folder has no file data.
    entries: BTreeMap<PathBuf, Option<SavedFile>>,
}

impl FolderImage {
    pub(crate) fn save(root: &Path) -> Self {
        let mut entries = BTreeMap::new();
        read(root, &mut entries);
        Self {
            root: root.to_path_buf(),
            entries,
        }
    }

    pub(crate) fn restore(&self) {
        let current = Self::save(&self.root).entries;
        for (path, entry) in current.iter().rev() {
            let saved = self.entries.get(path);
            if entry.is_none() && saved != Some(&None) {
                fs::remove_dir(path).expect("remove a new folder");
            } else if entry.is_some() && saved != Some(entry) {
                fs::remove_file(path).expect("remove a changed file");
            }
        }
        for (path, entry) in &self.entries {
            if current.get(path) == Some(entry) {
                continue;
            }
            let Some(file) = entry else {
                fs::create_dir(path).expect("restore a folder");
                continue;
            };
            fs::write(path, &file.bytes).expect("restore a file");
            fs::File::options()
                .write(true)
                .open(path)
                .and_then(|open| open.set_modified(file.modified))
                .expect("restore the file time");
            fs::set_permissions(path, file.permissions.clone()).expect("restore the permissions");
        }
    }
}

fn read(folder: &Path, entries: &mut BTreeMap<PathBuf, Option<SavedFile>>) {
    for entry in fs::read_dir(folder).expect("read a folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            read(&path, entries);
            entries.insert(path, None);
            continue;
        }
        let bytes = fs::read(&path).expect("read a file");
        let metadata = entry.metadata().expect("read the file data");
        let file = SavedFile {
            bytes,
            modified: metadata.modified().expect("read the file time"),
            permissions: metadata.permissions(),
        };
        entries.insert(path, Some(file));
    }
}
