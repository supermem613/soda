use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use crate::config::{ConfigKey, ConfigResolver};

// Live `odsp-web` clone measurement: 307 MB over ~34 s. Sampling at 250 ms
// emits ~136 compact NDJSON lines per transfer instead of tens of thousands of
// raw pack-packet callbacks while keeping sub-second stall visibility.
pub(crate) const TRACE_PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

static NEXT_TRACE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub(crate) struct TransportTrace {
    operation_id: String,
    started: Instant,
    writer: Mutex<File>,
}

impl TransportTrace {
    pub(crate) fn resolve(workspace_root: Option<&Path>) -> Option<Arc<Self>> {
        let resolver = match ConfigResolver::from_platform(
            workspace_root.map(Path::to_path_buf),
            BTreeMap::new(),
        ) {
            Ok(resolver) => resolver,
            Err(_) => return None,
        };
        let enabled = match resolver.resolve(ConfigKey::RemoteTraceEnabled) {
            Ok(Some(entry)) => entry.value == "true",
            _ => false,
        };
        if !enabled {
            return None;
        }
        let configured_path = resolver
            .resolve(ConfigKey::RemoteTracePath)
            .ok()
            .flatten()
            .map(|entry| PathBuf::from(entry.value));
        let trace_path = resolve_trace_path(resolver.home_dir(), configured_path.as_deref());
        match Self::open_path(trace_path.clone()) {
            Ok(trace) => Some(trace),
            Err(error) => {
                eprintln!(
                    "soda: warning: could not open remote transport trace {}: {error}",
                    trace_path.display()
                );
                None
            }
        }
    }

