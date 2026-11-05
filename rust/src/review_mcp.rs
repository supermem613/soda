use serde_json::{json, Map, Value};
use std::io::{self, Read, Write};

pub type ReviewMcpRunner<'a> =
    dyn FnMut(&str, Option<&str>, &Map<String, Value>) -> Result<Value, String> + 'a;

const REVIEW_TOOLS: [(&str, &str); 10] = [
    ("review_list", "List live review sessions."),
    (
        "review_inbox",
        "List review threads, optionally filtered by queue state.",
    ),
    (
        "review_show",
        "Show a live review session or one file projection.",
    ),
    ("review_claim", "Claim a waiting review thread."),
    ("review_reply", "Append an agent reply on a claimed thread."),
    ("review_resolve", "Resolve a claimed review thread."),
    ("review_note", "Create or append a human note thread."),
    (
        "review_navigate",
        "Ask the live UI to jump to a file or line.",
    ),
    (
        "review_release",
        "Release a claimed thread back to the queue.",
    ),
    ("review_abandon", "Abandon a review thread."),
];

pub fn handle_review_mcp_message(request: Value, runner: &mut ReviewMcpRunner<'_>) -> Value {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(Value::as_str);

    match method {
        Some("initialize") => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "sd-review",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        Some("tools/list") => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": review_tools() }
        }),
        Some("tools/call") => call_review_tool(id, request.get("params"), runner),
        Some("ping") => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
        _ => {
            let method = request
                .get("method")
                .filter(|value| !value.is_null())
                .map(js_string)
                .unwrap_or_default();
            error_response(id, -32601, format!("Method not found: {method}"))
        }
    }
}

fn review_tools() -> Vec<Value> {
    let input_schema = json!({
        "type": "object",
        "properties": {
            "session": {
                "type": "string",
                "description": "Review session id."
            },
            "thread": {
                "type": "string",
                "description": "Thread or task id."
            },
            "state": {
                "type": "string",
                "description": "Inbox filter such as waiting or claimed."
            },
            "message": {
                "type": "string",
                "description": "Note, reply, or reason text."
            },
            "file": {
                "type": "string",
                "description": "Anchor or navigate file path."
            },
            "line": {
                "type": "string",
                "description": "1-based line number."
            },
            "hunk": {
                "type": "string",
                "description": "Hunk id."
            },
            "sourceId": {
                "type": "string",
                "description": "Exact native source id from focused review_show."
            },
            "generation": {
                "type": "string",
                "description": "Opaque focused-file generation. Required for canonical hunk notes and navigation."
            },
            "actor": {
                "type": "string",
                "description": "Actor label."
            }
        }
    });

    REVIEW_TOOLS
        .iter()
        .map(|(name, description)| {
            json!({
                "name": name,
                "description": description,
                "inputSchema": input_schema.clone()
            })
        })
        .collect()
}

fn call_review_tool(id: Value, params: Option<&Value>, runner: &mut ReviewMcpRunner<'_>) -> Value {
    let params = params.and_then(Value::as_object);
    let name = params
        .and_then(|params| params.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some(verb) = tool_verb(name) else {
        return error_response(id, -32602, format!("Unknown tool: {name}"));
    };

    let mut args = params
        .and_then(|params| params.get("arguments"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let target = first_string(&args, &["thread", "session", "sessionId"]);
    map_review_tool_args_in_place(&mut args);

    match runner(verb, target.as_deref(), &args) {
        Ok(result) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{
                    "type": "text",
                    "text": serde_json::to_string(&result)
                        .expect("serde_json::Value must serialize")
                }]
            }
        }),
        Err(message) => error_response(id, -32000, message),
    }
}

fn tool_verb(name: &str) -> Option<&'static str> {
    REVIEW_TOOLS
        .iter()
        .find(|(tool_name, _)| *tool_name == name)
        .map(|(tool_name, _)| &tool_name["review_".len()..])
}

