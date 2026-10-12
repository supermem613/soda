use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{self, BufReader, Cursor, Read, Seek, Write as IoWrite};
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const LEGACY_WRITTEN_VERSION: u8 = 6;
const WIDE_WRITTEN_VERSION: u8 = 7;
const LEGACY_MAX_SEQUENCE: u32 = 99;
const FACET_THRESHOLD: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DpkAction {
    Edit,
    Add,
    Delete,
    Branch,
    Integrate,
}

impl DpkAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Add => "add",
            Self::Delete => "delete",
            Self::Branch => "branch",
            Self::Integrate => "integrate",
        }
    }

    fn parse(value: &str) -> Result<Self, DpkError> {
        match value {
            "edit" => Ok(Self::Edit),
            "add" => Ok(Self::Add),
            "delete" => Ok(Self::Delete),
            "branch" => Err(DpkError::UnsupportedAction(value.to_owned())),
            "integrate" => Err(DpkError::UnsupportedAction(value.to_owned())),
            _ => Err(DpkError::UnsupportedAction(value.to_owned())),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DpkFileType {
    Text,
    Binary,
}

impl DpkFileType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Binary => "binary",
        }
    }

    fn parse(value: &str) -> Result<Self, DpkError> {
        match value {
            "text" => Ok(Self::Text),
            "binary" => Ok(Self::Binary),
            _ => Err(DpkError::UnsupportedType(value.to_owned())),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DpkRecord {
    pub seqno: u32,
    pub action: DpkAction,
    pub file_type: DpkFileType,
    pub ocd: String,
    pub depot_path: String,
    pub base_rev: u32,
    pub mapped_path: String,
    pub orig: Option<Vec<u8>>,
    pub changed: Option<Vec<u8>>,
    pub diff: Option<Vec<u8>>,
}

impl DpkRecord {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        seqno: u32,
        action: DpkAction,
        file_type: DpkFileType,
        depot_path: impl Into<String>,
        base_rev: u32,
        mapped_path: impl Into<String>,
        orig: Option<Vec<u8>>,
        changed: Option<Vec<u8>>,
        diff: Option<Vec<u8>>,
    ) -> Self {
        let ocd = canonical_ocd(&action, &file_type, diff.is_some());
        Self {
            seqno,
            action,
            file_type,
            ocd: ocd.to_owned(),
            depot_path: depot_path.into(),
            base_rev,
            mapped_path: mapped_path.into(),
            orig,
            changed,
            diff,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DpkManifest {
    pub version: u8,
    pub port: String,
    pub user: String,
    pub client: String,
    pub datime: i64,
    pub descriptions: Vec<String>,
    pub provenance: BTreeMap<String, String>,
    pub records: Vec<DpkRecord>,
}

impl DpkManifest {
    pub fn new(
        port: impl Into<String>,
        user: impl Into<String>,
        client: impl Into<String>,
        datime: i64,
        descriptions: Vec<String>,
        records: Vec<DpkRecord>,
    ) -> Self {
        let version = if records
            .iter()
            .any(|record| record.seqno > LEGACY_MAX_SEQUENCE)
        {
            WIDE_WRITTEN_VERSION
        } else {
            LEGACY_WRITTEN_VERSION
        };
        Self {
            version,
            port: port.into(),
            user: user.into(),
            client: client.into(),
            datime,
            descriptions,
            provenance: BTreeMap::new(),
            records,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DpkArchive {
    pub manifest: DpkManifest,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DpkDiffRecord {
    pub seqno: u32,
    pub action: String,
    pub file_type: String,
    pub ocd: String,
    pub depot_path: String,
    pub base_rev: u32,
    pub mapped_path: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DpkDiffArchive {
    pub version: u8,
    pub port: String,
    pub user: String,
    pub client: String,
    pub datime: i64,
    pub descriptions: Vec<String>,
    pub provenance: BTreeMap<String, String>,
    pub records: Vec<DpkDiffRecord>,
    pub entry_names: BTreeSet<String>,
    pub entries: BTreeMap<String, Vec<u8>>,
}

#[derive(Debug)]
pub enum DpkError {
    Read { path: PathBuf, source: io::Error },
    Write { path: PathBuf, source: io::Error },
    Zip(zip::result::ZipError),
    InvalidArchive(String),
    InvalidManifest(String),
    InvalidRecord { seqno: Option<u32>, reason: String },
    UnsupportedVersion(u8),
    UnsupportedAction(String),
    UnsupportedType(String),
    UnsupportedIntegration(String),
    MissingFacet(String),
    UnexpectedFacet(String),
}

impl fmt::Display for DpkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(
                    formatter,
                    "could not read DPK archive {}: {source}",
                    path.display()
                )
            }
            Self::Write { path, source } => {
                write!(
                    formatter,
                    "could not write DPK archive {}: {source}",
                    path.display()
                )
            }
            Self::Zip(source) => write!(formatter, "invalid DPK ZIP archive: {source}"),
            Self::InvalidArchive(reason) => write!(formatter, "invalid DPK archive: {reason}"),
            Self::InvalidManifest(reason) => write!(formatter, "invalid DPK manifest: {reason}"),
            Self::InvalidRecord { seqno, reason } => match seqno {
                Some(seqno) => write!(formatter, "invalid DPK record {seqno:02}: {reason}"),
                None => write!(formatter, "invalid DPK record: {reason}"),
            },
            Self::UnsupportedVersion(version) => {
                write!(
                    formatter,
                    "unsupported DPK version {version}; supported versions are 1, 2, 3, 6, and 7"
                )
            }
            Self::UnsupportedAction(action) => {
                write!(formatter, "unsupported DPK action {action}")
            }
            Self::UnsupportedType(file_type) => {
                write!(formatter, "unsupported DPK file type {file_type}")
            }
            Self::UnsupportedIntegration(record) => {
                write!(formatter, "unsupported DPK integration record: {record}")
            }
            Self::MissingFacet(name) => write!(formatter, "missing DPK facet {name}"),
            Self::UnexpectedFacet(name) => write!(formatter, "unexpected DPK archive entry {name}"),
        }
    }
}

impl std::error::Error for DpkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } | Self::Write { source, .. } => Some(source),
            Self::Zip(source) => Some(source),
            Self::InvalidArchive(_)
            | Self::InvalidManifest(_)
            | Self::InvalidRecord { .. }
            | Self::UnsupportedVersion(_)
            | Self::UnsupportedAction(_)
            | Self::UnsupportedType(_)
            | Self::UnsupportedIntegration(_)
            | Self::MissingFacet(_)
            | Self::UnexpectedFacet(_) => None,
        }
    }
}

impl From<zip::result::ZipError> for DpkError {
    fn from(error: zip::result::ZipError) -> Self {
        Self::Zip(error)
    }
}

pub fn encode_archive(manifest: &DpkManifest) -> Result<Vec<u8>, DpkError> {
    validate_manifest_for_write(manifest)?;

    let mut records = manifest.records.clone();
    records.sort_by_key(|record| record.seqno);

    let mut manifest_text = String::new();
    manifest_text.push_str(&format!("VerSDPak:{}\n", manifest.version));
    manifest_text.push_str(&format!("Port:{}\n", manifest.port));
    manifest_text.push_str(&format!("User:{}\n", manifest.user));
    manifest_text.push_str(&format!("Client:{}\n", manifest.client));
    manifest_text.push_str(&format!("Datime:{}\n", manifest.datime));
    for description in &manifest.descriptions {
        manifest_text.push_str(&format!("Description:{description}\n"));
    }
    for (key, value) in &manifest.provenance {
        validate_provenance_key(key)?;
        validate_header_value(value, &format!("X-Soda-{key}"))?;
        manifest_text.push_str(&format!("X-Soda-{key}:{value}\n"));
    }
    for record in &records {
        manifest_text.push_str(&format!(
            "{:02}:{}:{}:{}:{}:{}:{}\n",
            record.seqno,
            record.action.as_str(),
            record.file_type.as_str(),
            record.ocd,
            record.depot_path,
            record.base_rev,
            record.mapped_path
        ));
    }

    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    write_zip_entry(&mut writer, "_MANIFEST", manifest_text.as_bytes())?;
    for record in &records {
        let stem = facet_stem(record)?;
        if let Some(orig) = &record.orig {
            write_zip_entry(&mut writer, &stem, orig)?;
        }
        if let Some(changed) = &record.changed {
            write_zip_entry(&mut writer, &format!("{stem}_changed"), changed)?;
        }
        if let Some(diff) = &record.diff {
            write_zip_entry(&mut writer, &format!("{stem}_diff"), diff)?;
        }
    }
    Ok(writer.finish()?.into_inner())
}

pub fn decode_archive(bytes: &[u8]) -> Result<DpkArchive, DpkError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut entries = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().to_owned();
        if !name.is_ascii() {
            return Err(DpkError::InvalidArchive(format!(
                "entry name {name:?} is not ASCII"
            )));
        }
        let mut contents = Vec::new();
        entry.read_to_end(&mut contents).map_err(|error| {
            DpkError::InvalidArchive(format!("could not read archive entry {name}: {error}"))
        })?;
        if entries.insert(name.clone(), contents).is_some() {
            return Err(DpkError::InvalidArchive(format!(
                "duplicate archive entry {name}"
            )));
        }
    }

    let manifest_bytes = entries
        .remove("_MANIFEST")
        .ok_or_else(|| DpkError::InvalidArchive("missing _MANIFEST entry".to_owned()))?;
    let manifest_text = String::from_utf8(manifest_bytes)
        .map_err(|_| DpkError::InvalidManifest("manifest is not ASCII".to_owned()))?;
    if !manifest_text.is_ascii() {
        return Err(DpkError::InvalidManifest(
            "manifest is not ASCII".to_owned(),
        ));
    }
    let mut manifest = parse_manifest(&manifest_text)?;

    for record in &mut manifest.records {
        let stem = facet_stem(record)?;
        if has_facet(&record.ocd, 0) {
            record.orig = Some(
                entries
                    .remove(&stem)
                    .ok_or_else(|| DpkError::MissingFacet(stem.clone()))?,
            );
        }
        if has_facet(&record.ocd, 1) {
            let name = format!("{stem}_changed");
            record.changed = Some(
                entries
                    .remove(&name)
                    .ok_or_else(|| DpkError::MissingFacet(name.clone()))?,
            );
        }
        if has_facet(&record.ocd, 2) {
            let name = format!("{stem}_diff");
            record.diff = Some(
                entries
                    .remove(&name)
                    .ok_or_else(|| DpkError::MissingFacet(name.clone()))?,
            );
        }
        validate_record_shape(record)?;
    }

    if let Some((name, _)) = entries.into_iter().next() {
        return Err(DpkError::UnexpectedFacet(name));
    }

    Ok(DpkArchive { manifest })
}