    pub(crate) fn open_path(path: PathBuf) -> io::Result<Arc<Self>> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let seq = NEXT_TRACE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let operation_id = format!("{}-{}-{seq}", unix_timestamp_ms(), std::process::id());
        Ok(Arc::new(Self {
            operation_id,
            started: Instant::now(),
            writer: Mutex::new(file),
        }))
    }

    pub(crate) fn record(&self, event: &str, mut fields: Map<String, Value>) {
        let mut record = Map::new();
        record.insert("tsMs".to_owned(), json!(unix_timestamp_ms()));
        record.insert(
            "elapsedMs".to_owned(),
            json!(self.started.elapsed().as_millis() as u64),
        );
        record.insert("pid".to_owned(), json!(std::process::id()));
        record.insert("opId".to_owned(), json!(&self.operation_id));
        record.insert("event".to_owned(), json!(event));
        record.append(&mut fields);
        let Ok(line) = serde_json::to_string(&Value::Object(record)) else {
            return;
        };
        if let Ok(mut file) = self.writer.lock() {
            let _ = file.write_all(line.as_bytes());
            let _ = file.write_all(b"\n");
            // Flush immediately so a stalled or interrupted transport call keeps every
            // preceding event on disk.
            let _ = file.flush();
        }
    }

    pub(crate) fn operation_start(
        &self,
        operation: &str,
        url: Option<&str>,
        remote: Option<&str>,
        branch: Option<&str>,
        refspecs: &[&str],
        autotag: Option<&str>,
    ) {
        let mut fields = Map::new();
        fields.insert("operation".to_owned(), json!(operation));
        if let Some(url) = url {
            fields.insert("url".to_owned(), json!(redact_url(url)));
        }
        if let Some(remote) = remote {
            fields.insert("remote".to_owned(), json!(remote));
        }
        if let Some(branch) = branch {
            fields.insert("branch".to_owned(), json!(branch));
        }
        fields.insert("refspecs".to_owned(), json!(refspecs));
        if let Some(autotag) = autotag {
            fields.insert("autotag".to_owned(), json!(autotag));
        }
        self.record("operation_start", fields);
    }

    pub(crate) fn operation_end(&self, operation: &str, error: Option<&str>) {
        let mut fields = Map::new();
        fields.insert("operation".to_owned(), json!(operation));
        match error {
            Some(message) => {
                fields.insert("status".to_owned(), json!("error"));
                fields.insert("error".to_owned(), json!(redact_text(message)));
            }
            None => {
                fields.insert("status".to_owned(), json!("ok"));
            }
        }
        self.record("operation_end", fields);
    }

    pub(crate) fn credentials_callback(
        &self,
        url: &str,
        username_present: bool,
        allowed_types: u32,
        outcome: &str,
        error_code: Option<&str>,
    ) {
        let mut fields = Map::new();
        fields.insert("url".to_owned(), json!(redact_url(url)));
        fields.insert("usernamePresent".to_owned(), json!(username_present));
        fields.insert("allowedTypes".to_owned(), json!(allowed_types));
        fields.insert("outcome".to_owned(), json!(outcome));
        if let Some(code) = error_code {
            fields.insert("errorCode".to_owned(), json!(code));
        }
        self.record("credentials_callback", fields);
    }

    pub(crate) fn certificate_check(&self, host: &str, outcome: &str) {
        let mut fields = Map::new();
        fields.insert("host".to_owned(), json!(host));
        fields.insert("outcome".to_owned(), json!(outcome));
        self.record("certificate_check", fields);
    }

    pub(crate) fn winhttp_retry(&self, url: Option<&str>) {
        let mut fields = Map::new();
        if let Some(url) = url {
            fields.insert("url".to_owned(), json!(redact_url(url)));
        }
        fields.insert(
            "reason".to_owned(),
            json!("winhttp_compatibility_basic_auth"),
        );
        fields.insert("followRedirects".to_owned(), json!("none"));
        self.record("winhttp_retry", fields);
    }

    pub(crate) fn sideband(&self, bytes: usize, message: &str) {
        let mut fields = Map::new();
        fields.insert("bytes".to_owned(), json!(bytes));
        fields.insert("message".to_owned(), json!(redact_text(message)));
        self.record("sideband", fields);
    }

    pub(crate) fn transfer_progress(&self, stats: &git2::Progress<'_>) {
        let mut fields = Map::new();
        fields.insert("totalObjects".to_owned(), json!(stats.total_objects()));
        fields.insert("indexedObjects".to_owned(), json!(stats.indexed_objects()));
        fields.insert(
            "receivedObjects".to_owned(),
            json!(stats.received_objects()),
        );
        fields.insert("localObjects".to_owned(), json!(stats.local_objects()));
        fields.insert("totalDeltas".to_owned(), json!(stats.total_deltas()));
        fields.insert("indexedDeltas".to_owned(), json!(stats.indexed_deltas()));
        fields.insert("receivedBytes".to_owned(), json!(stats.received_bytes()));
        self.record("transfer_progress", fields);
    }

    pub(crate) fn push_transfer_progress(&self, current: usize, total: usize, bytes: usize) {
        let mut fields = Map::new();
        fields.insert("current".to_owned(), json!(current));
        fields.insert("total".to_owned(), json!(total));
        fields.insert("bytes".to_owned(), json!(bytes));
        self.record("push_transfer_progress", fields);
    }

    pub(crate) fn push_update_reference(&self, reference: &str, status: Option<&str>) {
        let mut fields = Map::new();
        fields.insert("reference".to_owned(), json!(reference));
        match status {
            Some(detail) => {
                fields.insert("status".to_owned(), json!("rejected"));
                fields.insert("detail".to_owned(), json!(redact_text(detail)));
            }
            None => {
                fields.insert("status".to_owned(), json!("ok"));
            }
        }
        self.record("push_update_reference", fields);
    }

    pub(crate) fn connect(&self, direction: &str, status: &str) {
        let mut fields = Map::new();
        fields.insert("direction".to_owned(), json!(direction));
        fields.insert("status".to_owned(), json!(status));
        self.record("connect", fields);
    }

    pub(crate) fn refs_advertised(
        &self,
        total_refs: usize,
        head_refs: usize,
        tag_refs: usize,
        default_branch: Option<&str>,
    ) {
        let mut fields = Map::new();
        fields.insert("totalRefs".to_owned(), json!(total_refs));
        fields.insert("headRefs".to_owned(), json!(head_refs));
        fields.insert("tagRefs".to_owned(), json!(tag_refs));
        if let Some(branch) = default_branch {
            fields.insert("defaultBranch".to_owned(), json!(branch));
        }
        self.record("refs_advertised", fields);
    }

    pub(crate) fn checkout_progress(&self, completed_steps: usize, total_steps: usize) {
        let mut fields = Map::new();
        fields.insert("completedSteps".to_owned(), json!(completed_steps));
        fields.insert("totalSteps".to_owned(), json!(total_steps));
        self.record("checkout_progress", fields);
    }
}

