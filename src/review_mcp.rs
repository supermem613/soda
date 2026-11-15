use std::collections::BTreeMap;
use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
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

#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum McpJsonValue {
    Null(()),
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<McpJsonValue>),
    Object(BTreeMap<String, McpJsonValue>),
}

impl McpJsonValue {
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    fn as_object(&self) -> Option<&BTreeMap<String, McpJsonValue>> {
        match self {
            Self::Object(value) => Some(value),
            _ => None,
        }
    }

    fn into_value(self) -> Value {
        match self {
            Self::Null(()) => Value::Null,
            Self::Bool(value) => Value::Bool(value),
            Self::Number(value) => Value::Number(value),
            Self::String(value) => Value::String(value),
            Self::Array(values) => Value::Array(values.into_iter().map(Self::into_value).collect()),
            Self::Object(values) => Value::Object(
                values
                    .into_iter()
                    .map(|(key, value)| (key, value.into_value()))
                    .collect(),
            ),
        }
    }
}

#[derive(Deserialize)]
struct McpRequestObject {
    id: Option<McpJsonValue>,
    method: Option<McpJsonValue>,
    params: Option<McpJsonValue>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum McpRequest {
    Object(McpRequestObject),
    Other(McpJsonValue),
}

pub fn handle_review_mcp_message(
    request: impl Serialize,
    runner: &mut ReviewMcpRunner<'_>,
) -> Value {
    let request = match serde_json::to_vec(&request)
        .and_then(|bytes| serde_json::from_slice::<McpRequest>(&bytes))
    {
        Ok(request) => request,
        Err(_) => return error_response(McpJsonValue::Null(()), -32700, "Parse error".to_owned()),
    };
    handle_typed_review_mcp_message(request, runner)
}

fn handle_typed_review_mcp_message(request: McpRequest, runner: &mut ReviewMcpRunner<'_>) -> Value {
    let (id, method, params) = match request {
        McpRequest::Object(request) => (
            request.id.unwrap_or(McpJsonValue::Null(())),
            request.method,
            request.params,
        ),
        McpRequest::Other(_value) => (McpJsonValue::Null(()), None, None),
    };
    let raw_method = method;
    let method = raw_method.as_ref().and_then(McpJsonValue::as_str);

    match method {
        Some("initialize") => json!({
            "jsonrpc": "2.0",
            "id": id.into_value(),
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
            "id": id.into_value(),
            "result": { "tools": review_tools() }
        }),
        Some("tools/call") => call_review_tool(id, params.as_ref(), runner),
        Some("ping") => json!({
            "jsonrpc": "2.0",
            "id": id.into_value(),
            "result": {}
        }),
        _ => {
            let method = raw_method
                .as_ref()
                .filter(|value| !matches!(value, McpJsonValue::Null(())))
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

fn call_review_tool(
    id: McpJsonValue,
    params: Option<&McpJsonValue>,
    runner: &mut ReviewMcpRunner<'_>,
) -> Value {
    let params = params.and_then(McpJsonValue::as_object);
    let name = params
        .and_then(|params| params.get("name"))
        .and_then(McpJsonValue::as_str)
        .unwrap_or_default();
    let Some(verb) = tool_verb(name) else {
        return error_response(id, -32602, format!("Unknown tool: {name}"));
    };

    let mut args = params
        .and_then(|params| params.get("arguments"))
        .and_then(McpJsonValue::as_object)
        .cloned()
        .unwrap_or_default();
    let target = first_string(&args, &["thread", "session", "sessionId"]);
    map_review_tool_args_in_place(&mut args);
    let args = args
        .into_iter()
        .map(|(key, value)| (key, value.into_value()))
        .collect::<Map<String, Value>>();

    match runner(verb, target.as_deref(), &args) {
        Ok(result) => json!({
            "jsonrpc": "2.0",
            "id": id.into_value(),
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

fn map_review_tool_args_in_place(args: &mut BTreeMap<String, McpJsonValue>) {
    let should_map_body = args
        .get("body")
        .and_then(McpJsonValue::as_str)
        .is_some_and(|body| !body.trim().is_empty())
        && !matches!(args.get("message"), Some(McpJsonValue::String(_)));
    if should_map_body {
        if let Some(body) = args.get("body").and_then(McpJsonValue::as_str) {
            args.insert("message".to_owned(), McpJsonValue::String(body.to_owned()));
        }
    }

    if !args.contains_key("ifMatch") {
        if let Some(revision) = args.get("rev") {
            args.insert(
                "ifMatch".to_owned(),
                McpJsonValue::String(js_string(revision)),
            );
        }
    }
}

fn first_string(args: &BTreeMap<String, McpJsonValue>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        args.get(*key)
            .and_then(McpJsonValue::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    })
}

fn error_response(id: McpJsonValue, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id.into_value(),
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn js_string(value: &McpJsonValue) -> String {
    match value {
        McpJsonValue::Null(()) => "null".to_owned(),
        McpJsonValue::Bool(value) => value.to_string(),
        McpJsonValue::Number(value) => value.to_string(),
        McpJsonValue::String(value) => value.clone(),
        McpJsonValue::Array(values) => values
            .iter()
            .map(|value| match value {
                McpJsonValue::Null(()) => String::new(),
                _ => js_string(value),
            })
            .collect::<Vec<_>>()
            .join(","),
        McpJsonValue::Object(_) => "[object Object]".to_owned(),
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
                let request = match serde_json::from_slice::<McpRequest>(&body) {
                    Ok(request) => request,
                    Err(_) => {
                        write_mcp_response(
                            writer,
                            &error_response(
                                McpJsonValue::Null(()),
                                -32700,
                                "Parse error".to_owned(),
                            ),
                        )?;
                        continue;
                    }
                };
                if matches!(&request, McpRequest::Object(request)
                    if request.method.as_ref().and_then(McpJsonValue::as_str)
                    .is_some_and(|method| method.starts_with("notifications/"))
                ) {
                    continue;
                }
                let response = handle_typed_review_mcp_message(request, runner);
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