pub fn read_archive(path: &Path) -> Result<DpkArchive, DpkError> {
    let bytes = fs::read(path).map_err(|source| DpkError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    decode_archive(&bytes)
}

pub fn read_archive_for_diff(path: &Path) -> Result<DpkDiffArchive, DpkError> {
    let file = fs::File::open(path).map_err(|source| DpkError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    read_archive_for_diff_with_reader(path, BufReader::new(file))
}

pub fn decode_archive_for_diff(bytes: &[u8]) -> Result<DpkDiffArchive, DpkError> {
    decode_archive_for_diff_reader(Cursor::new(bytes), None)
}

fn read_archive_for_diff_with_reader<R: Read + Seek>(
    path: &Path,
    reader: R,
) -> Result<DpkDiffArchive, DpkError> {
    decode_archive_for_diff_reader(reader, Some(path))
}

fn decode_archive_for_diff_reader<R: Read + Seek>(
    reader: R,
    read_path: Option<&Path>,
) -> Result<DpkDiffArchive, DpkError> {
    let mut archive = ZipArchive::new(SourceTrackingReader(reader))
        .map_err(|error| map_zip_error(error, read_path))?;
    let mut entry_names = BTreeSet::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| map_zip_error(error, read_path))?;
        let name = entry.name().to_owned();
        if !name.is_ascii() {
            return Err(DpkError::InvalidArchive(format!(
                "entry name {name:?} is not ASCII"
            )));
        }
        if !entry_names.insert(name.clone()) {
            return Err(DpkError::InvalidArchive(format!(
                "duplicate archive entry {name}"
            )));
        }
    }
    if !entry_names.contains("_MANIFEST") {
        return Err(DpkError::InvalidArchive(
            "missing _MANIFEST entry".to_owned(),
        ));
    }
    let manifest_bytes = read_archive_entry(&mut archive, "_MANIFEST", read_path)?;
    let manifest_text = String::from_utf8(manifest_bytes)
        .map_err(|_| DpkError::InvalidManifest("manifest is not ASCII".to_owned()))?;
    if !manifest_text.is_ascii() {
        return Err(DpkError::InvalidManifest(
            "manifest is not ASCII".to_owned(),
        ));
    }
    let manifest = parse_diff_manifest(&manifest_text)?;
    let mut entries = BTreeMap::new();
    for record in &manifest.records {
        let stem = format!(
            "{:02}_{}_v{}",
            record.seqno,
            record.depot_path.rsplit('/').next().unwrap_or_default(),
            record.base_rev
        );
        for (facet_index, name) in [
            stem.clone(),
            format!("{stem}_changed"),
            format!("{stem}_diff"),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = if manifest.version >= 6 {
                facet_present(&record.ocd, facet_index).unwrap_or(false)
            } else {
                entry_names.contains(&name)
            };
            if selected && entry_names.contains(&name) {
                entries.insert(
                    name.clone(),
                    read_archive_entry(&mut archive, &name, read_path)?,
                );
            }
        }
    }
    Ok(DpkDiffArchive {
        version: manifest.version,
        port: manifest.port,
        user: manifest.user,
        client: manifest.client,
        datime: manifest.datime,
        descriptions: manifest.descriptions,
        provenance: manifest.provenance,
        records: manifest.records,
        entry_names,
        entries,
    })
}

pub(crate) fn facet_present(ocd: &str, index: usize) -> Option<bool> {
    if ocd.is_empty() {
        return None;
    }
    let expected = match index {
        0 => b'o',
        1 => b'c',
        2 => b'd',
        _ => return None,
    };
    Some(ocd.as_bytes().get(index).copied() == Some(expected))
}

fn read_archive_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    read_path: Option<&Path>,
) -> Result<Vec<u8>, DpkError> {
    let mut entry = archive
        .by_name(name)
        .map_err(|error| map_zip_error(error, read_path))?;
    let mut contents = Vec::new();
    entry
        .read_to_end(&mut contents)
        .map_err(|error| map_archive_entry_read_error(name, error, read_path))?;
    Ok(contents)
}

#[derive(Debug)]
struct SourceReadError(io::Error);

