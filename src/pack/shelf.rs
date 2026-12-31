use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::dpk::{
    decode_archive, encode_archive, DpkAction, DpkError, DpkManifest, DpkPayloads, DpkRecord,
};
use crate::workspace_paths::WorkspacePaths;
use uuid::Uuid;

pub use crate::dpk::{DpkAction as ShelfAction, DpkFileType as ShelfFileType};

/// The provenance key for the commit that was HEAD when the shelf was saved.
pub(crate) const BASE_COMMIT: &str = "BaseCommit";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShelfMetadata {
    pub port: String,
    pub user: String,
    pub client: String,
    pub datime: i64,
    pub descriptions: Vec<String>,
    pub provenance: BTreeMap<String, String>,
}

impl ShelfMetadata {
    pub fn new(
        port: impl Into<String>,
        user: impl Into<String>,
        client: impl Into<String>,
        datime: i64,
        descriptions: Vec<String>,
    ) -> Self {
        Self {
            port: port.into(),
            user: user.into(),
            client: client.into(),
            datime,
            descriptions,
            provenance: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShelfFileRecord {
    pub action: ShelfAction,
    pub file_type: ShelfFileType,
    pub depot_path: String,
    pub changed: Option<Vec<u8>>,
    pub original: Option<Vec<u8>>,
    /// The depot path that this added file was renamed from.
    pub moved_from: Option<String>,
}

impl ShelfFileRecord {
    pub fn new(
        action: ShelfAction,
        file_type: ShelfFileType,
        depot_path: impl Into<String>,
        changed: Option<Vec<u8>>,
        original: Option<Vec<u8>>,
    ) -> Self {
        Self {
            action,
            file_type,
            depot_path: depot_path.into(),
            changed,
            original,
            moved_from: None,
        }
    }

    pub fn with_moved_from(mut self, depot_path: impl Into<String>) -> Self {
        self.moved_from = Some(depot_path.into());
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShelfArchive {
    pub metadata: ShelfMetadata,
    pub files: Vec<ShelfFileRecord>,
}

impl ShelfArchive {
    pub fn new(metadata: ShelfMetadata, files: Vec<ShelfFileRecord>) -> Self {
        Self { metadata, files }
    }

    /// Lists one record for each opened file. A rename has two records, so that a reader without
    /// rename support still sees a complete change. This leaves out the delete record of the pair.
    pub fn opened_files(&self) -> impl Iterator<Item = &ShelfFileRecord> {
        let sources = self
            .files
            .iter()
            .filter_map(|file| file.moved_from.as_deref())
            .collect::<HashSet<_>>();
        self.files.iter().filter(move |file| {
            file.action != DpkAction::Delete || !sources.contains(file.depot_path.as_str())
        })
    }

    fn normalized(&self) -> Self {
        let mut normalized = self.clone();
        normalized
            .files
            .sort_by(|left, right| left.depot_path.cmp(&right.depot_path));
        normalized
    }
}

#[derive(Debug)]
pub enum ShelfError {
    InvalidShelfId(String),
    Archive(DpkError),
    Read {
        path: PathBuf,
        source: io::Error,
    },
    Write {
        path: PathBuf,
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    Rename {
        path: PathBuf,
        temp_path: PathBuf,
        source: io::Error,
    },
    Remove {
        path: PathBuf,
        source: io::Error,
    },
    Verification {
        path: PathBuf,
        reason: String,
    },
    UnsupportedFacet {
        depot_path: String,
    },
}

impl fmt::Display for ShelfError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidShelfId(id) => write!(formatter, "invalid shelf id {id}"),
            Self::Archive(error) => error.fmt(formatter),
            Self::Read { path, source } => {
                write!(
                    formatter,
                    "could not read shelf archive {}: {source}",
                    path.display()
                )
            }
            Self::Write { path, source } => {
                write!(
                    formatter,
                    "could not write shelf archive {}: {source}",
                    path.display()
                )
            }
            Self::Rename {
                path,
                temp_path,
                source,
            } => write!(
                formatter,
                "could not replace shelf archive {} with {}: {source}",
                path.display(),
                temp_path.display()
            ),
            Self::Remove { path, source } => {
                write!(
                    formatter,
                    "could not remove shelf archive {}: {source}",
                    path.display()
                )
            }
            Self::Verification { path, reason } => {
                write!(
                    formatter,
                    "shelf archive verification failed for {}: {reason}",
                    path.display()
                )
            }
            Self::UnsupportedFacet { depot_path } => {
                write!(
                    formatter,
                    "shelf archive cannot store a diff facet for {depot_path}"
                )
            }
        }
    }
}

impl std::error::Error for ShelfError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Archive(error) => Some(error),
            Self::Read { source, .. } => Some(source),
            Self::Write { source, .. } => Some(source.as_ref()),
            Self::Rename { source, .. } => Some(source),
            Self::Remove { source, .. } => Some(source),
            Self::InvalidShelfId(_) | Self::Verification { .. } | Self::UnsupportedFacet { .. } => {
                None
            }
        }
    }
}