fn default_trace_filename() -> String {
    let seq = NEXT_TRACE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!(
        "remote-transport-{}-{}-{seq}.ndjson",
        unix_timestamp_ms(),
        std::process::id()
    )
}

fn resolve_trace_path(home_dir: &Path, configured: Option<&Path>) -> PathBuf {
    match configured {
        Some(path) => {
            let raw = path.to_string_lossy();
            if path.is_dir() || raw.ends_with('/') || raw.ends_with('\\') {
                path.join(default_trace_filename())
            } else {
                path.to_path_buf()
            }
        }
        None => home_dir
            .join(".sd")
            .join("traces")
            .join(default_trace_filename()),
    }
}

fn unix_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn redact_url(raw: &str) -> String {
    let Some((scheme, rest)) = raw.split_once("://") else {
        return raw.to_owned();
    };
    let (authority, path_and_more) = match rest.find(['/', '?', '#']) {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    let redacted_authority = match authority.rfind('@') {
        Some(at_index) => format!("***@{}", &authority[at_index + 1..]),
        None => authority.to_owned(),
    };
    let redacted_tail = match path_and_more.find(['?', '#']) {
        Some(index) => {
            let prefix = &path_and_more[..index];
            if path_and_more.as_bytes()[index] == b'?' {
                format!("{prefix}?<redacted>")
            } else {
                prefix.to_owned()
            }
        }
        None => path_and_more.to_owned(),
    };
    format!("{scheme}://{redacted_authority}{redacted_tail}")
}

pub(crate) fn redact_text(raw: &str) -> String {
    let stage1 = redact_authorization_headers(raw);
    let stage2 = redact_auth_schemes(&stage1);
    redact_embedded_urls(&stage2)
}

fn redact_authorization_headers(raw: &str) -> String {
    let mut output = String::with_capacity(raw.len());
    let mut rest = raw;
    while !rest.is_empty() {
        let lower = rest.to_ascii_lowercase();
        let Some(pos) = lower.find("authorization:") else {
            output.push_str(rest);
            break;
        };
        let boundary_ok = pos == 0
            || !rest[..pos]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
        if !boundary_ok {
            let split = pos + "authorization:".len();
            output.push_str(&rest[..split]);
            rest = &rest[split..];
            continue;
        }
        output.push_str(&rest[..pos]);
        output.push_str("Authorization: [REDACTED]");
        let after = &rest[pos + "authorization:".len()..];
        match after.find(['\r', '\n']) {
            Some(line_end) => rest = &after[line_end..],
            None => break,
        }
    }
    output
}

fn is_token_delimiter(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '\'' | '"' | ')' | ']' | '}' | '>' | ',' | ';')
}

