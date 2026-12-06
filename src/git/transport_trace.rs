use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::config::{ConfigKey, ConfigResolver};

// Live `odsp-web` clone measurement: 307 MB over ~34 s. Sampling at 250 ms
// emits ~136 compact NDJSON lines per transfer instead of tens of thousands of
// raw pack-packet callbacks while keeping sub-second stall visibility.
pub(crate) const TRACE_PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

static NEXT_TRACE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TraceRecord<'a> {
    ts_ms: u64,
    elapsed_ms: u64,
    pid: u32,
    op_id: &'a str,
    #[serde(flatten)]
    payload: TraceEvent<'a>,
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum TraceEvent<'a> {
    #[serde(rename_all = "camelCase")]
    OperationStart {
        operation: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        remote: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        branch: Option<&'a str>,
        refspecs: &'a [&'a str],
        #[serde(skip_serializing_if = "Option::is_none")]
        autotag: Option<&'a str>,
    },
    #[serde(rename_all = "camelCase")]
    OperationEnd {
        operation: &'a str,
        status: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    CredentialsCallback {
        url: String,
        username_present: bool,
        allowed_types: u32,
        outcome: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        error_code: Option<&'a str>,
    },
    #[serde(rename_all = "camelCase")]
    CertificateCheck { host: &'a str, outcome: &'a str },
    #[serde(rename_all = "camelCase")]
    WinhttpRetry {
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        reason: &'a str,
        follow_redirects: &'a str,
    },
    #[serde(rename_all = "camelCase")]
    Sideband { bytes: usize, message: String },
    #[serde(rename_all = "camelCase")]
    TransferProgress {
        total_objects: usize,
        indexed_objects: usize,
        received_objects: usize,
        local_objects: usize,
        total_deltas: usize,
        indexed_deltas: usize,
        received_bytes: usize,
    },
    #[serde(rename_all = "camelCase")]
    PushTransferProgress {
        current: usize,
        total: usize,
        bytes: usize,
    },
    #[serde(rename_all = "camelCase")]
    PushUpdateReference {
        reference: &'a str,
        status: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Connect { direction: &'a str, status: &'a str },
    #[serde(rename_all = "camelCase")]
    RefsAdvertised {
        total_refs: usize,
        head_refs: usize,
        tag_refs: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        default_branch: Option<&'a str>,
    },
    #[serde(rename_all = "camelCase")]
    CheckoutProgress {
        completed_steps: usize,
        total_steps: usize,
    },
}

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
            .filter(|entry| entry.source != crate::config::ConfigSource::Default)
            .map(|entry| PathBuf::from(entry.value));
        let trace_path = resolve_trace_path(resolver.home_dir(), configured_path.as_deref());
        match Self::open_path(trace_path.clone()) {
            Ok(trace) => Some(trace),
            Err(error) => {
                crate::progress::detail(format!(
                    "Warning: could not open remote transport trace {}: {error}",
                    trace_path.display()
                ));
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

    fn record(&self, payload: TraceEvent<'_>) {
        let record = TraceRecord {
            ts_ms: unix_timestamp_ms(),
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            pid: std::process::id(),
            op_id: &self.operation_id,
            payload,
        };
        let Ok(mut line) = serde_json::to_vec(&record) else {
            return;
        };
        line.push(b'\n');
        if let Ok(mut file) = self.writer.lock() {
            let _ = file.write_all(&line);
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
        self.record(TraceEvent::OperationStart {
            operation,
            url: url.map(redact_url),
            remote,
            branch,
            refspecs,
            autotag,
        });
    }

    pub(crate) fn operation_end(&self, operation: &str, error: Option<&str>) {
        let (status, redacted_error) = match error {
            Some(message) => ("error", Some(redact_text(message))),
            None => ("ok", None),
        };
        self.record(TraceEvent::OperationEnd {
            operation,
            status,
            error: redacted_error,
        });
    }

    pub(crate) fn credentials_callback(
        &self,
        url: &str,
        username_present: bool,
        allowed_types: u32,
        outcome: &str,
        error_code: Option<&str>,
    ) {
        self.record(TraceEvent::CredentialsCallback {
            url: redact_url(url),
            username_present,
            allowed_types,
            outcome,
            error_code,
        });
    }

    pub(crate) fn certificate_check(&self, host: &str, outcome: &str) {
        self.record(TraceEvent::CertificateCheck { host, outcome });
    }

    pub(crate) fn winhttp_retry(&self, url: Option<&str>) {
        self.record(TraceEvent::WinhttpRetry {
            url: url.map(redact_url),
            reason: "winhttp_compatibility_basic_auth",
            follow_redirects: "none",
        });
    }

    pub(crate) fn sideband(&self, bytes: usize, message: &str) {
        self.record(TraceEvent::Sideband {
            bytes,
            message: redact_text(message),
        });
    }

    pub(crate) fn transfer_progress(&self, stats: &git2::Progress<'_>) {
        self.record(TraceEvent::TransferProgress {
            total_objects: stats.total_objects(),
            indexed_objects: stats.indexed_objects(),
            received_objects: stats.received_objects(),
            local_objects: stats.local_objects(),
            total_deltas: stats.total_deltas(),
            indexed_deltas: stats.indexed_deltas(),
            received_bytes: stats.received_bytes(),
        });
    }

    pub(crate) fn push_transfer_progress(&self, current: usize, total: usize, bytes: usize) {
        self.record(TraceEvent::PushTransferProgress {
            current,
            total,
            bytes,
        });
    }

    pub(crate) fn push_update_reference(&self, reference: &str, status: Option<&str>) {
        let (status, detail) = match status {
            Some(detail) => ("rejected", Some(redact_text(detail))),
            None => ("ok", None),
        };
        self.record(TraceEvent::PushUpdateReference {
            reference,
            status,
            detail,
        });
    }

    pub(crate) fn connect(&self, direction: &str, status: &str) {
        self.record(TraceEvent::Connect { direction, status });
    }

    pub(crate) fn refs_advertised(
        &self,
        total_refs: usize,
        head_refs: usize,
        tag_refs: usize,
        default_branch: Option<&str>,
    ) {
        self.record(TraceEvent::RefsAdvertised {
            total_refs,
            head_refs,
            tag_refs,
            default_branch,
        });
    }

    pub(crate) fn checkout_progress(&self, completed_steps: usize, total_steps: usize) {
        self.record(TraceEvent::CheckoutProgress {
            completed_steps,
            total_steps,
        });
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
        assert_eq!(redact_url(r"C:\repos\soda"), r"C:\repos\soda");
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

    #[test]
    fn concurrent_trace_records_write_intact_ndjson_lines() {
        use crate::test_support::Required;

        let dir = std::env::temp_dir().join(format!(
            "soda-trace-concurrent-{}-{}",
            std::process::id(),
            unix_timestamp_ms()
        ));
        std::fs::create_dir_all(&dir).required("create temp trace dir");
        let path = dir.join("concurrent.ndjson");
        let trace = TransportTrace::open_path(path.clone()).required("open concurrent trace");
        let mut handles = Vec::new();
        for worker in 0..4usize {
            let trace = std::sync::Arc::clone(&trace);
            handles.push(std::thread::spawn(move || {
                for step in 0..25usize {
                    trace.checkout_progress(worker * 100 + step, 400);
                }
            }));
        }
        for handle in handles {
            handle.join().required("trace worker joins");
        }
        let raw = std::fs::read_to_string(&path).required("read concurrent trace");
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 100);
        for line in lines {
            let parsed: serde_json::Value =
                serde_json::from_str(line).required("each NDJSON line must parse cleanly");
            assert_eq!(parsed["event"], "checkout_progress");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