impl From<DpkError> for ShelfError {
    fn from(error: DpkError) -> Self {
        Self::Archive(error)
    }
}

pub fn encode_shelf_archive(archive: &ShelfArchive) -> Result<Vec<u8>, ShelfError> {
    let _sample = crate::perf::sample("archive:write");
    let normalized = archive.normalized();
    let mut records = Vec::with_capacity(normalized.files.len());
    for (index, file) in normalized.files.iter().enumerate() {
        let seqno = u32::try_from(index).map_err(|_| ShelfError::Verification {
            path: PathBuf::new(),
            reason: "shelf sequence number exceeds u32::MAX".to_owned(),
        })?;
        let base_rev = if matches!(file.action, DpkAction::Add) {
            0
        } else {
            1
        };
        records.push(DpkRecord::new(
            seqno,
            file.action.clone(),
            file.file_type.clone(),
            file.depot_path.clone(),
            base_rev,
            file.moved_from
                .clone()
                .unwrap_or_else(|| file.depot_path.clone()),
            DpkPayloads::new(file.original.clone(), file.changed.clone(), None),
        ));
    }
    let manifest = DpkManifest::new(
        normalized.metadata.port,
        normalized.metadata.user,
        normalized.metadata.client,
        normalized.metadata.datime,
        normalized.metadata.descriptions,
        records,
    );
    let mut manifest = manifest;
    manifest.provenance = normalized.metadata.provenance;
    Ok(encode_archive(&manifest)?)
}

pub fn decode_shelf_archive(bytes: &[u8]) -> Result<ShelfArchive, ShelfError> {
    let _sample = crate::perf::sample("archive:read");
    let archive = decode_archive(bytes)?;
    // WHY: Archives from other writers use the mapped path for a client path. Every `sd` that saves
    // renames also records the base commit.
    let has_renames = archive.manifest.provenance.contains_key(BASE_COMMIT);
    let mut files = Vec::with_capacity(archive.manifest.records.len());
    for record in archive.manifest.records {
        if record.diff.is_some() {
            return Err(ShelfError::UnsupportedFacet {
                depot_path: record.depot_path,
            });
        }
        let moved = has_renames
            && record.action == DpkAction::Add
            && record.mapped_path != record.depot_path;
        files.push(ShelfFileRecord {
            moved_from: moved.then_some(record.mapped_path),
            action: record.action,
            file_type: record.file_type,
            depot_path: record.depot_path,
            changed: record.changed,
            original: record.orig,
        });
    }
    Ok(ShelfArchive {
        metadata: ShelfMetadata {
            port: archive.manifest.port,
            user: archive.manifest.user,
            client: archive.manifest.client,
            datime: archive.manifest.datime,
            descriptions: archive.manifest.descriptions,
            provenance: archive.manifest.provenance,
        },
        files,
    })
}

pub fn read_shelf_archive(
    paths: &WorkspacePaths,
    shelf_id: &str,
) -> Result<ShelfArchive, ShelfError> {
    let path = shelf_path(paths, shelf_id)?;
    read_shelf_archive_path(&path)
}

pub fn read_shelf_archive_path(path: &Path) -> Result<ShelfArchive, ShelfError> {
    let bytes = fs::read(path).map_err(|source| ShelfError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    decode_shelf_archive(&bytes)
}

pub fn is_valid_shelf_id(shelf_id: &str) -> bool {
    let bytes = shelf_id.as_bytes();
    bytes.len() == 12
        && bytes[0] == b's'
        && bytes[1] == b'-'
        && bytes[2..].iter().all(|byte| {
            matches!(
                byte,
                b'0'..=b'9'
                    | b'a'..=b'h'
                    | b'j'..=b'k'
                    | b'm'..=b'n'
                    | b'p'..=b't'
                    | b'v'..=b'z'
            )
        })
}

pub fn mint_shelf_id(mut exists: impl FnMut(&str) -> bool) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

    loop {
        let bytes = Uuid::new_v4().into_bytes();
        let mut groups = [0u8; 10];
        let mut bit_index = 0;
        for group in &mut groups {
            let byte_index = bit_index / 8;
            let bit_offset = bit_index % 8;
            let mut value = bytes[byte_index] >> bit_offset;
            if bit_offset > 0 {
                value |= bytes[byte_index + 1] << (8 - bit_offset);
            }
            *group = ALPHABET[(value & 0x1f) as usize];
            bit_index += 5;
        }
        let mut candidate = String::from("s-");
        candidate.push_str(&String::from_utf8_lossy(&groups));
        if !exists(&candidate) {
            return candidate;
        }
    }
}

