//! One-file recovery images. Content that Git already holds is stored as a blob id.

use super::*;

use std::borrow::Cow;
use std::io::Read;

use git2::{ObjectType, Oid, Repository};

/// The first line of an image: this text, then the SHA-256 of the header line.
const IMAGE_MAGIC: &str = "soda-recovery-image 2 ";

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImageHeader {
    created_at: String,
    repo_root: String,
    worktree: String,
    head: Option<String>,
    #[serde(rename = "ref")]
    ref_name: Option<String>,
    state_hash: String,
    /// The commit that holds the blobs, when this image has its own ref to protect it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    deleted: Vec<String>,
    /// File name of the paired image that supplies every entry not listed here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base: Option<String>,
    /// Entries of the base image that this image does not have.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    absent: Vec<String>,
    /// Payload path to the Git blob that holds the exact bytes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    blobs: BTreeMap<String, String>,
    /// Payload path to id, offset, and length of the bytes after the header.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    raw: BTreeMap<String, (String, u64, u64)>,
}

/// One payload to save. `in_git` is true only when a commit that stays reachable holds the bytes.
pub(crate) struct ImageEntry<'a> {
    rel: String,
    bytes: Cow<'a, [u8]>,
    id: Oid,
    pub(crate) in_git: bool,
}

impl<'a> ImageEntry<'a> {
    pub(crate) fn len(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) fn new(rel: String, bytes: Cow<'a, [u8]>) -> Result<Self, UndoError> {
        validate_archive_path(&rel)?;
        let id = blob_id(&bytes).map_err(|error| damaged(Path::new(&rel), error.message()))?;
        Ok(Self {
            rel,
            bytes,
            id,
            in_git: false,
        })
    }

    pub(crate) fn rel(&self) -> &str {
        &self.rel
    }

    pub(crate) fn id(&self) -> Oid {
        self.id
    }

    pub(crate) fn reference(&self, image: &Path) -> UndoSnapshotRef {
        UndoSnapshotRef {
            file: image.to_string_lossy().into_owned(),
            rel: self.rel.clone(),
            state_hash: self.id.to_string(),
        }
    }
}

struct ImageFile {
    path: PathBuf,
    header: ImageHeader,
    raw: Vec<u8>,
}

enum Source {
    Blob,
    Raw {
        file: usize,
        start: usize,
        end: usize,
    },
}

/// A loaded image together with its base.
pub(super) struct Image {
    path: PathBuf,
    header: ImageHeader,
    raw: Vec<Vec<u8>>,
    entries: BTreeMap<String, (Oid, Source)>,
}

impl fmt::Debug for Image {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Image")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

fn damaged(path: &Path, reason: impl Into<String>) -> UndoError {
    validation(path, "recoveryImage", reason.into())
}

pub(crate) fn blob_id(bytes: &[u8]) -> Result<Oid, git2::Error> {
    Oid::hash_object(ObjectType::Blob, bytes)
}

/// Cleanup deletes only files that it can recognize.
pub(super) fn is_recovery_image(path: &Path) -> bool {
    let mut start = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(IMAGE_MAGIC.len() as u64).read_to_end(&mut start))
        .is_ok_and(|_| start == IMAGE_MAGIC.as_bytes())
}