impl fmt::Display for SourceReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for SourceReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.get_ref().map(|source| source as _)
    }
}

struct SourceTrackingReader<R>(R);

impl<R> Read for SourceTrackingReader<R>
where
    R: Read,
{
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0
            .read(buffer)
            .map_err(|source| io::Error::new(source.kind(), SourceReadError(source)))
    }
}

impl<R> Seek for SourceTrackingReader<R>
where
    R: Seek,
{
    fn seek(&mut self, position: std::io::SeekFrom) -> io::Result<u64> {
        self.0
            .seek(position)
            .map_err(|source| io::Error::new(source.kind(), SourceReadError(source)))
    }
}

fn map_zip_error(error: zip::result::ZipError, read_path: Option<&Path>) -> DpkError {
    let Some(path) = read_path else {
        return DpkError::Zip(error);
    };
    match error {
        zip::result::ZipError::Io(source) => match take_source_read_error(source) {
            Ok(source) => DpkError::Read {
                path: path.to_path_buf(),
                source,
            },
            Err(source) => DpkError::Zip(zip::result::ZipError::Io(source)),
        },
        error => DpkError::Zip(error),
    }
}

fn map_archive_entry_read_error(
    name: &str,
    error: io::Error,
    read_path: Option<&Path>,
) -> DpkError {
    let message = error.to_string();
    if let Some(path) = read_path {
        if let Ok(source) = take_source_read_error(error) {
            return DpkError::Read {
                path: path.to_path_buf(),
                source,
            };
        }
    }
    DpkError::InvalidArchive(format!("could not read archive entry {name}: {message}"))
}

fn take_source_read_error(error: io::Error) -> Result<io::Error, io::Error> {
    let is_source_error = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<SourceReadError>())
        .is_some();
    if !is_source_error {
        return Err(error);
    }
    match error
        .into_inner()
        .and_then(|source| source.downcast::<SourceReadError>().ok())
    {
        Some(source) => Ok(source.0),
        None => Err(io::Error::other("source read error wrapper was lost")),
    }
}

pub fn write_archive(path: &Path, manifest: &DpkManifest) -> Result<(), DpkError> {
    let bytes = encode_archive(manifest)?;
    fs::write(path, bytes).map_err(|source| DpkError::Write {
        path: path.to_path_buf(),
        source,
    })
}

struct DpkDiffManifest {
    version: u8,
    port: String,
    user: String,
    client: String,
    datime: i64,
    descriptions: Vec<String>,
    provenance: BTreeMap<String, String>,
    records: Vec<DpkDiffRecord>,
}

fn parse_diff_manifest(text: &str) -> Result<DpkDiffManifest, DpkError> {
    let mut version = None;
    let mut port = None;
    let mut user = None;
    let mut client = None;
    let mut datime = None;
    let mut descriptions = Vec::new();
    let mut provenance = BTreeMap::new();
    let mut records = Vec::new();
    let mut sequences = BTreeMap::new();
    let mut saw_record = false;

    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            continue;
        }
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| DpkError::InvalidManifest(format!("line has no colon: {line}")))?;
        if is_decimal(key) {
            saw_record = true;
            let parsed_version = version.ok_or_else(|| {
                DpkError::InvalidManifest("record appears before VerSDPak".to_owned())
            })?;
            let record = parse_diff_record(parsed_version, key, value)?;
            if sequences.insert(record.seqno, ()).is_some() {
                return Err(DpkError::InvalidManifest(format!(
                    "duplicate record sequence {}",
                    record.seqno
                )));
            }
            records.push(record);
            continue;
        }
        if key.as_bytes().first().is_some_and(u8::is_ascii_digit) && key.contains('+') {
            let fields = value.split(':').collect::<Vec<_>>();
            if !(fields.len() == 4 || fields.len() == 5) {
                return Err(DpkError::InvalidManifest(format!(
                    "integration record {key} has {} fields; expected 4 or 5",
                    fields.len()
                )));
            }
            let key_parts = key.split('+').collect::<Vec<_>>();
            if key_parts.len() != 2 || !is_decimal(key_parts[0]) || !is_decimal(key_parts[1]) {
                return Err(DpkError::InvalidManifest(format!(
                    "malformed integration record key {key}"
                )));
            }
            for (index, field) in fields.iter().enumerate() {
                if field.is_empty() {
                    return Err(DpkError::InvalidManifest(format!(
                        "integration record {key} has an empty field at {index}"
                    )));
                }
            }
            continue;
        }
        if saw_record {
            return Err(DpkError::InvalidManifest(format!(
                "header {key} appears after a record"
            )));
        }
        match key {
            "VerSDPak" => {
                if version.is_some() {
                    return Err(DpkError::InvalidManifest(
                        "duplicate VerSDPak header".to_owned(),
                    ));
                }
                let parsed = value.parse::<u8>().map_err(|_| {
                    DpkError::InvalidManifest(format!("invalid VerSDPak value {value}"))
                })?;
                if !(1..=7).contains(&parsed) {
                    return Err(DpkError::UnsupportedVersion(parsed));
                }
                version = Some(parsed);
            }
            "Port" => set_once(&mut port, value, "Port")?,
            "User" => set_once(&mut user, value, "User")?,
            "Client" => set_once(&mut client, value, "Client")?,
            "Datime" => {
                if datime.is_some() {
                    return Err(DpkError::InvalidManifest(
                        "duplicate Datime header".to_owned(),
                    ));
                }
                datime = Some(value.parse::<i64>().map_err(|_| {
                    DpkError::InvalidManifest(format!("invalid Datime value {value}"))
                })?);
            }
            "Description" => descriptions.push(value.to_owned()),
            _ if key.starts_with("X-Soda-") => {
                let provenance_key = key.trim_start_matches("X-Soda-");
                validate_provenance_key(provenance_key)?;
                if provenance
                    .insert(provenance_key.to_owned(), value.to_owned())
                    .is_some()
                {
                    return Err(DpkError::InvalidManifest(format!(
                        "duplicate provenance header {key}"
                    )));
                }
            }
            _ => return Err(DpkError::InvalidManifest(format!("unknown header {key}"))),
        }
    }

    let version =
        version.ok_or_else(|| DpkError::InvalidManifest("missing VerSDPak".to_owned()))?;
    let port = port.unwrap_or_default();
    if version >= 3 && port.is_empty() {
        return Err(DpkError::InvalidManifest(
            "missing required Port header".to_owned(),
        ));
    }
    let datime =
        datime.ok_or_else(|| DpkError::InvalidManifest("missing Datime header".to_owned()))?;
    if datime <= 0 {
        return Err(DpkError::InvalidManifest(
            "missing or invalid Datime header".to_owned(),
        ));
    }
    Ok(DpkDiffManifest {
        version,
        port,
        user: user.ok_or_else(|| DpkError::InvalidManifest("missing User header".to_owned()))?,
        client: client
            .ok_or_else(|| DpkError::InvalidManifest("missing Client header".to_owned()))?,
        datime,
        descriptions,
        provenance,
        records,
    })
}