pub fn write_shelf_archive(
    paths: &WorkspacePaths,
    shelf_id: &str,
    archive: &ShelfArchive,
) -> Result<(), ShelfError> {
    let path = shelf_path(paths, shelf_id)?;
    let bytes = encode_shelf_archive(archive)?;
    write_bytes_atomic(&path, &bytes)?;
    let restored = read_shelf_archive_path(&path)?;
    if restored != archive.normalized() {
        return Err(ShelfError::Verification {
            path,
            reason: "reread archive differs from the requested shelf".to_owned(),
        });
    }
    Ok(())
}

pub fn remove_shelf_archive(paths: &WorkspacePaths, shelf_id: &str) -> Result<(), ShelfError> {
    let path = shelf_path(paths, shelf_id)?;
    fs::remove_file(&path).map_err(|source| ShelfError::Remove { path, source })
}

fn shelf_path(paths: &WorkspacePaths, shelf_id: &str) -> Result<PathBuf, ShelfError> {
    if shelf_id.is_empty()
        || shelf_id == "."
        || shelf_id == ".."
        || shelf_id.contains('/')
        || shelf_id.contains('\\')
        || shelf_id.contains(':')
    {
        return Err(ShelfError::InvalidShelfId(shelf_id.to_owned()));
    }
    Ok(paths.shelf_archive_path(shelf_id))
}

fn write_bytes_atomic(path: &Path, contents: &[u8]) -> Result<(), ShelfError> {
    let _sample = crate::perf::sample("state:write");
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|source| ShelfError::Write {
            path: path.to_path_buf(),
            source: Box::new(source),
        })?;
    }

    let mut temp_path = next_temp_path(path);
    let mut file = loop {
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp_path)
        {
            Ok(file) => break file,
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
                temp_path = next_temp_path(path);
            }
            Err(source) => {
                return Err(ShelfError::Write {
                    path: path.to_path_buf(),
                    source: Box::new(source),
                });
            }
        }
    };

    if let Err(source) = file.write_all(contents).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temp_path);
        return Err(ShelfError::Write {
            path: path.to_path_buf(),
            source: Box::new(source),
        });
    }
    drop(file);
    let backup_path = if path.exists() {
        let backup_path = next_temp_path(path);
        if let Err(source) = fs::rename(path, &backup_path) {
            let _ = fs::remove_file(&temp_path);
            return Err(ShelfError::Rename {
                path: path.to_path_buf(),
                temp_path,
                source,
            });
        }
        Some(backup_path)
    } else {
        None
    };
    if let Err(source) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        if let Some(backup_path) = backup_path {
            let _ = fs::rename(backup_path, path);
        }
        return Err(ShelfError::Rename {
            path: path.to_path_buf(),
            temp_path,
            source,
        });
    }
    if let Some(backup_path) = backup_path {
        fs::remove_file(&backup_path).map_err(|source| ShelfError::Rename {
            path: path.to_path_buf(),
            temp_path: backup_path,
            source,
        })?;
    }
    Ok(())
}

