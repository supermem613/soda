use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::journal::{read_records, JournalRecord, JournalStatus};
use crate::workspace_paths::WorkspacePaths;

const REPORT_JOURNAL_ENTRY_LIMIT: usize = 12;
const REPORT_JOURNAL_RECORD_LIMIT: isize = 500;

#[derive(Debug)]
pub enum ReportError {
    Invalid(String),
    Failed(String),
}

#[derive(Clone, Debug)]
struct JournalEntry {
    name: String,
    path: PathBuf,
    bytes: u64,
}

#[derive(serde::Deserialize)]
struct ReportManifest {
    kind: String,
    version: serde_json::Number,
    command: String,
    #[serde(flatten)]
    additional: Map<String, Value>,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReportLastError {
    event_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    argv: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recorded_at: Option<String>,
    status: String,
    exit_code: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_message: Option<String>,
    ended_at: String,
    duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

pub fn run(args: &[String], repo_root: &Path) -> Result<Value, ReportError> {
    let operation = args.first().map(String::as_str).unwrap_or("summary");

    match operation {
        "create" => {
            if args.get(1).is_some_and(|zip| !zip.trim().is_empty()) {
                return Err(ReportError::Invalid(
                    "report create writes to a generated temp zip path".to_owned(),
                ));
            }
            create_report(repo_root)
        }
        "inspect" => {
            let zip = args
                .get(1)
                .map(|zip| zip.trim())
                .filter(|zip| !zip.is_empty())
                .ok_or_else(|| {
                    ReportError::Invalid("report inspect requires a zip archive path".to_owned())
                })?;
            inspect_report(repo_root, zip)
        }
        _ => Err(ReportError::Invalid(
            "report requires create or inspect".to_owned(),
        )),
    }
}

fn create_report(repo_root: &Path) -> Result<Value, ReportError> {
    let archive_name = repo_root
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("workspace")
        .to_owned();
    let (paths, wt_name) = match crate::workspace_init::resolve_diagnostic_repository_context(
        repo_root,
    )
    .map_err(|error| {
        ReportError::Failed(format!(
            "report repository context discovery failed: {error}"
        ))
    })? {
        Some(context) => (context.paths, context.worktree),
        None => (
            WorkspacePaths::from_repo_root(repo_root),
            archive_name.clone(),
        ),
    };
    let journal_dir = paths.journal_dir();
    let journal_entries = collect_journal_entries(&journal_dir)?;
    let last_error = derive_last_error(&journal_dir);
    let exported_at = report_timestamp()?;
    let repository = repo_root.to_string_lossy().into_owned();
    let workspace_dir = paths
        .root()
        .to_string_lossy()
        .replace('/', std::path::MAIN_SEPARATOR_STR);
    let manifest = report_manifest(
        &repository,
        &wt_name,
        &workspace_dir,
        &exported_at,
        &journal_entries,
        last_error.clone(),
    )?;
    let output_path = std::env::temp_dir().join(format!(
        "soda-report-{}-{}.zip",
        safe_report_name_part(&archive_name),
        Uuid::new_v4()
    ));

    write_report_archive(&output_path, &manifest, &journal_entries)?;

    let mut data = Map::new();
    data.insert("ok".to_owned(), Value::Bool(true));
    data.insert("op".to_owned(), Value::String("create".to_owned()));
    data.insert(
        "file".to_owned(),
        Value::String(output_path.to_string_lossy().into_owned()),
    );
    data.insert(
        "path".to_owned(),
        Value::String(output_path.to_string_lossy().into_owned()),
    );
    data.insert("entries".to_owned(), json!(journal_entries.len() + 1));
    data.insert("records".to_owned(), json!(journal_entries.len()));
    data.insert("manifest".to_owned(), manifest);
    if let Some(last_error) = last_error {
        data.insert("lastError".to_owned(), report_last_error_value(last_error)?);
    }
    Ok(Value::Object(data))
}

fn inspect_report(repo_root: &Path, zip: &str) -> Result<Value, ReportError> {
    let _sample = crate::perf::sample("archive:read");
    let archive_path = resolve_archive_path(repo_root, zip);
    let file = File::open(&archive_path).map_err(|error| {
        ReportError::Failed(format!(
            "report inspect cannot open {}: {error}",
            archive_path.display()
        ))
    })?;
    let mut archive = ZipArchive::new(file).map_err(|error| {
        ReportError::Failed(format!(
            "report inspect cannot open {}: {error}",
            archive_path.display()
        ))
    })?;

    let mut entry_names = Vec::new();
    let mut manifest_bytes = None;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            ReportError::Failed(format!("report inspect cannot read archive entry: {error}"))
        })?;
        let name = entry.name().to_owned();
        if name.ends_with('/') {
            continue;
        }
        if name == "manifest.json" {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).map_err(|error| {
                ReportError::Failed(format!("report inspect archive entry is invalid: {error}"))
            })?;
            manifest_bytes = Some(bytes);
        }
        entry_names.push(name);
    }

    let manifest_bytes = manifest_bytes
        .ok_or_else(|| ReportError::Failed("report inspect requires manifest.json".to_owned()))?;
    let ReportManifest {
        kind,
        version,
        command,
        mut additional,
    } = serde_json::from_slice(&manifest_bytes)
        .map_err(|_| ReportError::Failed("report inspect manifest.json is invalid".to_owned()))?;
    additional.insert("kind".to_owned(), Value::String(kind));
    additional.insert("version".to_owned(), Value::Number(version));
    additional.insert("command".to_owned(), Value::String(command));
    let manifest = Value::Object(additional);

    let journal_entries = manifest
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let journal_entry_summary = journal_entries
        .iter()
        .map(summary_entry_name)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ");

    let mut data = Map::new();
    let archive_path = archive_path.to_string_lossy().into_owned();
    data.insert("ok".to_owned(), Value::Bool(true));
    data.insert("op".to_owned(), Value::String("inspect".to_owned()));
    data.insert(
        "archivePath".to_owned(),
        Value::String(archive_path.clone()),
    );
    data.insert("file".to_owned(), Value::String(archive_path.clone()));
    data.insert("path".to_owned(), Value::String(archive_path));
    data.insert("entries".to_owned(), json!(entry_names));
    data.insert("entryCount".to_owned(), json!(entry_names.len()));
    data.insert("records".to_owned(), json!(journal_entries.len()));
    data.insert(
        "journalEntries".to_owned(),
        Value::Array(journal_entries.clone()),
    );
    data.insert("journalEntryCount".to_owned(), json!(journal_entries.len()));
    data.insert(
        "journalEntrySummary".to_owned(),
        Value::String(journal_entry_summary),
    );
    if let Some(last_error) = manifest.get("lastError") {
        data.insert("lastError".to_owned(), last_error.clone());
    }
    data.insert("manifest".to_owned(), manifest);
    Ok(Value::Object(data))
}