fn read_file(path: &Path) -> Result<ImageFile, UndoError> {
    let bytes = fs::read(path).map_err(|source| SidecarError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let mut lines = bytes.splitn(3, |byte| *byte == b'\n');
    let (Some(magic), Some(header), Some(raw)) = (lines.next(), lines.next(), lines.next()) else {
        return Err(damaged(path, "the recovery image is truncated"));
    };
    let expected = std::str::from_utf8(magic)
        .ok()
        .and_then(|line| line.strip_prefix(IMAGE_MAGIC))
        .ok_or_else(|| damaged(path, "the file is not a version 2 recovery image"))?;
    if hex_digest(Sha256::digest(header)) != expected {
        return Err(damaged(
            path,
            "the recovery image header does not match its hash",
        ));
    }
    let header = serde_json::from_slice(header).map_err(|source| SidecarError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(ImageFile {
        path: path.to_path_buf(),
        header,
        raw: raw.to_vec(),
    })
}

impl Image {
    pub(super) fn load(path: &Path) -> Result<Self, UndoError> {
        let own = read_file(path)?;
        let mut entries = BTreeMap::new();
        let mut raw = Vec::new();
        if let Some(base) = &own.header.base {
            validate_event_id(base)?;
            let base = read_file(&path.with_file_name(base))?;
            if base.header.base.is_some() {
                return Err(damaged(
                    &base.path,
                    "a base image must not have its own base",
                ));
            }
            add_entries(&base, raw.len(), &mut entries)?;
            raw.push(base.raw);
            for rel in &own.header.absent {
                entries.remove(rel);
            }
        }
        add_entries(&own, raw.len(), &mut entries)?;
        raw.push(own.raw);
        Ok(Self {
            path: own.path,
            header: own.header,
            raw,
            entries,
        })
    }

    pub(super) fn manifest(&self) -> SnapshotManifest {
        let file = self.path.to_string_lossy().into_owned();
        let group = |prefix: &str| {
            self.entries
                .iter()
                .filter(|(rel, _)| rel.starts_with(prefix))
                .map(|(rel, (id, _))| UndoSnapshotRef {
                    file: file.clone(),
                    rel: rel.clone(),
                    state_hash: id.to_string(),
                })
                .collect::<Vec<_>>()
        };
        SnapshotManifest {
            version: SNAPSHOT_VERSION,
            kind: SNAPSHOT_KIND.to_owned(),
            created_at: self.header.created_at.clone(),
            repo_root: self.header.repo_root.clone(),
            worktree: self.header.worktree.clone(),
            head: self.header.head.clone(),
            ref_name: self.header.ref_name.clone(),
            state_hash: self.header.state_hash.clone(),
            workspace_files: group("workspace/"),
            worktree_files: group("worktree/"),
            deleted_worktree_files: self.header.deleted.clone(),
            sidequests: group("sidequests.json"),
        }
    }

    pub(super) fn rels(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    pub(super) fn needs_git(&self) -> bool {
        self.entries
            .values()
            .any(|(_, source)| matches!(source, Source::Blob))
    }

    pub(super) fn commit(&self) -> Option<Oid> {
        self.header.commit.as_deref()?.parse().ok()
    }

    /// Checks all raw content, and that Git still has every blob. A read checks the blob content.
    pub(super) fn check(&self, repository: Option<&Repository>) -> io::Result<()> {
        let objects = repository
            .map(Repository::odb)
            .transpose()
            .map_err(io::Error::other)?;
        for (rel, (id, source)) in &self.entries {
            match source {
                Source::Raw { .. } => drop(self.read(rel, None)?),
                Source::Blob if objects.as_ref().is_some_and(|odb| odb.exists(*id)) => {}
                Source::Blob => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("Git object {id} for {rel:?} is missing"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Returns the exact saved bytes. The content hash is checked on every read.
    pub(super) fn read(&self, rel: &str, repository: Option<&Repository>) -> io::Result<Vec<u8>> {
        let invalid = |reason: String| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("saved recovery data for {rel:?} is damaged: {reason}"),
            )
        };
        let Some((id, source)) = self.entries.get(rel) else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("snapshot payload is missing: {rel}"),
            ));
        };
        let bytes = match source {
            Source::Raw { file, start, end } => self
                .raw
                .get(*file)
                .and_then(|raw| raw.get(*start..*end))
                .ok_or_else(|| invalid("its bytes are out of range".to_owned()))?
                .to_vec(),
            Source::Blob => {
                let repository =
                    repository.ok_or_else(|| invalid("its repository is missing".to_owned()))?;
                repository
                    .find_blob(*id)
                    .map_err(|error| invalid(format!("object {id}: {}", error.message())))?
                    .content()
                    .to_vec()
            }
        };
        let actual = blob_id(&bytes).map_err(|error| invalid(error.message().to_owned()))?;
        if actual != *id {
            return Err(invalid(format!("expected {id}, found {actual}")));
        }
        Ok(bytes)
    }
}

fn add_entries(
    file: &ImageFile,
    index: usize,
    entries: &mut BTreeMap<String, (Oid, Source)>,
) -> Result<(), UndoError> {
    let parse = |rel: &str, id: &str| {
        validate_archive_path(rel)?;
        id.parse::<Oid>()
            .map_err(|error| damaged(&file.path, format!("invalid id for {rel:?}: {error}")))
    };
    for (rel, id) in &file.header.blobs {
        entries.insert(rel.clone(), (parse(rel, id)?, Source::Blob));
    }
    for (rel, (id, offset, length)) in &file.header.raw {
        let range = usize::try_from(*offset).ok().zip(
            offset
                .checked_add(*length)
                .and_then(|end| usize::try_from(end).ok()),
        );
        let Some((start, end)) = range.filter(|(_, end)| *end <= file.raw.len()) else {
            return Err(damaged(&file.path, format!("{rel:?} is outside the image")));
        };
        let source = Source::Raw {
            file: index,
            start,
            end,
        };
        entries.insert(rel.clone(), (parse(rel, id)?, source));
    }
    Ok(())
}

/// Writes an image in one atomic step.
///
/// `base` names a sibling image with the same lifetime. Entries with identical content are not
/// written again.
pub(crate) fn write_recovery_image(
    path: &Path,
    manifest: &SnapshotManifest,
    entries: &[ImageEntry<'_>],
    base: Option<&Path>,
    commit: Option<Oid>,
) -> Result<(), UndoError> {
    let base = base.map(Image::load).transpose()?;
    // An image that has a base cannot itself be a base.
    let base = base.filter(|image| image.header.base.is_none());
    let mut header = ImageHeader {
        created_at: manifest.created_at.clone(),
        repo_root: manifest.repo_root.clone(),
        worktree: manifest.worktree.clone(),
        head: manifest.head.clone(),
        ref_name: manifest.ref_name.clone(),
        state_hash: manifest.state_hash.clone(),
        commit: commit.map(|id| id.to_string()),
        deleted: manifest.deleted_worktree_files.clone(),
        ..ImageHeader::default()
    };
    let mut raw = Vec::new();
    let mut offsets = BTreeMap::new();
    for entry in entries {
        let id = entry.id;
        if base
            .as_ref()
            .and_then(|image| image.entries.get(&entry.rel))
            .is_some_and(|(saved, _)| *saved == id)
        {
            continue;
        }
        if entry.in_git {
            header.blobs.insert(entry.rel.clone(), id.to_string());
            continue;
        }
        let offset = *offsets.entry(id).or_insert_with(|| {
            let offset = raw.len() as u64;
            raw.extend_from_slice(&entry.bytes);
            offset
        });
        let length = entry.bytes.len() as u64;
        header
            .raw
            .insert(entry.rel.clone(), (id.to_string(), offset, length));
    }
    if let Some(base) = &base {
        let present = entries
            .iter()
            .map(|entry| entry.rel.as_str())
            .collect::<HashSet<_>>();
        header.absent = base
            .rels()
            .filter(|rel| !present.contains(rel))
            .map(str::to_owned)
            .collect();
        header.base = base
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
    }
    let header = serde_json::to_vec(&header).map_err(|source| SidecarError::Write {
        path: path.to_path_buf(),
        source: Box::new(source),
    })?;
    let mut bytes = format!("{IMAGE_MAGIC}{}\n", hex_digest(Sha256::digest(&header))).into_bytes();
    bytes.extend_from_slice(&header);
    bytes.push(b'\n');
    bytes.extend_from_slice(&raw);
    sidecar::write_bytes_atomic(path, &bytes)?;
    Ok(())
}
