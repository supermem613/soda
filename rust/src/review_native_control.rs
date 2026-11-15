use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use serde::Deserialize;
use serde_json::{json, Value};
use soda_ui_contract::{NativeAgentOperation, NativeAgentRequest, NativeAgentTarget};
use tiny_http::{Header, Method, Response, Server};
use url::Url;
use uuid::Uuid;

pub struct NativeReviewControl {
    server: Arc<Server>,
    worker: Option<JoinHandle<()>>,
    pub url: String,
    closing: Arc<AtomicBool>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NativeStringField {
    String(String),
    Other(serde::de::IgnoredAny),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NativeLineField {
    Unsigned(u64),
    Other(serde::de::IgnoredAny),
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeControlPayload {
    file: Option<NativeStringField>,
    source_id: Option<NativeStringField>,
    generation: Option<NativeStringField>,
    line: Option<NativeLineField>,
    hunk_id: Option<NativeStringField>,
    body: Option<NativeStringField>,
    thread: Option<NativeStringField>,
    actor: Option<NativeStringField>,
    command_id: Option<NativeStringField>,
}

fn optional_string(
    value: Option<&NativeStringField>,
    name: &str,
) -> Result<Option<String>, String> {
    match value {
        None => Ok(None),
        Some(NativeStringField::String(value)) => Ok(Some(value.clone())),
        Some(NativeStringField::Other(_)) => Err(format!("native review {name} must be a string")),
    }
}

impl NativeReviewControl {
    pub fn start(
        submit: impl Fn(NativeAgentRequest) -> Result<String, String> + Send + 'static,
    ) -> Result<Self, String> {
        let server = Arc::new(Server::http("127.0.0.1:0").map_err(|error| error.to_string())?);
        let token = Uuid::new_v4().to_string();
        let url = format!("http://{}/?token={token}", server.server_addr());
        let ingress = server.clone();
        let closing = Arc::new(AtomicBool::new(false));
        let stopped = closing.clone();
        let worker = thread::Builder::new()
            .name("soda-native-control-ingress".to_owned())
            .spawn(move || loop {
                let mut request = match ingress.recv() {
                    Ok(request) => request,
                    Err(_error) => {
                        stopped.store(true, Ordering::Release);
                        break;
                    }
                };
                let result = (|| -> Result<Value, String> {
                    let url = Url::parse(&format!("http://127.0.0.1{}", request.url()))
                        .map_err(|error| error.to_string())?;
                    if !url
                        .query_pairs()
                        .any(|(name, value)| name == "token" && value == token)
                    {
                        return Err("native review control authentication failed".to_owned());
                    }
                    if request.method() == &Method::Get && url.path() == "/healthz" {
                        return Ok(json!({ "controlIngressReady": true }));
                    }
                    let payload = if request.method() == &Method::Get && url.path() == "/file" {
                        if !url
                            .query_pairs()
                            .any(|(name, value)| name == "projection" && value == "hunks")
                        {
                            return Err("native file request requires projection=hunks".to_owned());
                        }
                        let mut payload = NativeControlPayload::default();
                        for (key, text) in url.query_pairs() {
                            match key.as_ref() {
                                "file" => {
                                    payload.file =
                                        Some(NativeStringField::String(text.into_owned()));
                                }
                                "sourceId" => {
                                    payload.source_id =
                                        Some(NativeStringField::String(text.into_owned()));
                                }
                                _ => {}
                            }
                        }
                        payload
                    } else if request.method() == &Method::Post
                        && matches!(url.path(), "/navigate" | "/note")
                    {
                        serde_json::from_reader::<_, NativeControlPayload>(request.as_reader())
                            .map_err(|error| error.to_string())?
                    } else {
                        return Err("native review control operation is unavailable".to_owned());
                    };
                    let string = |name: &str| match name {
                        "file" => optional_string(payload.file.as_ref(), name),
                        "sourceId" => optional_string(payload.source_id.as_ref(), name),
                        "generation" => optional_string(payload.generation.as_ref(), name),
                        "hunkId" => optional_string(payload.hunk_id.as_ref(), name),
                        "body" => optional_string(payload.body.as_ref(), name),
                        "thread" => optional_string(payload.thread.as_ref(), name),
                        "actor" => optional_string(payload.actor.as_ref(), name),
                        "commandId" => optional_string(payload.command_id.as_ref(), name),
                        _ => Ok(None),
                    };
                    let required = |name: &str| {
                        string(name)?
                            .filter(|value| !value.is_empty())
                            .ok_or_else(|| format!("native review request requires {name}"))
                    };
                    let line = match payload.line.as_ref() {
                        None => None,
                        Some(NativeLineField::Unsigned(line)) if *line != 0 => Some(*line),
                        Some(_) => {
                            return Err("native review line must be a positive integer".to_owned())
                        }
                    };
                    let target = NativeAgentTarget {
                        file: required("file")?,
                        source_id: string("sourceId")?,
                        generation: string("generation")?,
                        line,
                        hunk_id: string("hunkId")?,
                    };
                    let operation = match url.path() {
                        "/file" => NativeAgentOperation::Show,
                        "/note" => NativeAgentOperation::Note {
                            body: required("body")?,
                            thread: string("thread")?,
                            actor: string("actor")?,
                        },
                        "/navigate" => NativeAgentOperation::Navigate {
                            command_id: required("commandId")?,
                            actor: string("actor")?.unwrap_or_else(|| "agent".to_owned()),
                        },
                        _ => {
                            return Err("native review control operation is unavailable".to_owned())
                        }
                    };
                    let response = submit(NativeAgentRequest { target, operation })?;
                    serde_json::from_str(&response).map_err(|error| error.to_string())
                })();
                let (status, body) = match result {
                    Ok(data) => (200, json!({ "ok": true, "data": data })),
                    Err(error) => (409, json!({ "ok": false, "error": error })),
                };
                let Ok(content_type) = Header::from_bytes("Content-Type", "application/json")
                else {
                    stopped.store(true, Ordering::Release);
                    break;
                };
                let Ok(cache_control) = Header::from_bytes("Cache-Control", "no-store") else {
                    stopped.store(true, Ordering::Release);
                    break;
                };
                let response = Response::from_string(body.to_string())
                    .with_status_code(status)
                    .with_header(content_type)
                    .with_header(cache_control);
                let _ = request.respond(response);
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            server,
            worker: Some(worker),
            url,
            closing,
        })
    }
}

impl Drop for NativeReviewControl {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        self.server.unblock();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) fn request(url: &str, path: &str, payload: Option<&Value>) -> Result<Value, String> {
    let mut url = Url::parse(url).map_err(|error| error.to_string())?;
    let host: IpAddr = url
        .host_str()
        .ok_or("native control URL has no host")?
        .parse()
        .map_err(|_| "native control requires a literal loopback address")?;
    if url.scheme() != "http"
        || !host.is_loopback()
        || url.port().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || !url
            .query_pairs()
            .any(|(key, value)| key == "token" && !value.is_empty())
    {
        return Err("invalid native review control endpoint".to_owned());
    }
    let (path, query) = path
        .split_once('?')
        .map_or((path, None), |(path, query)| (path, Some(query)));
    url.set_path(path);
    if let Some(query) = query {
        let existing = url.query().unwrap_or_default().to_owned();
        url.set_query(Some(&format!("{existing}&{query}")));
    }
    let port = url
        .port()
        .ok_or_else(|| "native control URL has no port".to_owned())?;
    let token_query = url
        .query()
        .ok_or_else(|| "native control URL has no token".to_owned())?;
    let address = std::net::SocketAddr::new(host, port);
    let timeout = crate::review_command::REVIEW_NAVIGATION_TIMEOUT;
    let mut stream =
        TcpStream::connect_timeout(&address, timeout).map_err(|error| error.to_string())?;
    let body = payload.map(Value::to_string).unwrap_or_default();
    let target = format!("{}?{token_query}", url.path());
    let method = if payload.is_some() { "POST" } else { "GET" };
    let delivery_error = |error: String| {
        let advice = if path == "/note" {
            " The note's outcome is unknown. Check the journal before retrying."
        } else {
            ""
        };
        format!("native review response unavailable: {error}.{advice}")
    };
    write!(stream, "{method} {target} HTTP/1.0\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
        .map_err(|error| delivery_error(error.to_string()))?;
    let mut bytes = Vec::new();
    stream
        .read_to_end(&mut bytes)
        .map_err(|error| delivery_error(error.to_string()))?;
    let split = bytes
        .windows(b"\r\n\r\n".len())
        .position(|part| part == b"\r\n\r\n")
        .ok_or_else(|| delivery_error("invalid native control response".to_owned()))?;
    let envelope: Value = serde_json::from_slice(&bytes[split + b"\r\n\r\n".len()..])
        .map_err(|error| delivery_error(error.to_string()))?;
    if envelope["ok"] != true {
        return Err(envelope["error"]
            .as_str()
            .unwrap_or("native control request failed")
            .to_owned());
    }
    envelope
        .get("data")
        .cloned()
        .ok_or_else(|| delivery_error("missing native response data".to_owned()))
}
