use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const JOURNAL_SCHEMA_VERSION: u8 = 1;
/// Measured on active repo: 4 MiB segments hold ~2,000-3,900 NDJSON records (~1,000-1,950 commands).
/// 16 MiB retains 4 full segments (~8,000-15,000 records) while cutting disk usage by 75% from 64 MiB.
pub const DEFAULT_RING_MAX_BYTES: u64 = 16 * 1024 * 1024;
pub const DEFAULT_SEGMENT_MAX_BYTES: u64 = 4 * 1024 * 1024;
pub const DEFAULT_OUTPUT_PREVIEW_MAX_BYTES: usize = 32 * 1024;
/// Normal `End` record with 32 KiB preview + metadata serializes to ~36 KiB; 64 KiB bounds total line size.
pub const DEFAULT_RECORD_MAX_BYTES: usize = 64 * 1024;
/// Reverse-read chunk size for tail reads (`read_latest` / small `limit`) without loading a full 4 MiB segment.
const TAIL_READ_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JournalStatus {
    #[serde(rename = "ok")]
    Ok,
    #[serde(rename = "error")]
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum JournalRecord {
    #[serde(rename = "begin")]
    Begin {
        v: u8,
        #[serde(rename = "eventId")]
        event_id: String,
        #[serde(deserialize_with = "deserialize_timestamp")]
        ts: String,
        command: String,
        argv: Vec<String>,
        cwd: String,
        worktree: Option<String>,
        pid: u32,
        #[serde(rename = "sdVersion", skip_serializing_if = "Option::is_none")]
        sd_version: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        recovery: Option<RecoveryMetadata>,
        #[serde(skip_serializing_if = "Option::is_none")]
        undo: Option<UndoMetadata>,
    },
    #[serde(rename = "end")]
    End {
        v: u8,
        #[serde(rename = "eventId")]
        event_id: String,
        #[serde(deserialize_with = "deserialize_timestamp")]
        ts: String,
        status: JournalStatus,
        #[serde(rename = "exitCode")]
        exit_code: Option<i32>,
        #[serde(rename = "durationMs")]
        duration_ms: u64,
        #[serde(rename = "errorMessage", skip_serializing_if = "Option::is_none")]
        error_message: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<ErrorMetadata>,
        #[serde(rename = "outputPreview", skip_serializing_if = "Option::is_none")]
        output_preview: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        recovery: Option<RecoveryMetadata>,
        #[serde(rename = "lifecycleHooks", skip_serializing_if = "Option::is_none")]
        lifecycle_hooks: Option<LifecycleHooks>,
        #[serde(skip_serializing_if = "Option::is_none")]
        undo: Option<UndoMetadata>,
    },
    #[serde(rename = "sentinel")]
    Sentinel {
        v: u8,
        #[serde(deserialize_with = "deserialize_timestamp")]
        ts: String,
        command: String,
        argv: Vec<String>,
        cwd: String,
        pid: u32,
        #[serde(rename = "eventId")]
        event_id: String,
        reason: String,
    },
}

fn deserialize_timestamp<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer).map_err(serde::de::Error::custom)?;
    match value {
        serde_json::Value::String(timestamp) => Ok(timestamp),
        serde_json::Value::Number(timestamp) => {
            if let Some(timestamp) = timestamp.as_u64() {
                Ok(timestamp.to_string())
            } else if let Some(timestamp) = timestamp.as_i64() {
                Ok(timestamp.to_string())
            } else {
                Err(serde::de::Error::custom(
                    "journal timestamp number must be an integer",
                ))
            }
        }
        _ => Err(serde::de::Error::custom(
            "journal timestamp must be a string or integer",
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RecoveryMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UndoMetadata {
    #[serde(rename = "snapshotId", skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eligible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ErrorMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct JournalLifecycleHook {
    pub hook: String,
    pub ran: bool,
    #[serde(rename = "exitCode")]
    pub exit_code: i32,
    #[serde(rename = "durationMs")]
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    #[serde(rename = "protocolVersion", skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executor: Option<String>,
    #[serde(rename = "executorVersion", skip_serializing_if = "Option::is_none")]
    pub executor_version: Option<String>,
    #[serde(rename = "hookDigest", skip_serializing_if = "Option::is_none")]
    pub hook_digest: Option<String>,
    #[serde(rename = "invocationId", skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

pub type LifecycleHooks = Vec<JournalLifecycleHook>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalLimits {
    pub ring_max_bytes: u64,
    pub segment_max_bytes: u64,
    pub output_preview_max_bytes: usize,
}

impl Default for JournalLimits {
    fn default() -> Self {
        Self {
            ring_max_bytes: DEFAULT_RING_MAX_BYTES,
            segment_max_bytes: DEFAULT_SEGMENT_MAX_BYTES,
            output_preview_max_bytes: DEFAULT_OUTPUT_PREVIEW_MAX_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalAppendOutcome {
    pub persisted: bool,
    pub segment: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalReadReport {
    pub records: Vec<JournalRecord>,
    pub skipped_lines: usize,
    pub io_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalLatestReport {
    pub record: Option<JournalRecord>,
    pub skipped_lines: usize,
    pub io_error: Option<String>,
}

pub fn append_record(
    dir: impl AsRef<Path>,
    record: &JournalRecord,
    limits: JournalLimits,
) -> JournalAppendOutcome {
    match append_record_inner(dir.as_ref(), record, limits) {
        Ok((segment, error)) => JournalAppendOutcome {
            persisted: true,
            segment: Some(segment),
            error,
        },
        Err(error) => JournalAppendOutcome {
            persisted: false,
            segment: None,
            error: Some(error.to_string()),
        },
    }
}

fn append_record_inner(
    dir: &Path,
    record: &JournalRecord,
    limits: JournalLimits,
) -> io::Result<(String, Option<String>)> {
    let _sample = crate::perf::sample("journal:append");
    fs::create_dir_all(dir)?;
    let line = serialize_bounded_record(record, limits.output_preview_max_bytes)?;

    let mut segments = segment_entries(dir)?;
    let (active_number, active_size, has_active) = match segments.last() {
        Some((name, size)) => (segment_number(name)?, *size, true),
        None => (1, 0, false),
    };

    let rotate = has_active
        && active_size
            .checked_add(line.len() as u64)
            .map(|size| size > limits.segment_max_bytes)
            .unwrap_or(true);
    let selected_number = if rotate {
        active_number.checked_add(1).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "journal segment number overflow",
            )
        })?
    } else {
        active_number
    };
    let selected_name = segment_name(selected_number)?;
    let selected_path = dir.join(&selected_name);

    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&selected_path)?;
    let mut writer = BufWriter::new(file);
    writer.write_all(&line)?;
    writer.flush()?;
    drop(writer);

    let written_bytes = line.len() as u64;
    if rotate || !has_active {
        segments.push((selected_name.clone(), written_bytes));
    } else if let Some((_, size)) = segments.last_mut() {
        *size = size.saturating_add(written_bytes);
    }

    let eviction_error =
        evict_segments_from_entries(dir, &mut segments, &selected_name, limits.ring_max_bytes)
            .err()
            .map(|error| error.to_string());
    Ok((selected_name, eviction_error))
}

pub fn read_records(dir: impl AsRef<Path>, limit: isize) -> JournalReadReport {
    let _sample = crate::perf::sample("journal:read");
    if limit <= 0 {
        return empty_read_report();
    }

    let mut report = empty_read_report();
    let names = match segment_names(dir.as_ref()) {
        Ok(names) => names,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return report,
        Err(error) => {
            report.io_error = Some(error.to_string());
            return report;
        }
    };

    let target = limit as usize;
    for name in names.into_iter().rev() {
        if report.records.len() >= target {
            break;
        }
        let path = dir.as_ref().join(name);
        if let Err(error) = read_segment_records_rev(&path, target, &mut report) {
            record_io_error(&mut report.io_error, error);
        }
    }

    report
}

pub fn read_latest(dir: impl AsRef<Path>) -> JournalLatestReport {
    let _sample = crate::perf::sample("journal:read");
    let report = read_records(dir, 1);
    JournalLatestReport {
        record: report.records.into_iter().next(),
        skipped_lines: report.skipped_lines,
        io_error: report.io_error,
    }
}

fn read_segment_records_rev(
    path: &Path,
    target: usize,
    report: &mut JournalReadReport,
) -> io::Result<()> {
    let mut file = File::open(path)?;
    let mut remaining = file.metadata()?.len();
    let mut carry: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; TAIL_READ_CHUNK_BYTES];

    while remaining > 0 && report.records.len() < target {
        let to_read = remaining.min(chunk.len() as u64) as usize;
        remaining -= to_read as u64;
        file.seek(SeekFrom::Start(remaining))?;
        file.read_exact(&mut chunk[..to_read])?;

        let mut combined;
        let window: &[u8] = if carry.is_empty() {
            &chunk[..to_read]
        } else {
            combined = Vec::with_capacity(to_read + carry.len());
            combined.extend_from_slice(&chunk[..to_read]);
            combined.extend_from_slice(&carry);
            carry.clear();
            &combined
        };

        let mut end = window.len();
        let mut search = end;
        while search > 0 && report.records.len() < target {
            if let Some(nl_pos) = window[..search].iter().rposition(|&b| b == b'\n') {
                parse_journal_line(&window[nl_pos + 1..end], report);
                end = nl_pos;
                search = nl_pos;
            } else {
                break;
            }
        }

        if report.records.len() >= target {
            break;
        }
        if remaining == 0 {
            parse_journal_line(&window[..end], report);
        } else if end > 0 {
            carry.extend_from_slice(&window[..end]);
        }
    }

    Ok(())
}

fn parse_journal_line(raw: &[u8], report: &mut JournalReadReport) {
    let trimmed = raw.strip_suffix(b"\r").unwrap_or(raw);
    if trimmed.iter().all(|b| b.is_ascii_whitespace()) {
        return;
    }
    match std::str::from_utf8(trimmed)
        .ok()
        .and_then(|line| serde_json::from_str::<JournalRecord>(line).ok())
    {
        Some(record) => report.records.push(record),
        None => report.skipped_lines += 1,
    }
}

fn serialize_bounded_record(
    record: &JournalRecord,
    output_preview_max_bytes: usize,
) -> io::Result<Vec<u8>> {
    let mut bounded = capped_record(record, output_preview_max_bytes);
    let mut line = serde_json::to_vec(&bounded).map_err(invalid_data)?;
    line.push(b'\n');
    if line.len() <= DEFAULT_RECORD_MAX_BYTES {
        return Ok(line);
    }

    let excess = line.len().saturating_sub(DEFAULT_RECORD_MAX_BYTES);
    shrink_record_fields(&mut bounded, excess);
    let mut line = serde_json::to_vec(&bounded).map_err(invalid_data)?;
    line.push(b'\n');
    if line.len() > DEFAULT_RECORD_MAX_BYTES {
        shrink_record_fields_minimal(&mut bounded);
        line = serde_json::to_vec(&bounded).map_err(invalid_data)?;
        line.push(b'\n');
    }
    Ok(line)
}

fn shrink_record_fields(record: &mut JournalRecord, mut excess: usize) {
    match record {
        JournalRecord::End {
            output_preview,
            error_message,
            error,
            ..
        } => {
            if excess > 0 {
                if let Some(preview) = output_preview.as_mut() {
                    let target = preview.len().saturating_sub(excess);
                    let shrunk = truncate_utf8(preview, target);
                    excess = excess.saturating_sub(preview.len().saturating_sub(shrunk.len()));
                    *preview = shrunk;
                }
            }
            if excess > 0 {
                if let Some(message) = error_message.as_mut() {
                    let target = message.len().saturating_sub(excess).max(256);
                    let shrunk = truncate_utf8(message, target);
                    excess = excess.saturating_sub(message.len().saturating_sub(shrunk.len()));
                    *message = shrunk;
                }
            }
            if excess > 0 {
                if let Some(meta) = error.as_mut() {
                    if let Some(message) = meta.message.as_mut() {
                        let target = message.len().saturating_sub(excess).max(256);
                        *message = truncate_utf8(message, target);
                    }
                }
            }
        }
        JournalRecord::Begin { argv, .. } => {
            shrink_argv(argv, excess);
        }
        JournalRecord::Sentinel { argv, reason, .. } => {
            if excess > 0 && reason.len() > 256 {
                let target = reason.len().saturating_sub(excess).max(256);
                let shrunk = truncate_utf8(reason, target);
                excess = excess.saturating_sub(reason.len().saturating_sub(shrunk.len()));
                *reason = shrunk;
            }
            shrink_argv(argv, excess);
        }
    }
}

fn shrink_record_fields_minimal(record: &mut JournalRecord) {
    match record {
        JournalRecord::End {
            output_preview,
            error_message,
            error,
            ..
        } => {
            if let Some(preview) = output_preview.as_mut() {
                *preview = truncate_utf8(preview, 256);
            }
            if let Some(message) = error_message.as_mut() {
                *message = truncate_utf8(message, 256);
            }
            if let Some(meta) = error.as_mut() {
                if let Some(message) = meta.message.as_mut() {
                    *message = truncate_utf8(message, 256);
                }
                meta.extra.clear();
            }
        }
        JournalRecord::Begin { argv, .. } => {
            argv.truncate(16);
            for arg in argv.iter_mut() {
                *arg = truncate_utf8(arg, 128);
            }
        }
        JournalRecord::Sentinel { argv, reason, .. } => {
            *reason = truncate_utf8(reason, 256);
            argv.truncate(16);
            for arg in argv.iter_mut() {
                *arg = truncate_utf8(arg, 128);
            }
        }
    }
}

fn shrink_argv(argv: &mut Vec<String>, mut excess: usize) {
    for arg in argv.iter_mut().rev() {
        if excess == 0 {
            break;
        }
        if arg.len() > 128 {
            let target = arg.len().saturating_sub(excess).max(128);
            let shrunk = truncate_utf8(arg, target);
            excess = excess.saturating_sub(arg.len().saturating_sub(shrunk.len()));
            *arg = shrunk;
        }
    }
    while excess > 0 && argv.len() > 16 {
        if let Some(dropped) = argv.pop() {
            excess = excess.saturating_sub(dropped.len() + 3);
        }
    }
}

fn capped_record(record: &JournalRecord, max_bytes: usize) -> JournalRecord {
    let mut capped = record.clone();
    if let JournalRecord::End {
        output_preview: Some(preview),
        ..
    } = &mut capped
    {
        let capped_preview = truncate_utf8(preview, max_bytes);
        if capped_preview.len() != preview.len() {
            *preview = capped_preview;
        }
    }
    capped
}

fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    value
        .char_indices()
        .take_while(|(index, character)| index + character.len_utf8() <= max_bytes)
        .map(|(_, character)| character)
        .collect()
}

fn segment_entries(dir: &Path) -> io::Result<Vec<(String, u64)>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        if !metadata.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_segment_name(&name) {
            entries.push((name, metadata.len()));
        }
    }
    entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    Ok(entries)
}

fn segment_names(dir: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_segment_name(&name) {
            names.push(name);
        }
    }
    names.sort_unstable();
    Ok(names)
}

