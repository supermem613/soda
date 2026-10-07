use serde_json::Value;

use crate::review_providers::{create_vdiff_providers, ReviewProviderOptions};
use crate::review_records::normalize_vdiff_records;
use crate::review_source::{ReviewActiveSource, ReviewSourceState};
use crate::workspace_paths::WorkspacePaths;
use crate::workspace_store::WorkspaceStore;

pub struct ReviewApp {
    options: ReviewProviderOptions,
    source: ReviewActiveSource,
}

impl ReviewApp {
    pub fn new(options: ReviewProviderOptions, source: ReviewActiveSource) -> Self {
        Self { options, source }
    }

    pub fn dispatch(&self, action: &Value) -> Result<Vec<Value>, String> {
        let action = action
            .as_object()
            .ok_or("soda: invalid vdiff action payload.")?;
        match action.get("action").and_then(Value::as_str) {
            Some("assign") => self.assign(
                required_string(action, "cl")?,
                required_files(action, "files")?,
            ),
            Some("revert") => self.revert(required_files(action, "files")?),
            Some("revertCl") => self.revert_changelist(required_string(action, "cl")?),
            Some("submitCl") => self.submit_changelist(required_string(action, "cl")?),
            Some("chunk") => self.chunk(
                required_string(action, "cl")?,
                required_string(action, "file")?,
                required_line(action, "line")?,
            ),
            Some("resolveTakeRef") => self.resolve(
                required_string(action, "path")?,
                required_string(action, "ref")?,
                None,
            ),
            Some("resolveTakeChunk") => self.resolve(
                required_string(action, "path")?,
                required_string(action, "ref")?,
                Some(required_string(action, "chunk")?),
            ),
            Some(other) => Err(format!("soda: unknown vdiff action {other}.")),
            None => Err("soda: vdiff action field action must be a non-empty string.".to_owned()),
        }
    }

    fn assign(&self, changelist: &str, files: Vec<String>) -> Result<Vec<Value>, String> {
        crate::workspace::validate_changelist_name(changelist)
            .map_err(|error| error.to_string())?;
        let store = self.store();
        self.authorize(&store)?;
        let paths = files
            .into_iter()
            .map(|file| review_file_path(&file))
            .collect::<Result<Vec<_>, _>>()?;
        let timestamp =
            crate::review_sessions::current_timestamp().map_err(|error| error.to_string())?;
        let bound_source = match &self.source {
            ReviewActiveSource::PendingChangelist(id) => Some(id.as_str()),
            _ => None,
        };
        store
            .assign_files_from_source(&paths, changelist, bound_source, &timestamp)
            .map_err(|error| error.to_string())?;
        self.bundle()
    }

    fn revert(&self, files: Vec<String>) -> Result<Vec<Value>, String> {
        self.authorize(&self.store())?;
        let mut command = vec!["revert".to_owned()];
        if let ReviewActiveSource::PendingChangelist(id) = &self.source {
            command.extend(["-c".to_owned(), id.clone()]);
        }
        command.extend(
            files
                .into_iter()
                .map(|file| review_file_path(&file))
                .collect::<Result<Vec<_>, _>>()?,
        );
        self.run_native(command)?;
        self.bundle()
    }

    fn revert_changelist(&self, changelist: &str) -> Result<Vec<Value>, String> {
        self.authorize(&self.store())?;
        self.assert_bound_changelist(changelist)?;
        self.run_native(vec![
            "revert".to_owned(),
            "-c".to_owned(),
            changelist.to_owned(),
            "-a".to_owned(),
        ])?;
        self.bundle()
    }

    fn submit_changelist(&self, changelist: &str) -> Result<Vec<Value>, String> {
        self.authorize(&self.store())?;
        self.assert_bound_changelist(changelist)?;
        self.run_native(vec![
            "submit".to_owned(),
            "-c".to_owned(),
            changelist.to_owned(),
        ])?;
        self.bundle()
    }

