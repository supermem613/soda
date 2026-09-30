use serde_json::{json, Map, Value};
use soda_rs::review_mcp::{handle_review_mcp_message, run_review_mcp_stdio, ReviewMcpRunner};
use std::io::{self, Cursor, Write};

fn noop_runner() -> impl FnMut(&str, Option<&str>, &Map<String, Value>) -> Result<Value, String> {
    |_verb, _target, _options| Ok(Value::Null)
}

#[test]
fn review_mcp_initialize_advertises_server_info() {
    let mut runner = noop_runner();
    let response = handle_review_mcp_message(
        json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "copilot", "version": "1"}
            }
        }),
        &mut runner,
    );

    assert_eq!(
        response
            .get("result")
            .and_then(|result| result.get("protocolVersion"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        "2024-11-05",
        "MCP initialize must advertise protocol version 2024-11-05"
    );
    assert_eq!(
        response
            .get("result")
            .and_then(|result| result.get("serverInfo"))
            .and_then(|server_info| server_info.get("name"))
            .and_then(Value::as_str),
        Some("sd-review")
    );
    assert!(response
        .get("result")
        .and_then(|result| result.get("serverInfo"))
        .and_then(|server_info| server_info.get("version"))
        .and_then(Value::as_str)
        .is_some_and(|version| !version.is_empty()));
}

#[test]
fn review_mcp_ping_returns_an_empty_result() {
    let mut runner = noop_runner();
    let response = handle_review_mcp_message(
        json!({"jsonrpc": "2.0", "id": 9, "method": "ping"}),
        &mut runner,
    );

    assert_eq!(response.get("id"), Some(&json!(9)));
    assert_eq!(response.get("result"), Some(&json!({})));
    assert!(response.get("error").is_none());
}

#[test]
fn review_mcp_lists_all_review_control_plane_tools() {
    let mut runner = noop_runner();
    let response = handle_review_mcp_message(
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        &mut runner,
    );
    let names: Vec<&str> = response
        .get("result")
        .and_then(|result| result.get("tools"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str))
        .collect();

    for name in [
        "review_list",
        "review_inbox",
        "review_show",
        "review_claim",
        "review_reply",
        "review_resolve",
        "review_note",
        "review_navigate",
        "review_release",
        "review_abandon",
    ] {
        assert!(names.contains(&name), "tools/list must include {name}");
    }
}

#[test]
fn review_mcp_tools_call_maps_review_inbox_arguments_and_serializes_result() {
    let mut calls = Vec::new();
    let mut runner =
        |verb: &str, target: Option<&str>, options: &Map<String, Value>| -> Result<Value, String> {
            calls.push((verb.to_owned(), target.map(str::to_owned), options.clone()));
            Ok(json!({"sessionId": target.unwrap_or_default(), "tasks": []}))
        };
    let response = handle_review_mcp_message(
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "review_inbox",
                "arguments": {"session": "vdiff-worker-12088", "state": "waiting"}
            }
        }),
        &mut runner,
    );

    assert_eq!(
        calls,
        vec![(
            "inbox".to_owned(),
            Some("vdiff-worker-12088".to_owned()),
            Map::from_iter([
                ("session".to_owned(), json!("vdiff-worker-12088")),
                ("state".to_owned(), json!("waiting")),
            ])
        )]
    );
    let text = response
        .get("result")
        .and_then(|result| result.get("content"))
        .and_then(Value::as_array)
        .and_then(|content| content.first())
        .and_then(|entry| entry.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(text.contains("vdiff-worker-12088"));
}

#[test]
fn review_mcp_reports_unknown_method_and_tool_errors() {
    let mut runner = noop_runner();
    let method_error = handle_review_mcp_message(
        json!({"jsonrpc": "2.0", "id": 3, "method": "unknown/method"}),
        &mut runner,
    );
    let tool_error = handle_review_mcp_message(
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {"name": "review_missing", "arguments": {}}
        }),
        &mut runner,
    );

    assert_eq!(
        method_error
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str),
        Some("Method not found: unknown/method")
    );
    assert_eq!(
        tool_error
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str),
        Some("Unknown tool: review_missing")
    );
}

#[test]
fn review_mcp_stdio_answers_newline_delimited_json() {
    let input = json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "initialize",
        "params": {"protocolVersion": "2024-11-05"}
    })
    .to_string()
        + "\n";
    let mut output = RecordingWriter::default();
    let mut runner = noop_runner();

    run_review_mcp_stdio(Cursor::new(input), &mut output, &mut runner).unwrap();

    let line = String::from_utf8(output.bytes)
        .unwrap()
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .to_owned();
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response.get("id"), Some(&json!(0)));
    assert_eq!(
        response
            .get("result")
            .and_then(|result| result.get("protocolVersion"))
            .and_then(Value::as_str),
        Some("2024-11-05")
    );
}

#[test]
fn review_mcp_stdio_answers_content_length_frames() {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let input = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
    let mut output = RecordingWriter::default();
    let mut runner = noop_runner();

    run_review_mcp_stdio(Cursor::new(input), &mut output, &mut runner).unwrap();

    let response: Value = String::from_utf8(output.bytes)
        .unwrap()
        .lines()
        .find(|line| line.contains("review_inbox"))
        .map(|line| serde_json::from_str(line).unwrap())
        .unwrap_or_default();
    let names: Vec<&str> = response
        .get("result")
        .and_then(|result| result.get("tools"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str))
        .collect();
    assert!(names.contains(&"review_inbox"));
}

#[test]
fn review_mcp_stdio_ignores_notification_before_following_response() {
    let input = format!(
        "{}\n{}\n",
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 7, "method": "ping"})
    );
    let mut output = RecordingWriter::default();
    let mut runner = noop_runner();

    run_review_mcp_stdio(Cursor::new(input), &mut output, &mut runner).unwrap();

    let responses: Vec<Value> = String::from_utf8(output.bytes)
        .unwrap()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].get("id"), Some(&json!(7)));
}

#[test]
fn review_mcp_stdio_flushes_once_per_response() {
    let input = json!({"jsonrpc": "2.0", "id": 9, "method": "ping"}).to_string() + "\n";
    let mut output = RecordingWriter::default();
    let mut runner = noop_runner();

    run_review_mcp_stdio(Cursor::new(input), &mut output, &mut runner).unwrap();

    let output_text = String::from_utf8(output.bytes).unwrap();
    let response_line = output_text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .to_owned();
    let response: Value = serde_json::from_str(&response_line).unwrap_or_default();
    assert!(
        response.get("jsonrpc") == Some(&json!("2.0")) && response.get("id") == Some(&json!(9)),
        "flush must contain a valid JSON-RPC response frame"
    );
    assert_eq!(output.flushes, 1);
    assert_eq!(
        output_text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count(),
        1
    );
}

#[derive(Default)]
struct RecordingWriter {
    bytes: Vec<u8>,
    flushes: usize,
}

impl Write for RecordingWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        Ok(())
    }
}