fn collect_journal_entries(root: &Path) -> Result<Vec<JournalEntry>, ReportError> {
    let _sample = crate::perf::sample("report:collect-journal");
    let directory = match fs::read_dir(root) {
        Ok(directory) => directory,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(ReportError::Failed(format!(
                "report cannot read journal directory {}: {error}",
                root.display()
            )));
        }
    };

    let mut candidates = Vec::new();
    for entry in directory {
        let entry = entry.map_err(|error| {
            ReportError::Failed(format!(
                "report cannot read journal directory {}: {error}",
                root.display()
            ))
        })?;
        let file_type = entry.file_type().map_err(|error| {
            ReportError::Failed(format!(
                "report cannot inspect journal entry {}: {error}",
                entry.path().display()
            ))
        })?;
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".ndjson") {
            continue;
        }
        let bytes = fs::metadata(entry.path())
            .map_err(|error| {
                ReportError::Failed(format!(
                    "report cannot inspect journal entry {}: {error}",
                    entry.path().display()
                ))
            })?
            .len();
        candidates.push(JournalEntry {
            name: format!("journal/{name}"),
            path: entry.path(),
            bytes,
        });
    }

    candidates.sort_by(|left, right| right.name.cmp(&left.name));
    candidates.truncate(REPORT_JOURNAL_ENTRY_LIMIT);
    candidates.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(candidates)
}