    fn chunk(&self, changelist: &str, file: &str, line: u64) -> Result<Vec<Value>, String> {
        self.authorize(&self.store())?;
        let file = review_file_path(file)?;
        let spec = format!("{file}:{line}-{line}");
        let command = if changelist == crate::workspace::DEFAULT_CHANGELIST {
            vec!["chunk".to_owned(), "-d".to_owned(), spec]
        } else {
            crate::workspace::validate_changelist_name(changelist)
                .map_err(|error| error.to_string())?;
            vec![
                "chunk".to_owned(),
                "-c".to_owned(),
                changelist.to_owned(),
                spec,
            ]
        };
        if let ReviewActiveSource::PendingChangelist(id) = &self.source {
            crate::run_review_chunk(&command[1..], &self.options.repo_root, id)?;
        } else {
            self.run_native(command)?;
        }
        self.bundle()
    }

    fn resolve(
        &self,
        file: &str,
        reference: &str,
        chunk: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        self.authorize(&self.store())?;
        let mut command = vec!["resolve".to_owned(), review_file_path(file)?];
        if let Some(chunk) = chunk {
            command.extend(["-c".to_owned(), chunk.to_owned()]);
        }
        let flag = match reference {
            "current" => Some("-u"),
            "incoming" => Some("-i"),
            "base" => Some("-b"),
            _ => None,
        };
        if let Some(flag) = flag {
            command.push(flag.to_owned());
        } else {
            command.extend(["-a".to_owned(), reference.to_owned()]);
        }
        self.run_native(command)?;
        self.bundle()
    }

    fn assert_bound_changelist(&self, changelist: &str) -> Result<(), String> {
        if let ReviewActiveSource::PendingChangelist(id) = &self.source {
            if id != changelist {
                return Err(format!(
                    "soda: review source changelist '{id}' cannot mutate changelist '{changelist}'"
                ));
            }
        }
        Ok(())
    }

    fn run_native(&self, command: Vec<String>) -> Result<(), String> {
        let output = crate::render_at(&self.options.repo_root, command);
        if output.exit_code != 0 {
            let envelope: Value = serde_json::from_str(&output.stdout)
                .map_err(|error| format!("soda: invalid native action response: {error}"))?;
            return Err(envelope
                .get("error")
                .and_then(Value::as_str)
                .ok_or_else(|| "soda: native action returned no error detail".to_owned())?
                .to_owned());
        }
        Ok(())
    }

    fn store(&self) -> WorkspaceStore {
        WorkspaceStore::new(
            WorkspacePaths::new(&self.options.workspace_dir),
            &self.options.wt_name,
        )
        .with_repository(&self.options.repo_root)
    }

    fn authorize(&self, store: &WorkspaceStore) -> Result<(), String> {
        let state = store.read("0").map_err(|error| error.to_string())?;
        let sources = ReviewSourceState {
            changelists: state.changelists.keys().cloned().collect(),
            ..ReviewSourceState::default()
        };
        self.source
            .mutation_authority(&sources)
            .map_err(|error| error.message)?;
        Ok(())
    }

    fn bundle(&self) -> Result<Vec<Value>, String> {
        let records = create_vdiff_providers(self.options.clone())
            .get_manifest()
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(Value::Object)
            .collect::<Vec<_>>();
        Ok(normalize_vdiff_records(&records, None))
    }
}

fn required_string<'a>(
    action: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<&'a str, String> {
    action
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("soda: vdiff action field {field} must be a non-empty string."))
}

fn required_files(
    action: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Vec<String>, String> {
    let files = action
        .get(field)
        .and_then(Value::as_array)
        .filter(|files| !files.is_empty())
        .ok_or_else(|| {
            format!("soda: vdiff action field {field} must be a non-empty string array.")
        })?;
    files
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
                .ok_or_else(|| {
                    format!("soda: vdiff action field {field} must be a non-empty string array.")
                })
        })
        .collect()
}

fn required_line(action: &serde_json::Map<String, Value>, field: &str) -> Result<u64, String> {
    action
        .get(field)
        .and_then(Value::as_u64)
        .filter(|line| *line > 0)
        .ok_or_else(|| format!("soda: vdiff action field {field} must be a positive integer."))
}

fn review_file_path(path: &str) -> Result<String, String> {
    let normalized = path.replace('\\', "/");
    if std::path::Path::new(path).is_absolute()
        || normalized
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == ".." || part.contains(':'))
    {
        return Err(format!(
            "soda: review file path {path:?} must be repository-relative."
        ));
    }
    Ok(normalized)
}
