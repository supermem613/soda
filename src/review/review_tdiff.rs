use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use serde_json::Value;

use crate::git_engine::GitRepository;
use crate::review_captured::{resolve_offline_review_source, ReviewCapturedError};
use crate::review_providers::{create_review_providers, ReviewDiffOptions, ReviewProviderOptions};
use crate::review_records::{classify_vdiff_record, normalize_vdiff_records, VdiffRecordKind};
use crate::review_source::{
    ResolvedReviewSource, ReviewActiveSource, ReviewSourceKind, ReviewSourceOptions,
    ReviewSourceState,
};

#[derive(Debug)]
pub enum ReviewTdiffError {
    Invalid(String),
    Captured(ReviewCapturedError),
    Live(String),
}

impl fmt::Display for ReviewTdiffError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::Captured(error) => error.fmt(formatter),
            Self::Live(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ReviewTdiffError {}

#[derive(Clone, Debug)]
pub(crate) struct ReviewTdiffRequest {
    pub source: ReviewSourceOptions,
    pub target: Option<String>,
    pub history_alias: bool,
}

pub fn run(
    args: &[String],
    working_dir: &Path,
    stdin_text: Option<&str>,
) -> Result<String, ReviewTdiffError> {
    let request = parse_request(args)?;
    if !request.source.stdin && request.source.from_diff.is_none() {
        let (options, active, repository) =
            provider_options_for_request_with_repository(working_dir, &request)?;
        return render_provider_text_with_repository(options, &repository, &active);
    }
    let captured =
        resolve_offline_review_source("tdiff", None, &request.source, stdin_text, working_dir)
            .map_err(ReviewTdiffError::Captured)?
            .ok_or_else(|| {
                ReviewTdiffError::Invalid("soda: no captured diff was supplied.".to_owned())
            })?;
    render_review_text(&normalize_vdiff_records(&captured.records, None))
}

pub(crate) fn parse_request(args: &[String]) -> Result<ReviewTdiffRequest, ReviewTdiffError> {
    let mut options = ReviewSourceOptions::default();
    let mut target = None;
    let mut index = 0;
    let mut after_double_dash = false;
    while index < args.len() {
        if after_double_dash {
            if target.is_none() {
                target = Some(args[index].clone());
                index += 1;
                continue;
            }
            return Err(ReviewTdiffError::Invalid(format!(
                "soda: tdiff source '{}' is not yet supported by the Rust renderer.",
                args[index]
            )));
        }
        match args[index].as_str() {
            "--" => {
                after_double_dash = true;
            }
            "-i" => options.stdin = true,
            "-p" => {
                index += 1;
                options.from_diff = Some(
                    args.get(index)
                        .ok_or_else(|| {
                            ReviewTdiffError::Invalid("soda: tdiff -p requires a file.".to_owned())
                        })?
                        .clone(),
                );
            }
            "-c" | "-s" | "-m" => {
                let option = args[index].as_str();
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    ReviewTdiffError::Invalid(format!("soda: tdiff {option} requires a value."))
                })?;
                if option == "-c" {
                    options.c = Some(value.clone());
                } else if option == "-s" {
                    options.stream = Some(value.clone());
                } else {
                    options.m = Some(value.clone());
                }
            }
            value if !value.starts_with('-') && target.is_none() => {
                target = Some(value.to_owned());
            }
            option => {
                return Err(ReviewTdiffError::Invalid(format!(
                    "soda: tdiff source '{option}' is not yet supported by the Rust renderer."
                )));
            }
        }
        index += 1;
    }
    crate::review_source::assert_review_source_selector("tdiff", target.as_deref(), &options)
        .map_err(|error| ReviewTdiffError::Invalid(error.message))?;
    let history_alias = crate::review_source::is_review_history_alias(target.as_deref());
    crate::review_source::assert_history_depth_alias_only("tdiff", history_alias, &options)
        .map_err(|error| ReviewTdiffError::Invalid(error.message))?;
    Ok(ReviewTdiffRequest {
        source: options,
        target,
        history_alias,
    })
}