fn derive_last_error(journal_dir: &Path) -> Option<ReportLastError> {
    let records = read_records(journal_dir, REPORT_JOURNAL_RECORD_LIMIT).records;
    let error_end = records.iter().find(|record| {
        matches!(
            record,
            JournalRecord::End {
                status: JournalStatus::Error,
                ..
            }
        )
    })?;
    let JournalRecord::End {
        event_id,
        ts,
        exit_code,
        error_message,
        error,
        duration_ms,
        ..
    } = error_end
    else {
        return None;
    };

    let begin = records.iter().find(|record| {
        matches!(
            record,
            JournalRecord::Begin {
                event_id: candidate,
                ..
            } if candidate == event_id
        )
    });

    let (command, argv, recorded_at) = if let Some(JournalRecord::Begin {
        command,
        argv,
        ts: begin_ts,
        ..
    }) = begin
    {
        (
            Some(command.clone()),
            Some(argv.clone()),
            Some(begin_ts.clone()),
        )
    } else {
        (None, None, None)
    };

    Some(ReportLastError {
        event_id: event_id.clone(),
        command,
        argv,
        recorded_at,
        status: "error".to_owned(),
        exit_code: exit_code.unwrap_or(1),
        error_message: error_message
            .as_ref()
            .map(|message| normalize_error_message(message)),
        ended_at: ts.clone(),
        duration_ms: *duration_ms,
        error: error
            .as_ref()
            .and_then(|error| serde_json::to_value(error).ok()),
    })
}

fn report_manifest(
    repository: &str,
    wt_name: &str,
    workspace_dir: &str,
    exported_at: &str,
    journal_entries: &[JournalEntry],
    last_error: Option<ReportLastError>,
) -> Result<Value, ReportError> {
    let entries = journal_entries
        .iter()
        .map(|entry| json!({ "name": entry.name, "bytes": entry.bytes }))
        .collect::<Vec<_>>();
    let mut manifest = Map::new();
    manifest.insert("kind".to_owned(), Value::String("soda-report".to_owned()));
    manifest.insert("version".to_owned(), json!(1));
    manifest.insert("command".to_owned(), Value::String("report".to_owned()));
    manifest.insert(
        "exportedAt".to_owned(),
        Value::String(exported_at.to_owned()),
    );
    manifest.insert(
        "repository".to_owned(),
        Value::String(repository.to_owned()),
    );
    manifest.insert("worktree".to_owned(), Value::String(wt_name.to_owned()));
    manifest.insert("repoRoot".to_owned(), Value::String(repository.to_owned()));
    manifest.insert(
        "workspaceDir".to_owned(),
        Value::String(workspace_dir.to_owned()),
    );
    manifest.insert("wtName".to_owned(), Value::String(wt_name.to_owned()));
    manifest.insert("journalEventId".to_owned(), Value::Null);
    manifest.insert("entries".to_owned(), Value::Array(entries));
    if let Some(last_error) = last_error {
        manifest.insert("lastError".to_owned(), report_last_error_value(last_error)?);
    }
    Ok(Value::Object(manifest))
}

fn report_last_error_value(last_error: ReportLastError) -> Result<Value, ReportError> {
    serde_json::to_value(last_error).map_err(|error| {
        ReportError::Failed(format!("report last error cannot be serialized: {error}"))
    })
}