fn map_review_tool_args_in_place(args: &mut Map<String, Value>) {
    let should_map_body = args
        .get("body")
        .and_then(Value::as_str)
        .is_some_and(|body| !body.trim().is_empty())
        && !matches!(args.get("message"), Some(Value::String(_)));
    if should_map_body {
        if let Some(body) = args.get("body").and_then(Value::as_str) {
            args.insert("message".to_owned(), Value::String(body.to_owned()));
        }
    }

    if !args.contains_key("ifMatch") {
        if let Some(revision) = args.get("rev") {
            args.insert("ifMatch".to_owned(), Value::String(js_string(revision)));
        }
    }
}

fn first_string(args: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        args.get(*key)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    })
}

fn error_response(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(values) => values
            .iter()
            .map(|value| match value {
                Value::Null => String::new(),
                _ => js_string(value),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

pub fn run_review_mcp_stdio<R: Read, W: Write>(
    mut reader: R,
    mut writer: W,
    runner: &mut ReviewMcpRunner<'_>,
) -> io::Result<()> {
    let mut pending = Vec::new();
    let mut chunk = [0_u8; 8192];

    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        pending.extend_from_slice(&chunk[..read]);
        consume_frames(&mut pending, &mut writer, runner)?;
    }

    consume_frames(&mut pending, &mut writer, runner)
}

fn consume_frames<W: Write>(
    pending: &mut Vec<u8>,
    writer: &mut W,
    runner: &mut ReviewMcpRunner<'_>,
) -> io::Result<()> {
    loop {
        match take_mcp_frame(pending) {
            McpFrame::Incomplete => return Ok(()),
            McpFrame::Skip { consumed } => {
                pending.drain(..consumed);
            }
            McpFrame::Complete { consumed, body } => {
                pending.drain(..consumed);
                let request = match serde_json::from_slice::<Value>(&body) {
                    Ok(request) => request,
                    Err(_) => {
                        write_mcp_response(
                            writer,
                            &error_response(Value::Null, -32700, "Parse error".to_owned()),
                        )?;
                        continue;
                    }
                };
                if request
                    .get("method")
                    .and_then(Value::as_str)
                    .is_some_and(|method| method.starts_with("notifications/"))
                {
                    continue;
                }
                let response = handle_review_mcp_message(request, runner);
                write_mcp_response(writer, &response)?;
            }
        }
    }
}

enum McpFrame {
    Complete { consumed: usize, body: Vec<u8> },
    Skip { consumed: usize },
    Incomplete,
}

fn take_mcp_frame(buffer: &[u8]) -> McpFrame {
    if buffer.is_empty() {
        return McpFrame::Incomplete;
    }

    if buffer[0] == b'{' {
        let Some(newline) = buffer.iter().position(|byte| *byte == b'\n') else {
            return McpFrame::Incomplete;
        };
        return McpFrame::Complete {
            consumed: newline + 1,
            body: buffer[..newline].to_vec(),
        };
    }

    let Some(header_end) = find_bytes(buffer, b"\r\n\r\n") else {
        return McpFrame::Incomplete;
    };
    let body_start = header_end + 4;
    let Some(length) = content_length(&buffer[..header_end]) else {
        return McpFrame::Skip {
            consumed: body_start,
        };
    };
    let Some(body_end) = body_start.checked_add(length) else {
        return McpFrame::Skip {
            consumed: body_start,
        };
    };
    if buffer.len() < body_end {
        return McpFrame::Incomplete;
    }

    McpFrame::Complete {
        consumed: body_end,
        body: buffer[body_start..body_end].to_vec(),
    }
}

fn content_length(headers: &[u8]) -> Option<usize> {
    for line in headers.split(|byte| *byte == b'\n') {
        let Some(colon) = line.iter().position(|byte| *byte == b':') else {
            continue;
        };
        let Ok(name) = std::str::from_utf8(&line[..colon]) else {
            continue;
        };
        let Ok(value) = std::str::from_utf8(&line[colon + 1..]) else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("Content-Length") {
            return value.trim().parse::<usize>().ok();
        }
    }
    None
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn write_mcp_response<W: Write>(writer: &mut W, response: &Value) -> io::Result<()> {
    let mut encoded = serde_json::to_vec(response)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    encoded.push(b'\n');
    writer.write_all(&encoded)?;
    writer.flush()
}