fn parse_diff_record(version: u8, seq_text: &str, value: &str) -> Result<DpkDiffRecord, DpkError> {
    let seqno = if version == WIDE_WRITTEN_VERSION {
        parse_sequence(version, seq_text)?
    } else {
        if !is_decimal(seq_text) {
            return Err(DpkError::InvalidManifest(format!(
                "record sequence {seq_text} is not decimal"
            )));
        }
        seq_text
            .parse::<u32>()
            .map_err(|_| DpkError::InvalidManifest(format!("invalid record sequence {seq_text}")))?
    };
    let fields = value.split(':').collect::<Vec<_>>();
    let (action, file_type, ocd, depot_path, base_rev, mapped_path) = if version >= 6 {
        if fields.len() != 6 {
            return Err(DpkError::InvalidManifest(format!(
                "version-{version} record {seqno} expects 6 fields, got {}",
                fields.len()
            )));
        }
        (
            fields[0], fields[1], fields[2], fields[3], fields[4], fields[5],
        )
    } else {
        match fields.len() {
            4 => (fields[0], fields[1], "", fields[2], fields[3], fields[2]),
            5 => (fields[0], fields[1], "", fields[2], fields[3], fields[4]),
            count => {
                return Err(DpkError::InvalidManifest(format!(
                    "version-{version} record {seqno} expects 4 or 5 fields, got {count}"
                )));
            }
        }
    };
    if action.is_empty() || file_type.is_empty() || depot_path.is_empty() || mapped_path.is_empty()
    {
        return Err(DpkError::InvalidManifest(format!(
            "record {seqno} has an empty required field"
        )));
    }
    if !depot_path.starts_with("//") {
        return Err(DpkError::InvalidManifest(format!(
            "record {seqno} depot path is not a depot path"
        )));
    }
    if version >= 6 {
        validate_diff_ocd(ocd, seqno)?;
    }
    let base_rev = base_rev.parse::<u32>().map_err(|_| {
        DpkError::InvalidManifest(format!(
            "record {seqno} base revision is not a decimal integer"
        ))
    })?;
    Ok(DpkDiffRecord {
        seqno,
        action: action.to_owned(),
        file_type: file_type.to_owned(),
        ocd: ocd.to_owned(),
        depot_path: depot_path.to_owned(),
        base_rev,
        mapped_path: mapped_path.to_owned(),
    })
}

fn validate_diff_ocd(ocd: &str, seqno: u32) -> Result<(), DpkError> {
    if ocd.len() != 3 {
        return Err(DpkError::InvalidManifest(format!(
            "record {seqno} OCD must contain exactly three characters"
        )));
    }
    for (index, marker) in ocd.bytes().enumerate() {
        let expected = match index {
            0 => b'o',
            1 => b'c',
            2 => b'd',
            _ => unreachable!("OCD length was checked"),
        };
        if marker != expected && !matches!(marker, b'_' | b'-' | b'~') {
            return Err(DpkError::InvalidManifest(format!(
                "record {seqno} OCD contains an invalid facet marker"
            )));
        }
    }
    Ok(())
}

fn write_zip_entry(
    writer: &mut ZipWriter<Cursor<Vec<u8>>>,
    name: &str,
    contents: &[u8],
) -> Result<(), DpkError> {
    let options =
        SimpleFileOptions::default().compression_method(if contents.len() > FACET_THRESHOLD {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        });
    writer.start_file(name, options)?;
    writer
        .write_all(contents)
        .map_err(|source| DpkError::Write {
            path: PathBuf::from(name),
            source,
        })
}

fn parse_manifest(text: &str) -> Result<DpkManifest, DpkError> {
    let mut version = None;
    let mut port = None;
    let mut user = None;
    let mut client = None;
    let mut datime = None;
    let mut descriptions = Vec::new();
    let mut provenance = BTreeMap::new();
    let mut records = Vec::new();
    let mut saw_record = false;

    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            continue;
        }
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| DpkError::InvalidManifest(format!("line has no colon: {line}")))?;
        if is_decimal(key) {
            saw_record = true;
            let parsed_version = version.ok_or_else(|| {
                DpkError::InvalidManifest("record appears before VerSDPak".to_owned())
            })?;
            records.push(parse_record(parsed_version, key, value)?);
            continue;
        }
        if key.as_bytes().first().is_some_and(u8::is_ascii_digit) && key.contains('+') {
            return Err(DpkError::UnsupportedIntegration(line.to_owned()));
        }
        if saw_record {
            return Err(DpkError::InvalidManifest(format!(
                "header {key} appears after a record"
            )));
        }
        match key {
            "VerSDPak" => {
                if version.is_some() {
                    return Err(DpkError::InvalidManifest(
                        "duplicate VerSDPak header".to_owned(),
                    ));
                }
                let parsed = value.parse::<u8>().map_err(|_| {
                    DpkError::InvalidManifest(format!("invalid VerSDPak value {value}"))
                })?;
                if !matches!(parsed, 1 | 2 | 3 | 6 | 7) {
                    return Err(DpkError::UnsupportedVersion(parsed));
                }
                version = Some(parsed);
            }
            "Port" => set_once(&mut port, value, "Port")?,
            "User" => set_once(&mut user, value, "User")?,
            "Client" => set_once(&mut client, value, "Client")?,
            "Datime" => {
                if datime.is_some() {
                    return Err(DpkError::InvalidManifest(
                        "duplicate Datime header".to_owned(),
                    ));
                }
                datime = Some(value.parse::<i64>().map_err(|_| {
                    DpkError::InvalidManifest(format!("invalid Datime value {value}"))
                })?);
            }
            "Description" => descriptions.push(value.to_owned()),
            _ if key.starts_with("X-Soda-") => {
                let provenance_key = key.trim_start_matches("X-Soda-");
                validate_provenance_key(provenance_key)?;
                if provenance
                    .insert(provenance_key.to_owned(), value.to_owned())
                    .is_some()
                {
                    return Err(DpkError::InvalidManifest(format!(
                        "duplicate provenance header {key}"
                    )));
                }
            }
            _ => return Err(DpkError::InvalidManifest(format!("unknown header {key}"))),
        }
    }

    let version =
        version.ok_or_else(|| DpkError::InvalidManifest("missing VerSDPak".to_owned()))?;
    if version >= 3 && port.is_none() {
        return Err(DpkError::InvalidManifest(
            "missing required Port header".to_owned(),
        ));
    }
    let manifest = DpkManifest {
        version,
        port: port.unwrap_or_default(),
        user: user.ok_or_else(|| DpkError::InvalidManifest("missing User header".to_owned()))?,
        client: client
            .ok_or_else(|| DpkError::InvalidManifest("missing Client header".to_owned()))?,
        datime: datime
            .ok_or_else(|| DpkError::InvalidManifest("missing Datime header".to_owned()))?,
        descriptions,
        provenance,
        records,
    };
    validate_manifest_record_shapes(&manifest)?;
    Ok(manifest)
}