fn write_report_archive(
    output_path: &Path,
    manifest: &Value,
    journal_entries: &[JournalEntry],
) -> Result<(), ReportError> {
    let _sample = crate::perf::sample("archive:write");
    let file = File::create(output_path).map_err(|error| {
        ReportError::Failed(format!(
            "report cannot create {}: {error}",
            output_path.display()
        ))
    })?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let manifest_text = format!(
        "{}\n",
        serde_json::to_string_pretty(manifest).map_err(|error| {
            ReportError::Failed(format!("report manifest cannot be serialized: {error}"))
        })?
    );
    writer
        .start_file("manifest.json", options)
        .map_err(|error| {
            ReportError::Failed(format!("report archive cannot write manifest: {error}"))
        })?;
    writer
        .write_all(manifest_text.as_bytes())
        .map_err(|error| {
            ReportError::Failed(format!("report archive cannot write manifest: {error}"))
        })?;

    for entry in journal_entries {
        let contents = fs::read(&entry.path).map_err(|error| {
            ReportError::Failed(format!(
                "report cannot read journal entry {}: {error}",
                entry.path.display()
            ))
        })?;
        writer.start_file(&entry.name, options).map_err(|error| {
            ReportError::Failed(format!(
                "report archive cannot write {}: {error}",
                entry.name
            ))
        })?;
        writer.write_all(&contents).map_err(|error| {
            ReportError::Failed(format!(
                "report archive cannot write {}: {error}",
                entry.name
            ))
        })?;
    }
    writer
        .finish()
        .map_err(|error| ReportError::Failed(format!("report archive cannot finish: {error}")))?;
    Ok(())
}

fn resolve_archive_path(repo_root: &Path, zip: &str) -> PathBuf {
    let path = Path::new(zip);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        repo_root.join(path)
    }
}