fn next_temp_path(path: &Path) -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut candidate = path.as_os_str().to_os_string();
    candidate.push(format!(".tmp.{timestamp}.{counter}"));
    PathBuf::from(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dpk::DpkFileType;
    use crate::test_support::{Required, RequiredErr};
    use std::fs;
    use std::io::{Cursor, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    use zip::{write::SimpleFileOptions, ZipWriter};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn paths(name: &str) -> WorkspacePaths {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        WorkspacePaths::new(std::env::temp_dir().join(format!("soda-rs-shelf-{name}-{id}")))
    }

    fn metadata() -> ShelfMetadata {
        let mut metadata = ShelfMetadata::new(
            "perforce:1666",
            "marcus",
            "client",
            1_758_000_000,
            vec![
                "description line 1".to_owned(),
                "description line 2".to_owned(),
            ],
        );
        metadata
            .provenance
            .insert("BlockedOperations".to_owned(), "submit".to_owned());
        metadata
    }

    fn remove_root(paths: &WorkspacePaths) {
        fs::remove_dir_all(paths.root())
            .or_else(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    Ok(())
                } else {
                    Err(error)
                }
            })
            .required("test root should be removed");
    }

    fn legacy_shelf_fixture(version: u8) -> Vec<u8> {
        let manifest = match version {
            1 => concat!(
                "VerSDPak:1\n",
                "User:marcus\n",
                "Client:client\n",
                "Datime:1758000000\n",
                "Description:legacy description\n",
                "Description:second line\n",
                "X-Soda-BlockedOperations:submit\n",
                "00:edit:text://depot/legacy.txt:1\n",
                "01:add:binary://depot/payload.bin:0\n",
            ),
            2 => concat!(
                "VerSDPak:2\n",
                "User:marcus\n",
                "Client:client\n",
                "Datime:1758000000\n",
                "Description:legacy description\n",
                "Description:second line\n",
                "X-Soda-BlockedOperations:submit\n",
                "00:edit:text://depot/legacy.txt:1://client/legacy.txt\n",
                "01:add:binary://depot/payload.bin:0://client/payload.bin\n",
            ),
            3 => concat!(
                "VerSDPak:3\n",
                "Port:perforce:1666\n",
                "User:marcus\n",
                "Client:client\n",
                "Datime:1758000000\n",
                "Description:legacy description\n",
                "Description:second line\n",
                "X-Soda-BlockedOperations:submit\n",
                "00:edit:text://depot/legacy.txt:1://client/legacy.txt\n",
                "01:add:binary://depot/payload.bin:0://client/payload.bin\n",
            ),
            6 => concat!(
                "VerSDPak:6\n",
                "Port:perforce:1666\n",
                "User:marcus\n",
                "Client:client\n",
                "Datime:1758000000\n",
                "Description:legacy description\n",
                "Description:second line\n",
                "X-Soda-BlockedOperations:submit\n",
                "00:edit:text:oc_://depot/legacy.txt:1://client/legacy.txt\n",
                "01:add:binary:_c_://depot/payload.bin:0://client/payload.bin\n",
            ),
            other => panic!("unsupported fixture version {other}"),
        };

        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("_MANIFEST", SimpleFileOptions::default())
            .required("manifest entry should start");
        writer
            .write_all(manifest.as_bytes())
            .required("manifest entry should write");
        for (name, contents) in [
            ("00_legacy.txt_v1", b"original\r\n".as_slice()),
            ("00_legacy.txt_v1_changed", b"changed\r\n".as_slice()),
            ("01_payload.bin_v0_changed", &[0, 255, 1, 0][..]),
        ] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .required("facet entry should start");
            writer
                .write_all(contents)
                .required("facet entry should write");
        }
        writer
            .finish()
            .required("fixture archive should finish")
            .into_inner()
    }

    #[test]
    fn add_edit_delete_facets_round_trip_with_exact_text_and_binary_bytes() {
        let archive = ShelfArchive::new(
            metadata(),
            vec![
                ShelfFileRecord::new(
                    ShelfAction::Edit,
                    ShelfFileType::Text,
                    "//depot/edit.txt",
                    Some(b"changed\r\n".to_vec()),
                    Some(b"original\n".to_vec()),
                ),
                ShelfFileRecord::new(
                    ShelfAction::Add,
                    ShelfFileType::Binary,
                    "//depot/add.bin",
                    Some(vec![0, 255, 1]),
                    None,
                ),
                ShelfFileRecord::new(
                    ShelfAction::Delete,
                    ShelfFileType::Text,
                    "//depot/delete.txt",
                    None,
                    Some(b"delete\n".to_vec()),
                ),
                ShelfFileRecord::new(
                    ShelfAction::Delete,
                    ShelfFileType::Binary,
                    "//depot/delete.bin",
                    None,
                    None,
                ),
            ],
        );

        let bytes = encode_shelf_archive(&archive).required("shelf should encode");
        let decoded = decode_shelf_archive(&bytes).required("shelf should decode");

        assert_eq!(decoded, archive.normalized());
        let dpk = decode_archive(&bytes).required("DPK should decode");
        assert_eq!(
            dpk.manifest
                .records
                .iter()
                .map(|record| (record.depot_path.as_str(), record.ocd.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("//depot/add.bin", "_c_"),
                ("//depot/delete.bin", "___"),
                ("//depot/delete.txt", "o__"),
                ("//depot/edit.txt", "oc_"),
            ]
        );
    }

    #[test]
    fn legacy_and_current_dpk_versions_decode_as_shelf_archives() {
        for version in [1_u8, 2, 3, 6] {
            let decoded = decode_shelf_archive(&legacy_shelf_fixture(version))
                .required("cross-version shelf fixture should decode");
            let expected_port = if version <= 2 {
                String::new()
            } else {
                "perforce:1666".to_owned()
            };
            let mut expected_provenance = BTreeMap::new();
            expected_provenance.insert("BlockedOperations".to_owned(), "submit".to_owned());
            let expected = ShelfArchive::new(
                ShelfMetadata {
                    port: expected_port,
                    user: "marcus".to_owned(),
                    client: "client".to_owned(),
                    datime: 1_758_000_000,
                    descriptions: vec!["legacy description".to_owned(), "second line".to_owned()],
                    provenance: expected_provenance,
                },
                vec![
                    ShelfFileRecord::new(
                        ShelfAction::Edit,
                        ShelfFileType::Text,
                        "//depot/legacy.txt",
                        Some(b"changed\r\n".to_vec()),
                        Some(b"original\r\n".to_vec()),
                    ),
                    ShelfFileRecord::new(
                        ShelfAction::Add,
                        ShelfFileType::Binary,
                        "//depot/payload.bin",
                        Some(vec![0, 255, 1, 0]),
                        None,
                    ),
                ],
            );
            assert_eq!(decoded, expected);
        }
    }

    #[test]
    fn write_and_reread_replaces_archive_atomically() {
        let paths = paths("atomic");
        let first = ShelfArchive::new(
            metadata(),
            vec![ShelfFileRecord::new(
                ShelfAction::Add,
                ShelfFileType::Text,
                "//depot/first.txt",
                Some(b"first".to_vec()),
                None,
            )],
        );
        let second = ShelfArchive::new(
            metadata(),
            vec![ShelfFileRecord::new(
                ShelfAction::Add,
                ShelfFileType::Text,
                "//depot/second.txt",
                Some(b"second".to_vec()),
                None,
            )],
        );

        write_shelf_archive(&paths, "shelf-1", &first).required("first archive should write");
        write_shelf_archive(&paths, "shelf-1", &second).required("second archive should replace");
        let path = paths.shelf_archive_path("shelf-1");
        let bytes = fs::read(&path).required("archive bytes should exist");
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        assert_eq!(
            read_shelf_archive(&paths, "shelf-1").required("archive should reread"),
            second
        );
        remove_root(&paths);
    }

    #[test]
    fn invalid_shelf_ids_and_diff_facets_fail_without_fallbacks() {
        let paths = paths("invalid");
        let archive = ShelfArchive::new(
            metadata(),
            vec![ShelfFileRecord::new(
                ShelfAction::Add,
                ShelfFileType::Text,
                "//depot/a.txt",
                Some(b"a".to_vec()),
                None,
            )],
        );
        assert!(matches!(
            read_shelf_archive(&paths, "../escape"),
            Err(ShelfError::InvalidShelfId(_))
        ));

        let mut dpk = DpkManifest::new(
            "p:1",
            "u",
            "c",
            1,
            Vec::new(),
            vec![DpkRecord::new(
                0,
                DpkAction::Edit,
                DpkFileType::Text,
                "//depot/a.txt",
                1,
                "//depot/a.txt",
                DpkPayloads::new(
                    Some(b"a".to_vec()),
                    Some(b"b".to_vec()),
                    Some(b"diff".to_vec()),
                ),
            )],
        );
        dpk.version = 6;
        let bytes = encode_archive(&dpk).required("DPK with diff should encode");
        assert!(matches!(
            decode_shelf_archive(&bytes),
            Err(ShelfError::UnsupportedFacet { .. })
        ));
        let _ = archive;
        remove_root(&paths);
    }

    #[test]
    fn missing_archive_reports_the_exact_workspace_path() {
        let paths = paths("missing");
        let error = read_shelf_archive(&paths, "missing").required_err("missing archive must fail");
        match error {
            ShelfError::Read { path, .. } => assert_eq!(path, paths.shelf_archive_path("missing")),
            other => panic!("unexpected error: {other:?}"),
        }
        remove_root(&paths);
    }
}