fn parse_record(version: u8, seq_text: &str, value: &str) -> Result<DpkRecord, DpkError> {
    let seqno = parse_sequence(version, seq_text)?;
    let fields = value.split(':').collect::<Vec<_>>();
    let (action_text, type_text, ocd, depot_path, base_text, mapped_path) = match version {
        1 => {
            if fields.len() != 4 {
                return Err(invalid_record(
                    Some(seqno),
                    "version 1 records have four fields after seqno",
                ));
            }
            (fields[0], fields[1], None, fields[2], fields[3], fields[2])
        }
        2 | 3 => {
            if fields.len() != 5 {
                return Err(invalid_record(
                    Some(seqno),
                    "version 2 and 3 records have five fields after seqno",
                ));
            }
            (fields[0], fields[1], None, fields[2], fields[3], fields[4])
        }
        6 | 7 => {
            if fields.len() != 6 {
                return Err(invalid_record(
                    Some(seqno),
                    "version 6 and 7 records have six fields after seqno",
                ));
            }
            (
                fields[0],
                fields[1],
                Some(fields[2]),
                fields[3],
                fields[4],
                fields[5],
            )
        }
        other => return Err(DpkError::UnsupportedVersion(other)),
    };
    let action = DpkAction::parse(action_text)?;
    let file_type = DpkFileType::parse(type_text)?;
    let base_rev = base_text.parse::<u32>().map_err(|_| {
        invalid_record(
            Some(seqno),
            format!("base revision is not a positive integer: {base_text}"),
        )
    })?;
    let ocd = ocd
        .map(str::to_owned)
        .unwrap_or_else(|| canonical_ocd(&action, &file_type, false).to_owned());
    let record = DpkRecord {
        seqno,
        action,
        file_type,
        ocd,
        depot_path: depot_path.to_owned(),
        base_rev,
        mapped_path: mapped_path.to_owned(),
        orig: None,
        changed: None,
        diff: None,
    };
    validate_record_shape(&record)?;
    Ok(record)
}

fn validate_manifest_for_write(manifest: &DpkManifest) -> Result<(), DpkError> {
    let expected_version = if manifest
        .records
        .iter()
        .any(|record| record.seqno > LEGACY_MAX_SEQUENCE)
    {
        WIDE_WRITTEN_VERSION
    } else {
        LEGACY_WRITTEN_VERSION
    };
    if manifest.version != expected_version {
        return Err(DpkError::InvalidManifest(format!(
            "soda writes VerSDPak:{expected_version} for these sequence IDs, found {}",
            manifest.version,
        )));
    }
    validate_header_value(&manifest.port, "Port")?;
    validate_header_value(&manifest.user, "User")?;
    validate_header_value(&manifest.client, "Client")?;
    for description in &manifest.descriptions {
        validate_header_value(description, "Description")?;
    }
    for key in manifest.provenance.keys() {
        validate_provenance_key(key)?;
    }
    validate_manifest_records(manifest)
}

fn validate_manifest_records(manifest: &DpkManifest) -> Result<(), DpkError> {
    validate_manifest_record_shapes(manifest)?;
    for record in &manifest.records {
        validate_record(record)?;
    }
    Ok(())
}

fn validate_manifest_record_shapes(manifest: &DpkManifest) -> Result<(), DpkError> {
    let mut sequences = BTreeMap::new();
    for record in &manifest.records {
        if manifest.version != WIDE_WRITTEN_VERSION && record.seqno > LEGACY_MAX_SEQUENCE {
            return Err(invalid_record(
                Some(record.seqno),
                "sequence number exceeds the two-digit range for this DPK version",
            ));
        }
        if sequences.insert(record.seqno, ()).is_some() {
            return Err(invalid_record(
                Some(record.seqno),
                "sequence number is duplicated",
            ));
        }
        validate_record_shape(record)?;
    }
    Ok(())
}

fn validate_record(record: &DpkRecord) -> Result<(), DpkError> {
    validate_record_shape(record)?;
    if record.ocd != canonical_ocd(&record.action, &record.file_type, record.diff.is_some()) {
        return Err(invalid_record(
            Some(record.seqno),
            format!(
                "OCD {} does not match record facets; expected {}",
                record.ocd,
                canonical_ocd(&record.action, &record.file_type, record.diff.is_some())
            ),
        ));
    }
    if has_facet(&record.ocd, 0) != record.orig.is_some()
        || has_facet(&record.ocd, 1) != record.changed.is_some()
        || has_facet(&record.ocd, 2) != record.diff.is_some()
    {
        return Err(invalid_record(
            Some(record.seqno),
            "OCD does not match supplied facet payloads",
        ));
    }
    Ok(())
}

fn validate_record_shape(record: &DpkRecord) -> Result<(), DpkError> {
    if record.depot_path.is_empty() || !record.depot_path.starts_with("//") {
        return Err(invalid_record(
            Some(record.seqno),
            "depot path must start with //",
        ));
    }
    if record.depot_path.contains(':')
        || record.depot_path.contains('\n')
        || record.depot_path.contains('\r')
        || !record.depot_path.is_ascii()
    {
        return Err(invalid_record(
            Some(record.seqno),
            "depot path must be ASCII and cannot contain separators",
        ));
    }
    if record.mapped_path.is_empty()
        || record.mapped_path.contains(':')
        || record.mapped_path.contains('\n')
        || record.mapped_path.contains('\r')
        || !record.mapped_path.is_ascii()
    {
        return Err(invalid_record(
            Some(record.seqno),
            "mapped path must be non-empty ASCII without colons or newlines",
        ));
    }
    if record.base_rev == 0 && !matches!(record.action, DpkAction::Add) {
        return Err(invalid_record(
            Some(record.seqno),
            "edit and delete records require a positive base revision",
        ));
    }
    if matches!(record.action, DpkAction::Add) && record.base_rev != 0 {
        return Err(invalid_record(
            Some(record.seqno),
            "add records require base revision 0",
        ));
    }
    validate_ocd(record)?;
    let valid_action_ocd = match record.action {
        DpkAction::Edit => matches!(record.ocd.as_str(), "oc_" | "ocd"),
        DpkAction::Add => matches!(record.ocd.as_str(), "_c_" | "_cd"),
        DpkAction::Delete => {
            matches!(
                (&record.file_type, record.ocd.as_str()),
                (DpkFileType::Text, "o__") | (DpkFileType::Binary, "___")
            )
        }
        DpkAction::Branch | DpkAction::Integrate => false,
    };
    if !valid_action_ocd {
        return Err(invalid_record(
            Some(record.seqno),
            format!(
                "OCD {} is not supported for this action and type",
                record.ocd
            ),
        ));
    }
    Ok(())
}

fn validate_ocd(record: &DpkRecord) -> Result<(), DpkError> {
    let chars = record.ocd.as_bytes();
    if chars.len() != 3 {
        return Err(invalid_record(
            Some(record.seqno),
            "OCD must contain exactly three characters",
        ));
    }
    for (index, character) in chars.iter().copied().enumerate() {
        let present = match index {
            0 => character == b'o',
            1 => character == b'c',
            2 => character == b'd',
            _ => false,
        };
        if !present && !matches!(character, b'_' | b'-' | b'~') {
            return Err(invalid_record(
                Some(record.seqno),
                "OCD contains an invalid facet marker",
            ));
        }
    }
    Ok(())
}

fn facet_stem(record: &DpkRecord) -> Result<String, DpkError> {
    let leaf = record
        .depot_path
        .rsplit('/')
        .next()
        .filter(|leaf| !leaf.is_empty())
        .ok_or_else(|| invalid_record(Some(record.seqno), "depot path has no leaf name"))?;
    if !leaf.is_ascii()
        || leaf
            .chars()
            .any(|character| matches!(character, ':' | '\\' | '\n' | '\r'))
    {
        return Err(invalid_record(
            Some(record.seqno),
            "leaf name must be ASCII and cannot contain separators",
        ));
    }
    Ok(format!("{:02}_{leaf}_v{}", record.seqno, record.base_rev))
}

fn canonical_ocd(action: &DpkAction, file_type: &DpkFileType, has_diff: bool) -> &'static str {
    match action {
        DpkAction::Edit => {
            if has_diff {
                "ocd"
            } else {
                "oc_"
            }
        }
        DpkAction::Add => {
            if has_diff {
                "_cd"
            } else {
                "_c_"
            }
        }
        DpkAction::Delete => match file_type {
            DpkFileType::Text => "o__",
            DpkFileType::Binary => "___",
        },
        DpkAction::Branch | DpkAction::Integrate => "___",
    }
}