fn redact_auth_schemes(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        let lower = rest.to_ascii_lowercase();
        let next_match = ["basic", "bearer"]
            .into_iter()
            .filter_map(|scheme| find_auth_scheme(&lower, scheme).map(|pos| (pos, scheme.len())))
            .min_by_key(|&(pos, _)| pos);
        let Some((pos, scheme_len)) = next_match else {
            output.push_str(rest);
            break;
        };
        output.push_str(&rest[..pos + scheme_len]);
        let after_scheme = &rest[pos + scheme_len..];
        let ws_len = after_scheme
            .char_indices()
            .take_while(|&(_, ch)| ch == ' ' || ch == '\t')
            .last()
            .map(|(idx, ch)| idx + ch.len_utf8())
            .unwrap_or(0);
        output.push_str(&after_scheme[..ws_len]);
        let secret_start = &after_scheme[ws_len..];
        let secret_len = secret_start
            .char_indices()
            .find(|&(_, ch)| is_token_delimiter(ch))
            .map(|(idx, _)| idx)
            .unwrap_or(secret_start.len());
        if secret_len > 0 {
            output.push_str("[REDACTED]");
        }
        rest = &secret_start[secret_len..];
    }
    output
}

fn find_auth_scheme(lower: &str, scheme: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(rel) = lower[offset..].find(scheme) {
        let pos = offset + rel;
        let before_ok = pos == 0
            || !lower[..pos]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        let after = &lower[pos + scheme.len()..];
        let after_ok = after.starts_with(' ') || after.starts_with('\t');
        if before_ok && after_ok {
            let trimmed = after.trim_start_matches([' ', '\t']);
            if !trimmed.is_empty() && !trimmed.starts_with("[redacted]") {
                return Some(pos);
            }
        }
        offset = pos + scheme.len();
    }
    None
}

fn redact_embedded_urls(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(sep) = rest.find("://") {
        let scheme_start = rest[..sep]
            .char_indices()
            .rev()
            .take_while(|&(_, ch)| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '-'))
            .last()
            .map(|(idx, _)| idx);
        let Some(start) = scheme_start else {
            let split = sep + 3;
            output.push_str(&rest[..split]);
            rest = &rest[split..];
            continue;
        };
        if !rest[start..sep]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic())
        {
            let split = sep + 3;
            output.push_str(&rest[..split]);
            rest = &rest[split..];
            continue;
        }
        output.push_str(&rest[..start]);
        let url_tail = &rest[start..];
        let url_len = url_tail
            .char_indices()
            .find(|&(_, ch)| is_token_delimiter(ch))
            .map(|(idx, _)| idx)
            .unwrap_or(url_tail.len());
        output.push_str(&redact_url(&url_tail[..url_len]));
        rest = &url_tail[url_len..];
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_url_strips_userinfo_and_query_secrets() {
        assert_eq!(
            redact_url(
                "https://marcus:super-secret-pat@dev.azure.com/org/proj/_git/repo?token=abc#frag"
            ),
            "https://***@dev.azure.com/org/proj/_git/repo?<redacted>"
        );
        assert_eq!(
            redact_url("https://onedrive.visualstudio.com/ODSP-Web/_git/odsp-web"),
            "https://onedrive.visualstudio.com/ODSP-Web/_git/odsp-web"
        );
        assert_eq!(
            redact_url(r"C:\Users\marcusm\repos\soda"),
            r"C:\Users\marcusm\repos\soda"
        );
    }

    #[test]
    fn redact_text_strips_auth_headers_and_embedded_url_secrets() {
        assert_eq!(
            redact_text("Authorization: Basic dXNlcjpwYXNz\nnext line"),
            "Authorization: [REDACTED]\nnext line"
        );
        assert_eq!(
            redact_text(
                "failed https://alice:secret123@example.com/repo.git?code=xyz with Bearer tok999"
            ),
            "failed https://***@example.com/repo.git?<redacted> with Bearer [REDACTED]"
        );
        assert_eq!(
            redact_text(r#"{"Authorization":"Bearer synthetic-pat-123"}"#),
            r#"{"Authorization":"Bearer [REDACTED]"}"#
        );
        assert_eq!(
            redact_text("authentication failed ('Basic c3ludGhldGljOnBhdA==')"),
            "authentication failed ('Basic [REDACTED]')"
        );
        assert_eq!(
            redact_text("connect('https://alice:pw@example.com/repo.git?sig=123')"),
            "connect('https://***@example.com/repo.git?<redacted>')"
        );
    }
}
