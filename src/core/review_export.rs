//! Pure in-memory offline review comments and read-only Markdown instruction export.

use std::cmp::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewMessageRole {
    Human,
    Agent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewTaskStatus {
    Active,
    Resolved,
    Abandoned,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewThreadMessage {
    pub message_id: String,
    pub ts: String,
    pub role: ReviewMessageRole,
    pub actor: String,
    pub body: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewAnchor {
    pub file: String,
    pub side: Option<String>,
    pub line: Option<u64>,
    pub start_line: Option<u64>,
    pub end_line: Option<u64>,
}

impl ReviewAnchor {
    fn into_value(self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("file".to_owned(), Value::String(self.file));
        if let Some(side) = self.side {
            map.insert("side".to_owned(), Value::String(side));
        }
        if let Some(line) = self.line {
            map.insert("line".to_owned(), Value::from(line));
        }
        if let Some(start_line) = self.start_line {
            map.insert("startLine".to_owned(), Value::from(start_line));
        }
        if let Some(end_line) = self.end_line {
            map.insert("endLine".to_owned(), Value::from(end_line));
        }
        Value::Object(map)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewTask {
    pub task_id: String,
    pub thread_id: String,
    pub status: ReviewTaskStatus,
    pub messages: Vec<ReviewThreadMessage>,
    pub body: String,
    pub created_at: String,
    pub updated_at: String,
    pub anchor: Option<Value>,
    pub actor: Option<String>,
    pub last_message: Option<String>,
    pub last_role: Option<ReviewMessageRole>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OfflineCommentStore {
    next_id: u64,
    revision: u64,
    tasks: Vec<ReviewTask>,
}

impl OfflineCommentStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn tasks(&self) -> &[ReviewTask] {
        &self.tasks
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn open_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| task.status == ReviewTaskStatus::Active)
            .count()
    }

    pub fn create_thread(
        &mut self,
        body: &str,
        actor: &str,
        anchor: Option<ReviewAnchor>,
    ) -> Result<ReviewTask, String> {
        let body = body.trim();
        if body.is_empty() {
            return Err("soda: review comment cannot be empty.".to_owned());
        }
        self.next_id += 1;
        self.revision += 1;
        let id = format!("c-{}", self.next_id);
        let ts = current_utc_timestamp();
        let actor_name = if actor.trim().is_empty() {
            "human".to_owned()
        } else {
            actor.trim().to_owned()
        };
        let message = ReviewThreadMessage {
            message_id: format!("m-{}-1", self.next_id),
            ts: ts.clone(),
            role: ReviewMessageRole::Human,
            actor: actor_name.clone(),
            body: body.to_owned(),
        };
        let task = ReviewTask {
            task_id: id.clone(),
            thread_id: id,
            status: ReviewTaskStatus::Active,
            messages: vec![message],
            body: body.to_owned(),
            created_at: ts.clone(),
            updated_at: ts,
            anchor: anchor.map(ReviewAnchor::into_value),
            actor: Some(actor_name),
            last_message: Some(body.to_owned()),
            last_role: Some(ReviewMessageRole::Human),
        };
        self.tasks.push(task.clone());
        Ok(task)
    }

    pub fn reply(
        &mut self,
        thread_id: &str,
        body: &str,
        actor: &str,
    ) -> Result<ReviewTask, String> {
        let body = body.trim();
        if body.is_empty() {
            return Err("soda: review reply cannot be empty.".to_owned());
        }
        let Some(task) = self.tasks.iter_mut().find(|item| item.task_id == thread_id) else {
            return Err(format!("soda: review comment '{thread_id}' was not found."));
        };
        self.revision += 1;
        let ts = current_utc_timestamp();
        let actor_name = if actor.trim().is_empty() {
            "human".to_owned()
        } else {
            actor.trim().to_owned()
        };
        let msg_num = task.messages.len() + 1;
        task.messages.push(ReviewThreadMessage {
            message_id: format!("m-{thread_id}-{msg_num}"),
            ts: ts.clone(),
            role: ReviewMessageRole::Human,
            actor: actor_name,
            body: body.to_owned(),
        });
        task.status = ReviewTaskStatus::Active;
        task.updated_at = ts;
        task.last_message = Some(body.to_owned());
        task.last_role = Some(ReviewMessageRole::Human);
        Ok(task.clone())
    }

    pub fn set_status(
        &mut self,
        thread_id: &str,
        status: ReviewTaskStatus,
        note: Option<&str>,
        actor: &str,
    ) -> Result<ReviewTask, String> {
        let Some(task) = self.tasks.iter_mut().find(|item| item.task_id == thread_id) else {
            return Err(format!("soda: review comment '{thread_id}' was not found."));
        };
        self.revision += 1;
        let ts = current_utc_timestamp();
        if let Some(note) = note.map(str::trim).filter(|text| !text.is_empty()) {
            let actor_name = if actor.trim().is_empty() {
                "human".to_owned()
            } else {
                actor.trim().to_owned()
            };
            let msg_num = task.messages.len() + 1;
            task.messages.push(ReviewThreadMessage {
                message_id: format!("m-{thread_id}-{msg_num}"),
                ts: ts.clone(),
                role: ReviewMessageRole::Human,
                actor: actor_name,
                body: note.to_owned(),
            });
            task.last_message = Some(note.to_owned());
            task.last_role = Some(ReviewMessageRole::Human);
        }
        task.status = status;
        task.updated_at = ts;
        Ok(task.clone())
    }
}

pub(crate) fn current_utc_timestamp() -> String {
    let Ok(duration) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return "1970-01-01T00:00:00.000Z".to_owned();
    };
    let total_seconds = duration.as_secs();
    let Ok(days) = i64::try_from(total_seconds / 86_400) else {
        return "1970-01-01T00:00:00.000Z".to_owned();
    };
    let seconds = total_seconds % 86_400;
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
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        seconds / 3_600,
        (seconds % 3_600) / 60,
        seconds % 60,
        duration.subsec_millis()
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewExportContext {
    pub source_label: String,
    pub source_revision: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewExportSnippet {
    pub text: String,
    pub stale: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewExportResult {
    pub markdown: String,
    pub exported_count: usize,
    pub omitted_resolved_count: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ParsedAnchor {
    file: Option<String>,
    side: Option<String>,
    start_line: Option<u64>,
    end_line: Option<u64>,
}

fn parse_anchor(anchor: Option<&Value>) -> ParsedAnchor {
    let Some(object) = anchor.and_then(Value::as_object) else {
        return ParsedAnchor {
            file: None,
            side: None,
            start_line: None,
            end_line: None,
        };
    };
    let file = object
        .get("file")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let side = object
        .get("side")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let line = object.get("line").and_then(Value::as_u64);
    let start_line = object.get("startLine").and_then(Value::as_u64).or(line);
    let end_line = object.get("endLine").and_then(Value::as_u64).or(start_line);
    ParsedAnchor {
        file,
        side,
        start_line,
        end_line,
    }
}

fn format_hunk_header(anchor: &ParsedAnchor, stale: bool) -> Option<String> {
    let start = anchor.start_line?;
    let end = anchor.end_line.unwrap_or(start).max(start);
    let sign = if anchor.side.as_deref() == Some("old") {
        '-'
    } else {
        '+'
    };
    let count = end - start + 1;
    let range = if count > 1 {
        format!("{sign}{start},{count}")
    } else {
        format!("{sign}{start}")
    };
    if stale {
        Some(format!("@@ {range} @@ stale"))
    } else {
        Some(format!("@@ {range} @@"))
    }
}

/// Returns a backtick fence strictly longer than any backtick run in `content`,
/// using 3 backticks in the common case to keep output compact.
fn safe_backtick_fence(content: &str) -> String {
    let mut longest = 0usize;
    let mut run = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            run += 1;
            if run > longest {
                longest = run;
            }
        } else {
            run = 0;
        }
    }
    "`".repeat(longest.saturating_add(1).max(3))
}

fn sanitize_header_value(value: &str) -> String {
    value.replace(['\r', '\n'], " ").trim().to_owned()
}

fn compare_tasks(
    left: &(&ReviewTask, ParsedAnchor),
    right: &(&ReviewTask, ParsedAnchor),
) -> Ordering {
    let left_file = left.1.file.as_deref().unwrap_or("");
    let right_file = right.1.file.as_deref().unwrap_or("");
    left_file
        .cmp(right_file)
        .then_with(|| {
            left.1
                .start_line
                .unwrap_or(u64::MAX)
                .cmp(&right.1.start_line.unwrap_or(u64::MAX))
        })
        .then_with(|| {
            left.1
                .end_line
                .unwrap_or(u64::MAX)
                .cmp(&right.1.end_line.unwrap_or(u64::MAX))
        })
        .then_with(|| left.1.side.cmp(&right.1.side))
        .then_with(|| left.0.task_id.cmp(&right.0.task_id))
}

/// Formats all unresolved (`Active`) review tasks in deterministic order into
/// compact git-diff-anchored Markdown without mutating any state.
pub fn format_review_instructions<F>(
    context: &ReviewExportContext,
    tasks: &[ReviewTask],
    mut resolve_snippet: F,
) -> ReviewExportResult
where
    F: FnMut(&ReviewTask) -> Option<ReviewExportSnippet>,
{
    let mut active = Vec::new();
    let mut omitted_resolved_count = 0usize;
    for task in tasks {
        if task.status == ReviewTaskStatus::Active {
            active.push((task, parse_anchor(task.anchor.as_ref())));
        } else {
            omitted_resolved_count += 1;
        }
    }
    active.sort_by(compare_tasks);

    let exported_count = active.len();
    let mut out = String::new();
    let source = sanitize_header_value(&context.source_label);
    if !source.is_empty() && source != "working" {
        out.push_str(&source);
        out.push_str("\n\n");
    }

    if active.is_empty() {
        out.push_str("No unresolved review comments.\n");
        return ReviewExportResult {
            markdown: out,
            exported_count: 0,
            omitted_resolved_count,
        };
    }

    for (index, (task, anchor)) in active.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let snippet = resolve_snippet(task);
        let stale = snippet.as_ref().is_some_and(|item| item.stale);

        if let Some(file) = anchor.file.as_deref().map(sanitize_header_value) {
            let is_old = anchor.side.as_deref() == Some("old");
            let file_header = if is_old {
                format!("--- a/{file}")
            } else {
                format!("+++ b/{file}")
            };
            let line_prefix = if is_old { '-' } else { '+' };

            let mut diff_block = String::new();
            diff_block.push_str(&file_header);
            if anchor.start_line.is_none() && stale {
                diff_block.push_str(" (stale)");
            }
            diff_block.push('\n');

            if let Some(hunk) = format_hunk_header(anchor, stale) {
                diff_block.push_str(&hunk);
                diff_block.push('\n');
            }

            if let Some(snippet) = snippet.as_ref().filter(|item| !item.stale) {
                for line in snippet.text.lines() {
                    diff_block.push(line_prefix);
                    diff_block.push_str(line);
                    diff_block.push('\n');
                }
            }

            let fence = safe_backtick_fence(&diff_block);
            out.push_str(&fence);
            out.push_str("diff\n");
            out.push_str(&diff_block);
            out.push_str(&fence);
            out.push('\n');
        }

        for (msg_idx, message) in task.messages.iter().enumerate() {
            if msg_idx > 0 {
                out.push('\n');
            }
            if message.role == ReviewMessageRole::Agent {
                out.push_str("agent: ");
            }
            out.push_str(message.body.trim_end());
            out.push('\n');
        }
    }

    ReviewExportResult {
        markdown: out,
        exported_count,
        omitted_resolved_count,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn make_task(
        id: &str,
        status: ReviewTaskStatus,
        anchor: Option<Value>,
        body: &str,
    ) -> ReviewTask {
        ReviewTask {
            task_id: id.to_owned(),
            thread_id: id.to_owned(),
            status,
            messages: vec![ReviewThreadMessage {
                message_id: format!("h-{id}"),
                ts: "2026-08-14T12:00:00.000Z".to_owned(),
                role: ReviewMessageRole::Human,
                actor: "human".to_owned(),
                body: body.to_owned(),
            }],
            body: body.to_owned(),
            created_at: "2026-08-14T12:00:00.000Z".to_owned(),
            updated_at: "2026-08-14T12:00:00.000Z".to_owned(),
            anchor,
            actor: Some("human".to_owned()),
            last_message: Some(body.to_owned()),
            last_role: Some(ReviewMessageRole::Human),
        }
    }

    #[test]
    fn exports_all_unresolved_comments_in_deterministic_order_and_omits_closed() {
        let context = ReviewExportContext {
            source_label: "working".to_owned(),
            source_revision: "abcdef1234567890".to_owned(),
        };
        let tasks = vec![
            make_task(
                "t-z",
                ReviewTaskStatus::Active,
                Some(json!({"file": "src/z.rs", "line": 40})),
                "check z",
            ),
            make_task(
                "t-closed",
                ReviewTaskStatus::Resolved,
                Some(json!({"file": "src/a.rs", "line": 1})),
                "already done",
            ),
            make_task(
                "t-a2",
                ReviewTaskStatus::Active,
                Some(json!({"file": "src/a.rs", "startLine": 10, "endLine": 14, "side": "old"})),
                "check deleted range",
            ),
            make_task(
                "t-a1",
                ReviewTaskStatus::Active,
                Some(json!({"file": "src/a.rs", "line": 3})),
                "check early line",
            ),
        ];

        let result = format_review_instructions(&context, &tasks, |task| {
            Some(ReviewExportSnippet {
                text: format!("snippet for {}", task.task_id),
                stale: task.task_id == "t-z",
            })
        });

        assert_eq!(result.exported_count, 3);
        assert_eq!(result.omitted_resolved_count, 1);
        assert_eq!(
            result.markdown,
            concat!(
                "```diff\n",
                "+++ b/src/a.rs\n",
                "@@ +3 @@\n",
                "+snippet for t-a1\n",
                "```\n",
                "check early line\n",
                "\n",
                "```diff\n",
                "--- a/src/a.rs\n",
                "@@ -10,5 @@\n",
                "-snippet for t-a2\n",
                "```\n",
                "check deleted range\n",
                "\n",
                "```diff\n",
                "+++ b/src/z.rs\n",
                "@@ +40 @@ stale\n",
                "```\n",
                "check z\n",
            )
        );
    }

    #[test]
    fn widens_backtick_fence_when_code_snippet_contains_backticks() {
        let context = ReviewExportContext {
            source_label: "working".to_owned(),
            source_revision: "rev-001".to_owned(),
        };
        let tasks = vec![make_task(
            "t-1",
            ReviewTaskStatus::Active,
            Some(json!({"file": "src/lib.rs", "line": 5})),
            "check fence escaping",
        )];

        let result = format_review_instructions(&context, &tasks, |_| {
            Some(ReviewExportSnippet {
                text: "let x = \"```\";".to_owned(),
                stale: false,
            })
        });

        assert_eq!(result.exported_count, 1);
        assert!(result.markdown.contains("````diff\n"));
        assert!(result.markdown.contains("\n````\ncheck fence escaping\n"));
    }

    #[test]
    fn offline_store_creates_replies_resolves_and_exports() {
        let mut store = OfflineCommentStore::new();
        let created = match store.create_thread(
            "Please guard null input",
            "human",
            Some(ReviewAnchor {
                file: "src/a.rs".to_owned(),
                side: Some("new".to_owned()),
                line: None,
                start_line: Some(4),
                end_line: Some(6),
            }),
        ) {
            Ok(task) => task,
            Err(error) => panic!("create comment failed: {error}"),
        };
        assert_eq!(store.open_count(), 1);
        if let Err(error) = store.reply(&created.task_id, "Especially empty strings", "human") {
            panic!("reply failed: {error}");
        }
        assert_eq!(store.tasks()[0].messages.len(), 2);
        if let Err(error) =
            store.set_status(&created.task_id, ReviewTaskStatus::Resolved, None, "human")
        {
            panic!("resolve failed: {error}");
        }
        assert_eq!(store.open_count(), 0);

        let context = ReviewExportContext {
            source_label: "working".to_owned(),
            source_revision: "working".to_owned(),
        };
        let result = format_review_instructions(&context, store.tasks(), |_| None);
        assert_eq!(result.exported_count, 0);
        assert_eq!(result.omitted_resolved_count, 1);
        assert_eq!(result.markdown, "No unresolved review comments.\n");
    }
}
