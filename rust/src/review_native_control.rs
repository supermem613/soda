use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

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
                    Err(error) => {
                        if !stopped.load(Ordering::Acquire) {
                            eprintln!("soda: native review control ingress failed: {error}");
                        }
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
                        let mut value = json!({});
                        for (key, text) in url.query_pairs() {
                            if key == "file" || key == "sourceId" {
                                value[key.as_ref()] = json!(text);
                            }
                        }
                        value
                    } else if request.method() == &Method::Post
                        && matches!(url.path(), "/navigate" | "/note")
                    {
                        serde_json::from_reader(request.as_reader())
                            .map_err(|error| error.to_string())?
                    } else {
                        return Err("native review control operation is unavailable".to_owned());
                    };
                    let string = |name: &str| match payload.get(name) {
                        None | Some(Value::Null) => Ok(None),
                        Some(Value::String(value)) => Ok(Some(value.clone())),
                        Some(_) => Err(format!("native review {name} must be a string")),
                    };
                    let required = |name: &str| {
                        string(name)?
                            .filter(|value| !value.is_empty())
                            .ok_or_else(|| format!("native review request requires {name}"))
                    };
                    let line = match payload.get("line") {
                        None | Some(Value::Null) => None,
                        Some(value) => Some(
                            value
                                .as_u64()
                                .filter(|line| *line != 0)
                                .ok_or("native review line must be a positive integer")?,
                        ),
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
                        _ => unreachable!("operation checked above"),
                    };
                    let response = submit(NativeAgentRequest { target, operation })?;
                    serde_json::from_str(&response).map_err(|error| error.to_string())
                })();
                let (status, body) = match result {
                    Ok(data) => (200, json!({ "ok": true, "data": data })),
                    Err(error) => (409, json!({ "ok": false, "error": error })),
                };
                let response = Response::from_string(body.to_string())
                    .with_status_code(status)
                    .with_header(
                        Header::from_bytes("Content-Type", "application/json")
                            .expect("static header"),
                    )
                    .with_header(
                        Header::from_bytes("Cache-Control", "no-store").expect("static header"),
                    );
                if let Err(error) = request.respond(response) {
                    eprintln!("soda: native review control response delivery failed: {error}");
                }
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
        if self
            .worker
            .take()
            .is_some_and(|worker| worker.join().is_err())
        {
            eprintln!("soda: native review control ingress panicked");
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
    let address = std::net::SocketAddr::new(host, url.port().expect("validated port"));
    let timeout = crate::review_command::REVIEW_NAVIGATION_TIMEOUT;
    let mut stream =
        TcpStream::connect_timeout(&address, timeout).map_err(|error| error.to_string())?;
    let body = payload.map(Value::to_string).unwrap_or_default();
    let target = format!("{}?{}", url.path(), url.query().expect("token"));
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