pub fn stdin_mode_requested(args: &[String]) -> bool {
    let option_args = args
        .iter()
        .take_while(|argument| argument.as_str() != "--")
        .cloned()
        .collect::<Vec<_>>();
    parse_request(&option_args).is_ok_and(|request| request.source.stdin)
}

pub(crate) fn provider_options_for_request_with_repository(
    working_dir: &Path,
    request: &ReviewTdiffRequest,
) -> Result<(ReviewProviderOptions, ReviewActiveSource, GitRepository), ReviewTdiffError> {
    let _sample = crate::perf::sample("review:load-state");
    let (mut provider_options, initialized, repository) =
        provider_options_with_repository(working_dir)?;
    if let Some(target) = request
        .target
        .as_deref()
        .filter(|target| target.to_ascii_lowercase().ends_with(".dpk"))
    {
        let path = working_dir.join(target);
        provider_options.resolved_source = Some(ResolvedReviewSource {
            kind: ReviewSourceKind::Dpk,
            id: target.to_owned(),
            stream: None,
            c: None,
            dpk_path: Some(path.to_string_lossy().into_owned()),
        });
        return Ok((
            provider_options,
            ReviewActiveSource::Dpk(target.to_owned()),
            repository,
        ));
    }
    if !initialized {
        return Err(ReviewTdiffError::Invalid(
            "soda: the current repository is not a soda workspace.".to_owned(),
        ));
    }
    if let Some(selector) = request.source.stream.as_deref() {
        if let Some(entry) = crate::dpk_sidequest::review_source(working_dir, selector)
            .map_err(|error| ReviewTdiffError::Invalid(error.to_string()))?
        {
            return Ok((
                provider_options,
                ReviewActiveSource::Sidequest(entry.name),
                repository,
            ));
        }
    }
    let state = read_source_state(&provider_options)?;
    if let Some(stream) = request.source.stream.as_deref() {
        let name = if stream == "." {
            state.current_stream.as_str()
        } else {
            stream
        };
        if !state.streams.contains(name) {
            return Err(ReviewTdiffError::Invalid(format!(
                "soda: stream '{name}' does not exist."
            )));
        }
    }
    if request.history_alias {
        let depth = crate::review_source::resolve_review_history_depth(&request.source);
        if depth > usize::MAX as f64 {
            return Err(ReviewTdiffError::Invalid(
                "soda: tdiff history depth is too large.".to_owned(),
            ));
        }
        provider_options.ellipsis_alias = true;
        provider_options.history_depth = depth as usize;
        return Ok((
            provider_options,
            ReviewActiveSource::HistoryWorkingSet,
            repository,
        ));
    }
    if request.target.is_some() {
        provider_options.resolved_source = crate::review_source::resolve_review_source(
            request.target.as_deref(),
            &request.source,
            &state,
        );
        if let Some(source) = &provider_options.resolved_source {
            provider_options.committed_preview_mode = source.kind != ReviewSourceKind::Stream;
            provider_options.active_diff_options = ReviewDiffOptions {
                c: source.c.clone(),
                stream: source.stream.clone(),
            };
        }
        let active = ReviewActiveSource::from_resolved(provider_options.resolved_source.as_ref());
        return Ok((provider_options, active, repository));
    }
    provider_options.active_diff_options = ReviewDiffOptions {
        c: request.source.c.clone(),
        stream: request.source.stream.clone(),
    };
    provider_options.committed_preview_mode = request.source.c.is_some();
    let active = ReviewActiveSource::from_resolved(
        crate::review_source::resolve_review_source(None, &request.source, &state).as_ref(),
    );
    Ok((provider_options, active, repository))
}