pub fn is_segment_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() == 17 && name.ends_with(".ndjson") && bytes[..10].iter().all(u8::is_ascii_digit)
}

fn segment_number(name: &str) -> io::Result<u64> {
    name[..10].parse::<u64>().map_err(invalid_data)
}

fn segment_name(number: u64) -> io::Result<String> {
    if number == 0 || number > 9_999_999_999 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "journal segment number is outside the ten-digit range",
        ));
    }
    Ok(format!("{number:010}.ndjson"))
}

fn evict_segments_from_entries(
    dir: &Path,
    segments: &mut Vec<(String, u64)>,
    active_name: &str,
    ring_max_bytes: u64,
) -> io::Result<()> {
    let mut total = 0u64;
    for (_, size) in segments.iter() {
        total = total
            .checked_add(*size)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "journal size overflow"))?;
    }

    while total > ring_max_bytes && segments.len() > 1 {
        let (oldest, size) = segments.remove(0);
        if oldest == active_name {
            segments.push((oldest, size));
            break;
        }
        fs::remove_file(dir.join(&oldest))?;
        total = total.saturating_sub(size);
    }
    Ok(())
}

fn record_io_error(slot: &mut Option<String>, error: io::Error) {
    if slot.is_none() {
        *slot = Some(error.to_string());
    }
}

