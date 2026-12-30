use super::*;

use std::cell::OnceCell;

/// Reads the saved bytes of one recovery image.
///
/// INVARIANT: Every read of saved recovery bytes goes through this type, so that a storage
/// change cannot leave a caller that looks at the wrong place and treats missing data as empty.
#[derive(Debug)]
pub(crate) struct RecoveryPayload {
    root: PathBuf,
    store: Store,
}

enum Store {
    /// Version 1: one file for each payload. `sd doctor fix` converts these.
    Folder,
    Image {
        image: Box<image::Image>,
        repository: OnceCell<Option<git2::Repository>>,
    },
}

impl fmt::Debug for Store {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Folder => formatter.write_str("Folder"),
            Self::Image { image, .. } => image.fmt(formatter),
        }
    }
}

impl RecoveryPayload {
    pub(crate) fn open(location: &Path) -> Result<Self, UndoError> {
        let store = if location.is_file() {
            Store::Image {
                image: Box::new(image::Image::load(location)?),
                repository: OnceCell::new(),
            }
        } else {
            Store::Folder
        };
        Ok(Self {
            root: location.to_path_buf(),
            store,
        })
    }

    /// Names a payload in messages. Callers must not read this path directly.
    pub(crate) fn label(&self, rel: &str) -> PathBuf {
        rel.split('/')
            .fold(self.root.clone(), |path, component| path.join(component))
    }

    /// Proves that a payload can be restored. A version 2 payload is read and checked in full.
    pub(crate) fn require(&self, rel: &str) -> io::Result<()> {
        if matches!(self.store, Store::Image { .. }) {
            return self.read(rel).map(drop);
        }
        let path = self.label(rel);
        if path.is_file() {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("snapshot payload is missing: {}", path.display()),
        ))
    }

    pub(crate) fn read(&self, rel: &str) -> io::Result<Vec<u8>> {
        match &self.store {
            Store::Folder => fs::read(self.label(rel)),
            Store::Image { image, repository } => {
                image.read(rel, self.repository(image, repository))
            }
        }
    }

    fn repository<'a>(
        &self,
        image: &image::Image,
        repository: &'a OnceCell<Option<git2::Repository>>,
    ) -> Option<&'a git2::Repository> {
        repository
            .get_or_init(|| {
                image
                    .needs_git()
                    .then(|| git2::Repository::discover(self.root.parent()?).ok())
                    .flatten()
            })
            .as_ref()
    }

    /// Checks that every payload of an image can still be read.
    pub(crate) fn check(&self) -> io::Result<()> {
        match &self.store {
            Store::Folder => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the snapshot is a folder in the version 1 format",
            )),
            Store::Image { image, repository } => image.check(self.repository(image, repository)),
        }
    }

    /// Checks the saved worktree state files. A missing image passes here, because the restore
    /// plan reports it with the drift conflicts in their expected order.
    pub(crate) fn assert_ownership_supported(&self) -> Result<(), String> {
        let Store::Image { image, .. } = &self.store else {
            return assert_workspace_ownership_supported(&self.root.join("workspace"));
        };
        for rel in image.rels().filter(|rel| is_worktree_state(rel)) {
            let label = self.label(rel);
            let bytes = self
                .read(rel)
                .map_err(|error| format!("cannot inspect {}: {error}", label.display()))?;
            assert_ownership_bytes_supported(&label, &bytes)?;
        }
        Ok(())
    }
}

pub(super) fn is_worktree_state(rel: &str) -> bool {
    matches!(
        rel.split('/').collect::<Vec<_>>().as_slice(),
        [
            "workspace",
            "worktrees",
            _,
            "pending.json" | "carry-journal.json"
        ]
    )
}