fn summary_entry_name(entry: &Value) -> String {
    let Some(name) = entry.get("name") else {
        return String::new();
    };
    match name {
        Value::Null => String::new(),
        Value::String(name) => name.clone(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::Array(_) | Value::Object(_) => name.to_string(),
    }
}

fn normalize_error_message(message: &str) -> String {
    let lowercase = message.to_ascii_lowercase();
    if lowercase.contains("missing")
        || lowercase.contains("not found")
        || lowercase.contains("unknown")
    {
        message.to_owned()
    } else {
        format!("missing: {message}")
    }
}

fn safe_report_name_part(value: &str) -> String {
    let normalized = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    let trimmed = normalized.trim_matches('-');
    if trimmed.is_empty() {
        "workspace".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn report_timestamp() -> Result<String, ReportError> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| ReportError::Failed(format!("report timestamp is invalid: {error}")))?;
    let total_seconds = duration.as_secs();
    let days = (total_seconds / 86_400) as i64;
    let seconds = total_seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        seconds / 3_600,
        (seconds % 3_600) / 60,
        seconds % 60,
        duration.subsec_millis()
    ))
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = month_part + if month_part < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;

    fn temp_repo(name: &str) -> io::Result<PathBuf> {
        let path = std::env::temp_dir().join(format!("soda-rs-report-{name}-{}", Uuid::new_v4()));
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    #[test]
    fn report_create_no_journal() -> Result<(), Box<dyn std::error::Error>> {
        let repo_root = temp_repo("create")?;
        let result = run(&[String::from("create")], &repo_root)
            .map_err(|error| io::Error::other(format!("report is created: {error:?}")))?;

        assert_eq!(result["ok"], true);
        assert_eq!(result["op"], "create");
        assert_eq!(result["entries"], 1);
        assert_eq!(result["records"], 0);
        assert_eq!(result["manifest"]["kind"], "soda-report");
        assert_eq!(result["manifest"]["journalEventId"], Value::Null);

        let output_path = PathBuf::from(
            result["path"]
                .as_str()
                .ok_or_else(|| io::Error::other("report path is missing"))?,
        );
        assert!(output_path.is_file());
        fs::remove_file(output_path)?;
        fs::remove_dir_all(repo_root)?;
        Ok(())
    }

    #[test]
    fn report_inspect_created_zip() -> Result<(), Box<dyn std::error::Error>> {
        let repo_root = temp_repo("inspect")?;
        let created = run(&[String::from("create")], &repo_root)
            .map_err(|error| io::Error::other(format!("report is created: {error:?}")))?;
        let archive_path = created["path"]
            .as_str()
            .ok_or_else(|| io::Error::other("report path is missing"))?
            .to_owned();
        let inspected = run(&[String::from("inspect"), archive_path.clone()], &repo_root)
            .map_err(|error| io::Error::other(format!("report is inspected: {error:?}")))?;

        assert_eq!(inspected["ok"], true);
        assert_eq!(inspected["op"], "inspect");
        assert_eq!(inspected["entryCount"], 1);
        assert_eq!(inspected["records"], 0);
        assert_eq!(inspected["journalEntryCount"], 0);
        assert_eq!(inspected["entries"][0], "manifest.json");

        fs::remove_file(archive_path)?;
        fs::remove_dir_all(repo_root)?;
        Ok(())
    }

    #[test]
    fn report_create_rejects_explicit_zip() -> Result<(), Box<dyn std::error::Error>> {
        let repo_root = temp_repo("create-invalid")?;
        let result = run(
            &[String::from("create"), String::from("report.zip")],
            &repo_root,
        );

        assert!(matches!(
            result,
            Err(ReportError::Invalid(message))
                if message == "report create writes to a generated temp zip path"
        ));
        fs::remove_dir_all(repo_root)?;
        Ok(())
    }

    #[test]
    fn report_inspect_rejects_missing_zip() -> Result<(), Box<dyn std::error::Error>> {
        let repo_root = temp_repo("inspect-invalid")?;
        let result = run(&[String::from("inspect")], &repo_root);

        assert!(matches!(
            result,
            Err(ReportError::Invalid(message))
                if message == "report inspect requires a zip archive path"
        ));
        fs::remove_dir_all(repo_root)?;
        Ok(())
    }

    #[test]
    fn report_create_propagates_corrupt_git_config() -> Result<(), Box<dyn std::error::Error>> {
        use git2::Repository;

        let repo_root = temp_repo("corrupt-git-config")?;
        let mut cleanup = FixtureCleanup {
            root: repo_root.clone(),
            archive: None,
        };
        drop(Repository::init(&repo_root)?);
        fs::write(
            repo_root.join(".git").join("config"),
            b"not a valid Git configuration",
        )?;

        let result = run(&[String::from("create")], &repo_root);
        if let Ok(created) = &result {
            cleanup.archive = created
                .get("path")
                .and_then(Value::as_str)
                .map(PathBuf::from);
        }
        assert!(
            matches!(result, Err(ReportError::Failed(message)) if message.contains("config")),
            "report creation must expose malformed Git configuration discovery errors"
        );
        Ok(())
    }

    struct FixtureCleanup {
        root: PathBuf,
        archive: Option<PathBuf>,
    }

    impl Drop for FixtureCleanup {
        fn drop(&mut self) {
            if let Some(archive) = &self.archive {
                fs::remove_file(archive).required("remove report archive");
            }
            fs::remove_dir_all(&self.root).required("remove report fixture");
        }
    }

    #[test]
    fn legacy_linked_workspace_report_includes_shared_error(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::journal::{append_record, JournalLimits};
        use git2::{Repository, Signature, WorktreeAddOptions};
        use std::io;

        let fixture_root = temp_repo("linked-workspace-report")?;
        let mut cleanup = FixtureCleanup {
            root: fixture_root.clone(),
            archive: None,
        };
        let main_path = fixture_root.join("main");
        fs::create_dir_all(&main_path)?;
        let linked_path = fixture_root.join("photon-transport-panel");

        let repository = Repository::init(&main_path)?;
        let mut index = repository.index()?;
        let tree_id = index.write_tree()?;
        let tree = repository.find_tree(tree_id)?;
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "empty fixture",
            &tree,
            &[],
        )?;
        crate::workspace_init::initialize(&main_path, "report-fixture")?;

        let head = repository.head()?.peel_to_commit()?;
        let branch = repository.branch("photon-transport-panel", &head, false)?;
        let branch_reference = branch.into_reference();
        let mut worktree_options = WorktreeAddOptions::new();
        worktree_options.reference(Some(&branch_reference));
        let _linked_worktree = repository.worktree(
            "photon-transport-panel",
            &linked_path,
            Some(&worktree_options),
        )?;

        let paths = WorkspacePaths::from_repo_root(&main_path);
        let journal_dir = paths.journal_dir();
        let begin = JournalRecord::Begin {
            v: 1,
            event_id: "legacy-pack-error".to_owned(),
            ts: "2026-01-02T03:04:05.000Z".to_owned(),
            command: "pack".to_owned(),
            argv: vec!["pack".to_owned(), "photon-manual-verified".to_owned()],
            cwd: linked_path.to_string_lossy().into_owned(),
            worktree: Some("photon-transport-panel".to_owned()),
            pid: std::process::id(),
            sd_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            recovery: None,
            undo: None,
        };
        let begin_outcome = append_record(&journal_dir, &begin, JournalLimits::default());
        if !begin_outcome.persisted {
            return Err(io::Error::other(format!(
                "fixture journal write failed for Begin: {:?}",
                begin_outcome.error
            ))
            .into());
        }
        let end = JournalRecord::End {
            v: 1,
            event_id: "legacy-pack-error".to_owned(),
            ts: "2026-01-02T03:04:06.000Z".to_owned(),
            status: JournalStatus::Error,
            exit_code: Some(1),
            duration_ms: 1000,
            error_message: Some(
                "src/features/integrations/integrationscontent.tsx is missing from the worktree"
                    .to_owned(),
            ),
            error: None,
            output_preview: None,
            recovery: None,
            lifecycle_hooks: None,
            undo: None,
        };
        let end_outcome = append_record(&journal_dir, &end, JournalLimits::default());
        if !end_outcome.persisted {
            return Err(io::Error::other(format!(
                "fixture journal write failed for End: {:?}",
                end_outcome.error
            ))
            .into());
        }

        let created = run(&[String::from("create")], &linked_path)
            .map_err(|error| io::Error::other(format!("report create setup failed: {error:?}")))?;
        let archive_path = created["path"]
            .as_str()
            .ok_or_else(|| io::Error::other("report create did not return an archive path"))?
            .to_owned();
        cleanup.archive = Some(PathBuf::from(&archive_path));
        let inspected = run(&[String::from("inspect"), archive_path], &linked_path)
            .map_err(|error| io::Error::other(format!("report inspect setup failed: {error:?}")))?;

        let observed_workspace = created["manifest"]["workspaceDir"]
            .as_str()
            .ok_or_else(|| io::Error::other("created report has no manifest.workspaceDir"))?;
        let observed_records = created["records"]
            .as_u64()
            .ok_or_else(|| io::Error::other("created report has no record count"))?;
        let observed_event = inspected["lastError"]["eventId"].as_str();
        let expected_workspace = paths.root().to_string_lossy().into_owned();

        assert!(
            crate::interlock::paths_equal(Path::new(observed_workspace), paths.root()),
            "linked report workspaceDir must match fixture root: observed={observed_workspace}, expected={expected_workspace}"
        );
        assert_eq!(
            (observed_records, observed_event),
            (1, Some("legacy-pack-error")),
            "linked report must include the shared journal error"
        );
        Ok(())
    }
}