fn empty_read_report() -> JournalReadReport {
    JournalReadReport {
        records: Vec::new(),
        skipped_lines: 0,
        io_error: None,
    }
}

fn invalid_data(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;
    use std::fs;
    use std::path::PathBuf;
    fn temp_dir(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("soda-rs-journal-{name}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).required("temporary directory can be created");
        path
    }

    fn begin_record() -> JournalRecord {
        JournalRecord::Begin {
            v: JOURNAL_SCHEMA_VERSION,
            event_id: "event-1".to_owned(),
            ts: "2026-09-08T20:00:00Z".to_owned(),
            command: "status".to_owned(),
            argv: vec!["status".to_owned(), "--json".to_owned()],
            cwd: "C:\\work".to_owned(),
            worktree: None,
            pid: 42,
            sd_version: Some("1.2.3".to_owned()),
            recovery: None,
            undo: None,
        }
    }

    fn end_record(output_preview: Option<String>) -> JournalRecord {
        JournalRecord::End {
            v: JOURNAL_SCHEMA_VERSION,
            event_id: "event-1".to_owned(),
            ts: "2026-09-08T20:00:01Z".to_owned(),
            status: JournalStatus::Ok,
            exit_code: Some(0),
            duration_ms: 1000,
            error_message: None,
            error: None,
            output_preview,
            recovery: None,
            lifecycle_hooks: None,
            undo: None,
        }
    }

    fn sentinel_record() -> JournalRecord {
        JournalRecord::Sentinel {
            v: JOURNAL_SCHEMA_VERSION,
            ts: "2026-09-08T20:00:02Z".to_owned(),
            command: "status".to_owned(),
            argv: vec!["status".to_owned()],
            cwd: "C:\\work".to_owned(),
            pid: 42,
            event_id: "event-1".to_owned(),
            reason: "interrupted".to_owned(),
        }
    }

    fn sentinel_with_reason(reason: &str) -> JournalRecord {
        JournalRecord::Sentinel {
            v: JOURNAL_SCHEMA_VERSION,
            ts: "2026-09-08T20:00:02Z".to_owned(),
            command: "status".to_owned(),
            argv: vec!["status".to_owned()],
            cwd: "C:\\work".to_owned(),
            pid: 42,
            event_id: "event-1".to_owned(),
            reason: reason.to_owned(),
        }
    }

    #[test]
    fn record_json_round_trips_with_camel_case_fields() {
        let records = [
            begin_record(),
            end_record(Some("done".to_owned())),
            sentinel_record(),
        ];
        for record in records {
            let json = serde_json::to_string(&record).required("record serializes");
            let restored: JournalRecord =
                serde_json::from_str(&json).required("record deserializes");
            assert_eq!(restored, record);
        }

        let begin_json = serde_json::to_string(&begin_record()).required("begin serializes");
        assert!(begin_json.contains("\"type\":\"begin\""));
        assert!(begin_json.contains("\"eventId\":\"event-1\""));
        assert!(begin_json.contains("\"sdVersion\":\"1.2.3\""));
        assert!(begin_json.contains("\"worktree\":null"));
        assert!(!begin_json.contains("\"event_id\""));
    }

    #[test]
    fn output_preview_cap_stops_at_utf8_boundary() {
        let record = end_record(Some("aé🙂z".to_owned()));
        let capped = capped_record(&record, 3);
        let JournalRecord::End {
            output_preview: Some(preview),
            ..
        } = capped
        else {
            panic!("expected end record");
        };
        assert_eq!(preview, "aé");
        assert_eq!(preview.len(), 3);
    }

    #[test]
    fn append_rotates_and_evicts_oldest_segments() {
        let dir = temp_dir("rotation");
        let record_bytes = serde_json::to_vec(&sentinel_record())
            .required("record serializes")
            .len() as u64
            + 1;
        let limits = JournalLimits {
            ring_max_bytes: record_bytes * 2,
            segment_max_bytes: record_bytes - 1,
            output_preview_max_bytes: 32,
        };

        for _ in 0..4 {
            let outcome = append_record(&dir, &sentinel_record(), limits);
            assert!(outcome.persisted);
        }

        let names = segment_names(&dir).required("segments can be listed");
        assert!(names.len() < 4);
        assert_eq!(names.last().map(String::as_str), Some("0000000004.ndjson"));
        assert!(names.iter().all(|name| name != "0000000001.ndjson"));
        fs::remove_dir_all(dir).required("temporary directory can be removed");
    }

    #[test]
    fn reads_newest_first_and_honors_limits() {
        let dir = temp_dir("read-order");
        let limits = JournalLimits {
            ring_max_bytes: 1024 * 1024,
            segment_max_bytes: 1024 * 1024,
            output_preview_max_bytes: 32,
        };
        for reason in ["first", "second", "third"] {
            let record = sentinel_with_reason(reason);
            assert!(append_record(&dir, &record, limits).persisted);
        }

        let report = read_records(&dir, 2);
        assert_eq!(report.records.len(), 2);
        assert_eq!(report.records[0], sentinel_with_reason("third"));
        assert_eq!(report.records[1], sentinel_with_reason("second"));
        assert!(read_records(&dir, 0).records.is_empty());
        assert!(read_records(&dir, -1).records.is_empty());
        fs::remove_dir_all(dir).required("temporary directory can be removed");
    }

    #[test]
    fn malformed_lines_are_isolated_and_missing_directory_is_empty() {
        let dir = temp_dir("malformed");
        let path = dir.join("0000000001.ndjson");
        let valid = serde_json::to_string(&sentinel_record()).required("record serializes");
        fs::write(&path, format!("{valid}\nnot-json\n")).required("fixture can be written");

        let report = read_records(&dir, 10);
        assert_eq!(report.records.len(), 1);
        assert_eq!(report.skipped_lines, 1);

        let missing = dir.join("missing");
        let report = read_records(missing, 10);
        assert!(report.records.is_empty());
        assert_eq!(report.skipped_lines, 0);
        assert!(report.io_error.is_none());
        fs::remove_dir_all(dir).required("temporary directory can be removed");
    }

    #[test]
    fn append_failure_is_reported_without_panicking() {
        let file_path = temp_dir("append-failure").join("not-a-directory");
        fs::write(&file_path, b"file").required("fixture can be written");

        let outcome = append_record(&file_path, &sentinel_record(), JournalLimits::default());
        assert!(!outcome.persisted);
        assert!(outcome.segment.is_none());
        assert!(outcome.error.is_some());
        fs::remove_dir_all(file_path.parent().required("file has a parent"))
            .required("temporary directory can be removed");
    }

    #[test]
    fn tail_read_latest_handles_multi_chunk_segment_and_bounds_oversized_records() {
        let dir = temp_dir("tail-and-bound");
        let limits = JournalLimits::default();
        let big_reason = "x".repeat(DEFAULT_RECORD_MAX_BYTES * 2);
        let big = JournalRecord::Sentinel {
            v: JOURNAL_SCHEMA_VERSION,
            ts: "2026-01-01T00:00:00Z".to_owned(),
            command: "status".to_owned(),
            argv: vec!["sd".to_owned(), "status".to_owned()],
            cwd: "/repo".to_owned(),
            pid: 1,
            event_id: "evt-big".to_owned(),
            reason: big_reason,
        };
        let outcome = append_record(&dir, &big, limits);
        assert!(outcome.persisted);
        let seg_path = dir.join(outcome.segment.required("segment name"));
        let seg_size = fs::metadata(&seg_path).required("segment metadata").len();
        assert!(
            seg_size <= DEFAULT_RECORD_MAX_BYTES as u64,
            "oversized record must be bounded to {DEFAULT_RECORD_MAX_BYTES} bytes, got {seg_size}"
        );

        let padding_record = sentinel_with_reason(&"p".repeat(1024));
        for _ in 0..140 {
            assert!(append_record(&dir, &padding_record, limits).persisted);
        }
        let newest = sentinel_with_reason("tail-newest");
        assert!(append_record(&dir, &newest, limits).persisted);
        assert!(
            fs::metadata(&seg_path).required("segment metadata").len()
                > (TAIL_READ_CHUNK_BYTES * 2) as u64
        );

        let latest = read_latest(&dir);
        assert_eq!(latest.record, Some(newest));
        assert_eq!(latest.skipped_lines, 0);
        assert!(latest.io_error.is_none());
        fs::remove_dir_all(dir).required("temporary directory can be removed");
    }
}