pub(crate) fn read_source_state(
    options: &ReviewProviderOptions,
) -> Result<ReviewSourceState, ReviewTdiffError> {
    let paths = crate::workspace_paths::WorkspacePaths::new(&options.workspace_dir);
    let (pending, _) = crate::sidecar::read_pending(
        &paths.pending_path(&options.wt_name),
        crate::workspace::default_pending_state("0"),
    )
    .map_err(|error| ReviewTdiffError::Live(error.to_string()))?;
    let mut state = ReviewSourceState {
        changelists: pending.changelists.keys().cloned().collect(),
        ..ReviewSourceState::default()
    };
    let streams_path = paths.streams_path();
    match fs::read_to_string(&streams_path) {
        Ok(text) => {
            let streams: Value = serde_json::from_str(&text).map_err(|error| {
                ReviewTdiffError::Live(format!("soda: invalid streams state: {error}"))
            })?;
            state.streams = streams
                .get("streams")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    ReviewTdiffError::Live("soda: streams state has no streams.".to_owned())
                })?
                .keys()
                .cloned()
                .collect();
            state.current_stream = streams
                .get("current")
                .and_then(|current| current.get(&options.wt_name))
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ReviewTdiffError::Live("soda: streams state has no current stream.".to_owned())
                })?
                .to_owned();
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            state.current_stream = "default".to_owned();
            state.streams.insert("default".to_owned());
        }
        Err(error) => return Err(ReviewTdiffError::Live(error.to_string())),
    }
    Ok(state)
}

/// Discovers repository and workspace metadata directly without running a full status scan.
pub(crate) fn provider_options_with_repository(
    working_dir: &Path,
) -> Result<(ReviewProviderOptions, bool, GitRepository), ReviewTdiffError> {
    // WHY: Review startup only needs repo metadata, not a full status scan.
    let repository = GitRepository::discover(working_dir)
        .map_err(|error| ReviewTdiffError::Live(error.to_string()))?;
    let info = repository.info();
    let repo_root = info.worktree.clone().ok_or_else(|| {
        ReviewTdiffError::Live("the current repository has no worktree".to_owned())
    })?;
    let worktree = if info.git_dir == info.common_git_dir {
        "main".to_owned()
    } else {
        info.git_dir
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("main")
            .to_owned()
    };
    let workspace_root = info.common_git_dir.parent().ok_or_else(|| {
        ReviewTdiffError::Live("repository common git directory has no parent".to_owned())
    })?;
    let initialized = crate::workspace_init::read_repo_meta_for_repository(&repository)
        .map_err(|error| ReviewTdiffError::Live(error.to_string()))?
        .is_some();
    let home_dir = crate::config::platform_home_dir()
        .map_err(|error| ReviewTdiffError::Live(error.to_string()))?;
    let display_repo_root =
        crate::status::format_display_path(&repo_root.to_string_lossy(), cfg!(windows));
    let display_workspace_root =
        crate::status::format_display_path(&workspace_root.to_string_lossy(), cfg!(windows));
    let mut provider_options =
        ReviewProviderOptions::for_repository(display_repo_root, home_dir, worktree);
    provider_options.workspace_dir = Path::new(&display_workspace_root).join(".sd");
    Ok((provider_options, initialized, repository))
}

fn render_provider_text_with_repository(
    options: ReviewProviderOptions,
    repository: &GitRepository,
    active: &ReviewActiveSource,
) -> Result<String, ReviewTdiffError> {
    let _sample = crate::perf::sample("review:render");
    let providers = create_review_providers(options);
    let records = match active {
        ReviewActiveSource::Sidequest(name) => providers.sidequest_records(name),
        _ => providers.get_bundle_with_repository(repository),
    }
    .map_err(|error| ReviewTdiffError::Live(error.to_string()))?
    .into_iter()
    .map(Value::Object)
    .collect::<Vec<_>>();
    let sources = providers
        .get_sources_with_repository(repository)
        .map_err(|error| ReviewTdiffError::Live(error.to_string()))?
        .unwrap_or_default()
        .into_iter()
        .map(|source| (source.id, source.label))
        .collect::<Vec<_>>();
    render_review_text_with_sources(&normalize_vdiff_records(&records, None), &sources)
}

pub fn render_review_text(records: &[Value]) -> Result<String, ReviewTdiffError> {
    render_review_text_with_sources(records, &[])
}