fn has_facet(ocd: &str, index: usize) -> bool {
    ocd.as_bytes().get(index).copied()
        == Some(match index {
            0 => b'o',
            1 => b'c',
            2 => b'd',
            _ => 0,
        })
}

fn parse_sequence(version: u8, value: &str) -> Result<u32, DpkError> {
    if version == WIDE_WRITTEN_VERSION {
        if !(2..=10).contains(&value.len()) || !is_decimal(value) {
            return Err(invalid_record(
                None,
                "version 7 sequence number must be a canonical unsigned 32-bit decimal value padded to at least two digits",
            ));
        }
    } else if !matches!(version, 1 | 2 | 3 | 6) || value.len() != 2 || !is_decimal(value) {
        return Err(invalid_record(
            None,
            "sequence number must be a zero-padded two-digit decimal value",
        ));
    }
    let sequence = value
        .parse::<u32>()
        .map_err(|_| invalid_record(None, "invalid sequence number"))?;
    if version == WIDE_WRITTEN_VERSION && format!("{sequence:02}") != value {
        return Err(invalid_record(
            Some(sequence),
            "version 7 sequence number is not canonically padded",
        ));
    }
    if version != WIDE_WRITTEN_VERSION && sequence > LEGACY_MAX_SEQUENCE {
        return Err(invalid_record(
            Some(sequence),
            "sequence number exceeds the two-digit range",
        ));
    }
    Ok(sequence)
}

fn is_decimal(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn set_once(target: &mut Option<String>, value: &str, header: &str) -> Result<(), DpkError> {
    if target.is_some() {
        return Err(DpkError::InvalidManifest(format!(
            "duplicate {header} header"
        )));
    }
    *target = Some(value.to_owned());
    Ok(())
}

fn validate_header_value(value: &str, header: &str) -> Result<(), DpkError> {
    if value.contains('\n') || value.contains('\r') || !value.is_ascii() {
        return Err(DpkError::InvalidManifest(format!(
            "{header} value must be ASCII and cannot contain newlines"
        )));
    }
    Ok(())
}

fn validate_provenance_key(key: &str) -> Result<(), DpkError> {
    if key.is_empty()
        || !key.is_ascii()
        || key.contains(':')
        || key.contains('\n')
        || key.contains('\r')
    {
        return Err(DpkError::InvalidManifest(format!(
            "provenance key {key:?} is not a valid ASCII header name"
        )));
    }
    Ok(())
}

fn invalid_record(seqno: Option<u32>, reason: impl Into<String>) -> DpkError {
    DpkError::InvalidRecord {
        seqno,
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Required, RequiredErr};
    use std::fs;
    use std::io::{Read, Seek, SeekFrom};
    use std::ops::Range;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::{cell::RefCell, rc::Rc};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn record(
        seqno: u32,
        action: DpkAction,
        file_type: DpkFileType,
        depot_path: &str,
        orig: Option<&[u8]>,
        changed: Option<&[u8]>,
    ) -> DpkRecord {
        let base_rev = if action == DpkAction::Add { 0 } else { 1 };
        DpkRecord::new(
            seqno,
            action,
            file_type,
            depot_path,
            base_rev,
            depot_path,
            orig.map(ToOwned::to_owned),
            changed.map(ToOwned::to_owned),
            None,
        )
    }

    fn temp_root(name: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("soda-rs-dpk-{name}-{id}"))
    }

    fn raw_archive(manifest: &str) -> Vec<u8> {
        raw_archive_with_entries(manifest, &[])
    }

    fn raw_archive_with_entries(manifest: &str, entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("_MANIFEST", SimpleFileOptions::default())
            .required("manifest entry should start");
        writer
            .write_all(manifest.as_bytes())
            .required("manifest entry should write");
        for (name, contents) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .required("facet entry should start");
            writer
                .write_all(contents)
                .required("facet entry should write");
        }
        writer
            .finish()
            .required("archive should finish")
            .into_inner()
    }

    struct NoWholeReader {
        inner: Cursor<Vec<u8>>,
    }

    impl Read for NoWholeReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.inner.read(buffer)
        }

        fn read_to_end(&mut self, _buffer: &mut Vec<u8>) -> io::Result<usize> {
            Err(io::Error::other(
                "whole-reader materialization is forbidden in this test",
            ))
        }
    }

    impl Seek for NoWholeReader {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.inner.seek(position)
        }
    }

    struct FailingReader;

    impl Read for FailingReader {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("forced archive read failure"))
        }
    }

    impl Seek for FailingReader {
        fn seek(&mut self, _position: SeekFrom) -> io::Result<u64> {
            Err(io::Error::other("forced archive seek failure"))
        }
    }

    #[derive(Clone)]
    struct ReadTrace(Rc<RefCell<Vec<Range<u64>>>>);

    struct RecordingReader {
        inner: Cursor<Vec<u8>>,
        trace: ReadTrace,
    }

    impl Read for RecordingReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let start = self.inner.position();
            let read = self.inner.read(buffer)?;
            if read != 0 {
                self.trace.0.borrow_mut().push(start..start + read as u64);
            }
            Ok(read)
        }
    }

    impl Seek for RecordingReader {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.inner.seek(position)
        }
    }

    fn overlaps(reads: &[Range<u64>], target: Range<u64>) -> bool {
        reads
            .iter()
            .any(|read| read.start < target.end && target.start < read.end)
    }

    fn pseudo_random_bytes(length: usize, mut state: u32) -> Vec<u8> {
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect()
    }

    #[test]
    fn manifest_round_trip_preserves_descriptions_and_exact_facets() {
        let mut manifest = DpkManifest::new(
            "perforce:1666",
            "marcus",
            "client",
            1_758_000_000,
            vec!["first line".to_owned(), "second line".to_owned()],
            vec![
                record(
                    2,
                    DpkAction::Delete,
                    DpkFileType::Binary,
                    "//depot/delete.bin",
                    None,
                    None,
                ),
                record(
                    0,
                    DpkAction::Edit,
                    DpkFileType::Text,
                    "//depot/edit.txt",
                    Some(b"old\r\n"),
                    Some(b"new\n"),
                ),
                record(
                    1,
                    DpkAction::Add,
                    DpkFileType::Binary,
                    "//depot/new.bin",
                    None,
                    Some(&[0, 255, 1]),
                ),
            ],
        );
        assert_eq!(manifest.version, 6);
        manifest
            .provenance
            .insert("BlockedOperations".to_owned(), "submit".to_owned());

        let bytes = encode_archive(&manifest).required("archive should encode");
        let decoded = decode_archive(&bytes).required("archive should decode");

        assert_eq!(decoded.manifest, {
            let mut expected = manifest.clone();
            expected.records.sort_by_key(|record| record.seqno);
            expected
        });
        let mut zip = ZipArchive::new(Cursor::new(bytes)).required("zip should open");
        let mut names = Vec::new();
        for index in 0..zip.len() {
            names.push(
                zip.by_index(index)
                    .required("entry should open")
                    .name()
                    .to_owned(),
            );
        }
        assert_eq!(
            names,
            vec![
                "_MANIFEST",
                "00_edit.txt_v1",
                "00_edit.txt_v1_changed",
                "01_new.bin_v0_changed",
            ]
        );
    }

    #[test]
    fn large_facets_use_deflate_and_small_facets_preserve_bytes() {
        let large = vec![b'x'; FACET_THRESHOLD + 1];
        let manifest = DpkManifest::new(
            "p:1",
            "u",
            "c",
            1,
            Vec::new(),
            vec![record(
                0,
                DpkAction::Add,
                DpkFileType::Text,
                "//depot/large.txt",
                None,
                Some(&large),
            )],
        );
        let bytes = encode_archive(&manifest).required("archive should encode");
        let mut zip = ZipArchive::new(Cursor::new(bytes.as_slice())).required("zip should open");
        let entry = zip
            .by_name("00_large.txt_v0_changed")
            .required("facet should exist");
        assert_eq!(entry.compression(), CompressionMethod::Deflated);
        let second_bytes =
            encode_archive(&manifest).required("archive should encode a second time");
        assert_eq!(bytes, second_bytes);
        let decoded = decode_archive(&second_bytes).required("archive should decode");
        assert_eq!(decoded.manifest.records[0].changed, Some(large));
    }

    #[test]
    fn small_facets_use_store_and_preserve_binary_bytes() {
        let mut binary = [0u8; FACET_THRESHOLD];
        binary[1] = 0xff;
        binary[2] = 0x01;
        let manifest = DpkManifest::new(
            "p:1",
            "u",
            "c",
            1,
            Vec::new(),
            vec![record(
                0,
                DpkAction::Add,
                DpkFileType::Binary,
                "//depot/small.bin",
                None,
                Some(&binary),
            )],
        );
        let bytes = encode_archive(&manifest).required("archive should encode");
        let mut zip = ZipArchive::new(Cursor::new(bytes.as_slice())).required("zip should open");
        let mut entry = zip
            .by_name("00_small.bin_v0_changed")
            .required("facet should exist");
        assert_eq!(entry.compression(), CompressionMethod::Stored);
        let mut contents = Vec::new();
        entry
            .read_to_end(&mut contents)
            .required("facet should read");
        assert_eq!(contents, binary);

        let decoded = decode_archive(
            &encode_archive(&manifest).required("archive should encode a second time"),
        )
        .required("archive should decode");
        assert_eq!(decoded.manifest.records[0].changed, Some(binary.to_vec()));
        assert_eq!(decoded.manifest.records[0].file_type, DpkFileType::Binary);
    }

    #[test]
    fn wide_sequence_values_use_version7_and_preserve_numeric_ids() {
        let sequence_ids = [99, 100, 999, 1000, u32::MAX];
        let records = sequence_ids
            .iter()
            .map(|seqno| {
                record(
                    *seqno,
                    DpkAction::Add,
                    DpkFileType::Binary,
                    &format!("//depot/file-{seqno}.bin"),
                    None,
                    Some(&[0, 255, *seqno as u8]),
                )
            })
            .collect();
        let manifest = DpkManifest::new("p:1", "u", "c", 1, Vec::new(), records);
        assert_eq!(manifest.version, 7);

        let bytes = encode_archive(&manifest).required("wide archive should encode");
        let decoded = decode_archive(&bytes).required("wide archive should decode");
        assert_eq!(decoded.manifest.version, 7);
        assert_eq!(
            decoded
                .manifest
                .records
                .iter()
                .map(|record| record.seqno)
                .collect::<Vec<_>>(),
            sequence_ids
        );
        for seqno in sequence_ids {
            let expected_name = format!("{seqno:02}_file-{seqno}.bin_v0_changed");
            let mut zip =
                ZipArchive::new(Cursor::new(bytes.as_slice())).required("zip should open");
            assert!(
                zip.by_name(&expected_name).is_ok(),
                "missing {expected_name}"
            );
        }

        let diff = decode_archive_for_diff(&bytes).required("wide diff should decode");
        assert_eq!(diff.version, 7);
        assert_eq!(
            diff.records
                .iter()
                .map(|record| record.seqno)
                .collect::<Vec<_>>(),
            sequence_ids
        );
    }

    #[test]
    fn version7_rejects_noncanonical_duplicate_and_overflow_sequences() {
        for sequence in ["1", "001", "0100", "4294967296", "+1", " 1", "1 "] {
            let manifest = format!(
                "VerSDPak:7\nPort:p:1\nUser:u\nClient:c\nDatime:1\n{sequence}:delete:binary:___://depot/file.bin:1://depot/file.bin\n"
            );
            assert!(
                decode_archive(&raw_archive(&manifest)).is_err(),
                "noncanonical sequence {sequence:?} should fail"
            );
        }

        let duplicate = raw_archive(
            "VerSDPak:7\nPort:p:1\nUser:u\nClient:c\nDatime:1\n99:delete:binary:___://depot/a.bin:1://depot/a.bin\n99:delete:binary:___://depot/b.bin:1://depot/b.bin\n",
        );
        assert!(matches!(
            decode_archive(&duplicate).required_err("duplicate sequence should fail"),
            DpkError::InvalidRecord { .. }
        ));

        let legacy_wide = raw_archive(
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n100:delete:binary:___://depot/file.bin:1://depot/file.bin\n",
        );
        assert!(matches!(
            decode_archive(&legacy_wide).required_err("legacy wide sequence should fail"),
            DpkError::InvalidRecord { .. }
        ));
    }

    #[test]
    fn malformed_and_unsupported_manifests_fail_explicitly() {
        let unsupported = raw_archive(
            "VerSDPak:5\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text://depot/a:1://depot/a\n",
        );
        assert!(matches!(
            decode_archive(&unsupported).required_err("version five must fail"),
            DpkError::UnsupportedVersion(5)
        ));

        let integration = raw_archive(
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00+1:merge://depot/a:1:2\n",
        );
        assert!(matches!(
            decode_archive(&integration).required_err("integration must fail"),
            DpkError::UnsupportedIntegration(_)
        ));

        let bad_ocd = raw_archive(
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text:xx_: //depot/a:1://depot/a\n",
        );
        assert!(matches!(
            decode_archive(&bad_ocd).required_err("bad OCD must fail"),
            DpkError::InvalidRecord { .. }
        ));

        let non_ascii =
            raw_archive("VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\nDescription:café\n");
        assert!(matches!(
            decode_archive(&non_ascii).required_err("non-ASCII manifest must fail"),
            DpkError::InvalidManifest(reason) if reason == "manifest is not ASCII"
        ));
    }

    #[test]
    fn malformed_facet_layouts_fail_before_decode() {
        let manifest =
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text:oc_://depot/a.txt:1://client/a.txt\n";

        let missing_orig =
            raw_archive_with_entries(manifest, &[("00_a.txt_v1_changed", b"new\n".as_slice())]);
        assert!(matches!(
            decode_archive(&missing_orig).required_err("missing orig must fail"),
            DpkError::MissingFacet(name) if name == "00_a.txt_v1"
        ));

        let unexpected = raw_archive_with_entries(
            manifest,
            &[
                ("00_a.txt_v1", b"old\n".as_slice()),
                ("00_a.txt_v1_changed", b"new\n".as_slice()),
                ("00_a.txt_v1_diff", b"diff\n".as_slice()),
            ],
        );
        assert!(matches!(
            decode_archive(&unexpected).required_err("unexpected diff must fail"),
            DpkError::UnexpectedFacet(name) if name == "00_a.txt_v1_diff"
        ));
    }

    #[test]
    fn cross_version_fixtures_decode_with_expected_facets() {
        let fixtures = [
            (
                1,
                "VerSDPak:1\nUser:u\nClient:c\nDatime:1\n00:edit:text://depot/a.txt:1\n",
                vec![
                    ("00_a.txt_v1", b"old\n".as_slice()),
                    ("00_a.txt_v1_changed", b"new\n".as_slice()),
                ],
                "oc_",
                "old\n",
                "new\n",
            ),
            (
                2,
                "VerSDPak:2\nUser:u\nClient:c\nDatime:1\n00:add:text://depot/a.txt:0://client/a.txt\n",
                vec![("00_a.txt_v0_changed", b"new\n".as_slice())],
                "_c_",
                "",
                "new\n",
            ),
            (
                3,
                "VerSDPak:3\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text://depot/a.txt:1://client/a.txt\n",
                vec![
                    ("00_a.txt_v1", b"old\n".as_slice()),
                    ("00_a.txt_v1_changed", b"new\n".as_slice()),
                ],
                "oc_",
                "old\n",
                "new\n",
            ),
            (
                6,
                "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:edit:text:oc_://depot/a.txt:1://client/a.txt\n",
                vec![
                    ("00_a.txt_v1", b"old\n".as_slice()),
                    ("00_a.txt_v1_changed", b"new\n".as_slice()),
                ],
                "oc_",
                "old\n",
                "new\n",
            ),
        ];

        for (version, manifest, entries, ocd, orig, changed) in fixtures {
            let archive = raw_archive_with_entries(manifest, &entries);
            let decoded = decode_archive(&archive).required("fixture should decode");
            let record = &decoded.manifest.records[0];
            assert_eq!(decoded.manifest.version, version);
            assert_eq!(record.ocd, ocd);
            assert_eq!(
                record.orig.as_deref(),
                (!orig.is_empty()).then_some(orig.as_bytes())
            );
            assert_eq!(record.changed.as_deref(), Some(changed.as_bytes()));
        }
    }

    #[test]
    fn file_backed_diff_read_retains_large_referenced_facet_only() {
        let root = temp_root("large-diff");
        fs::create_dir_all(&root).required("test root should be created");
        let path = root.join("large.dpk");
        const BUFFERED_READER_CHUNK: usize = 8 * 1024;
        let referenced: Vec<u8> = (0..(BUFFERED_READER_CHUNK + 1))
            .map(|index| ((index * 19 + 7) % 256) as u8)
            .collect();
        let unreferenced = b"unreferenced facet\n"
            .repeat(BUFFERED_READER_CHUNK / "unreferenced facet\n".len() + 1);
        let manifest =
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:add:binary:_c_://depot/large.bin:0://client/large.bin\n";
        let bytes = raw_archive_with_entries(
            manifest,
            &[
                ("00_large.bin_v0", b"undeclared orig facet"),
                ("00_large.bin_v0_changed", &referenced),
                ("00_large.bin_v0_diff", b"undeclared diff facet"),
                ("unreferenced.bin", &unreferenced),
            ],
        );
        fs::write(&path, bytes).required("large archive should write");

        let decoded = read_archive_for_diff(&path).required("large archive should read");
        assert_eq!(decoded.records.len(), 1);
        assert_eq!(
            decoded.entries.get("00_large.bin_v0_changed"),
            Some(&referenced)
        );
        assert!(!decoded.entries.contains_key("00_large.bin_v0"));
        assert!(!decoded.entries.contains_key("00_large.bin_v0_diff"));
        assert!(decoded.entry_names.contains("unreferenced.bin"));
        assert!(!decoded.entries.contains_key("unreferenced.bin"));

        fs::remove_dir_all(root).required("test root should be removed");
    }

    #[test]
    fn diff_decoder_uses_seekable_reader_without_materializing_whole_input() {
        let manifest =
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:add:text:_c_://depot/a.txt:0://client/a.txt\n";
        let archive =
            raw_archive_with_entries(manifest, &[(("00_a.txt_v0_changed"), b"new\n".as_slice())]);
        let path = PathBuf::from("reader-backed.dpk");
        let decoded = read_archive_for_diff_with_reader(
            &path,
            NoWholeReader {
                inner: Cursor::new(archive),
            },
        )
        .required("reader-backed archive should decode");
        assert_eq!(decoded.entries["00_a.txt_v0_changed"], b"new\n");
    }

    #[test]
    fn file_backed_archive_reader_errors_remain_path_aware_reads() {
        let path = PathBuf::from("reader-failure.dpk");
        let error = read_archive_for_diff_with_reader(&path, FailingReader)
            .required_err("forced reader failure should fail");
        match error {
            DpkError::Read {
                path: error_path,
                source,
            } => {
                assert_eq!(error_path, path);
                assert_eq!(source.kind(), io::ErrorKind::Other);
            }
            other => panic!("reader failure changed classification: {other}"),
        }
    }

    #[test]
    fn diff_decoder_does_not_read_undeclared_facet_bytes() {
        let manifest =
            "VerSDPak:6\nPort:p:1\nUser:u\nClient:c\nDatime:1\n00:add:text:_c_://depot/a.txt:0://client/a.txt\n";
        let selected_name = "00_a.txt_v0_changed";
        let unselected_name = "00_a.txt_v0";
        let unselected_contents = b"undeclared facet\n".repeat(1024);
        let leading_padding = pseudo_random_bytes(128 * 1024, 0x1234_5678);
        let trailing_padding = pseudo_random_bytes(128 * 1024, 0x9abc_def0);
        let archive = raw_archive_with_entries(
            manifest,
            &[
                (selected_name, b"new\n".as_slice()),
                ("leading-padding.bin", leading_padding.as_slice()),
                (unselected_name, unselected_contents.as_slice()),
                ("trailing-padding.bin", trailing_padding.as_slice()),
            ],
        );
        let mut metadata =
            ZipArchive::new(Cursor::new(archive.clone())).required("metadata zip should open");
        let selected_range = {
            let selected = metadata
                .by_name(selected_name)
                .required("selected facet should exist");
            selected.data_start()..selected.data_start() + selected.compressed_size()
        };
        let unselected_range = {
            let unselected = metadata
                .by_name(unselected_name)
                .required("unselected facet should exist");
            unselected.data_start()..unselected.data_start() + unselected.compressed_size()
        };

        let trace = ReadTrace(Rc::new(RefCell::new(Vec::new())));
        let decoded = read_archive_for_diff_with_reader(
            Path::new("range-traced.dpk"),
            RecordingReader {
                inner: Cursor::new(archive),
                trace: trace.clone(),
            },
        )
        .required("range-traced archive should decode");
        assert_eq!(decoded.entries[selected_name], b"new\n");
        let reads = trace.0.borrow();
        assert!(overlaps(&reads, selected_range));
        assert!(
            !overlaps(&reads, unselected_range.clone()),
            "reads={reads:?}, unselected={unselected_range:?}"
        );
    }

    #[test]
    fn archive_path_round_trip_uses_exact_temp_root() {
        let root = temp_root("path");
        fs::create_dir_all(&root).required("test root should be created");
        let path = root.join("sample.dpk");
        let manifest = DpkManifest::new(
            "p:1",
            "u",
            "c",
            1,
            vec!["description".to_owned()],
            vec![record(
                0,
                DpkAction::Add,
                DpkFileType::Text,
                "//depot/a.txt",
                None,
                Some(b"a"),
            )],
        );
        write_archive(&path, &manifest).required("archive should write");
        assert_eq!(
            read_archive(&path).required("archive should read").manifest,
            manifest
        );
        fs::remove_dir_all(&root).required("test root should be removed");
    }
}