fn render_review_text_with_sources(
    records: &[Value],
    sources: &[(String, String)],
) -> Result<String, ReviewTdiffError> {
    let _sample = crate::perf::sample("review:render");
    let mut lines = vec!["sd tdiff".to_owned()];
    for (id, label) in sources {
        lines.push(format!(
            "source {} {}",
            sanitize_terminal_text(id),
            sanitize_terminal_text(label)
        ));
    }
    for record in records {
        match classify_vdiff_record(record) {
            Some(VdiffRecordKind::Meta) => {
                if let Some(sidequest) = record.get("sidequest") {
                    if let Some(name) = sidequest["name"].as_str() {
                        let stale = if sidequest["stale"] == true {
                            " (stale)"
                        } else {
                            ""
                        };
                        lines.push(format!(
                            "Sidequest: {}{stale}",
                            sanitize_terminal_text(name)
                        ));
                    }
                }
                if let Some(head) = record.get("head").and_then(Value::as_str) {
                    if !head.is_empty() {
                        lines.push(format!("head {}", sanitize_terminal_text(head)));
                    }
                }
            }
            Some(VdiffRecordKind::File) => {
                let path = record
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("(unknown)");
                let changelist = record
                    .get("cl")
                    .and_then(Value::as_str)
                    .unwrap_or("default");
                let action = match record
                    .get("action")
                    .and_then(Value::as_str)
                    .unwrap_or("edit")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "add" => "A",
                    "delete" => "D",
                    "rename" => "R",
                    _ => "M",
                };
                lines.push(String::new());
                lines.push(format!(
                    "> {action} {} [{}]",
                    sanitize_terminal_text(path),
                    sanitize_terminal_text(changelist)
                ));
                if let Some(diff) = record.get("diff").and_then(Value::as_str) {
                    lines.extend(diff.split('\n').map(|line| {
                        sanitize_terminal_text(line.strip_suffix('\r').unwrap_or(line))
                    }));
                }
            }
            Some(VdiffRecordKind::Merge) => {
                let path = required_string(record, "path")?;
                let unresolved = record
                    .get("unresolved")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| {
                        ReviewTdiffError::Invalid(
                            "soda: tdiff merge record requires 'unresolved'.".to_owned(),
                        )
                    })?;
                lines.push(String::new());
                lines.push(format!(
                    "> conflict {} ({unresolved} unresolved)",
                    sanitize_terminal_text(path)
                ));
            }
            Some(VdiffRecordKind::MergeChunk) => {
                lines.push(format!(
                    "> {} {}",
                    sanitize_terminal_text(required_string(record, "status")?),
                    sanitize_terminal_text(required_string(record, "chunk")?)
                ));
            }
            Some(VdiffRecordKind::Chunk) => {}
            _ => {
                return Err(ReviewTdiffError::Invalid(
                    "soda: this review record is not yet supported by the Rust tdiff renderer."
                        .to_owned(),
                ));
            }
        }
    }
    lines.push("read-only non-interactive output".to_owned());
    Ok(format!("{}\n", lines.join("\n")))
}

pub(crate) fn sanitize_terminal_text(value: &str) -> String {
    value
        .chars()
        .filter(|character| {
            let code = *character as u32;
            let visible = (32..128).contains(&code) || code > 159;
            let unsafe_format = code == 0x061c
                || (0x200b..=0x200f).contains(&code)
                || (0x202a..=0x202e).contains(&code)
                || (0x2060..=0x2069).contains(&code)
                || code == 0xfeff;
            visible && !unsafe_format
        })
        .collect()
}

fn required_string<'a>(record: &'a Value, key: &str) -> Result<&'a str, ReviewTdiffError> {
    record.get(key).and_then(Value::as_str).ok_or_else(|| {
        ReviewTdiffError::Invalid(format!("soda: tdiff file record requires '{key}'."))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn quality_stdin_mode_respects_option_values() {
        assert!(stdin_mode_requested(&args(&["-i"])));
        assert!(!stdin_mode_requested(&args(&["-p", "-i"])));
        assert!(!stdin_mode_requested(&args(&["--", "-i"])));
        assert!(!stdin_mode_requested(&args(&["-p"])));
    }
}
