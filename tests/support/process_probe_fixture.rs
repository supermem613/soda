use std::collections::BTreeMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_DATA_LEN: usize = 65_516;

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn canonical_path_string(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        let text = canonical.to_string_lossy();
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}");
        }
        if let Some(local) = text.strip_prefix(r"\\?\") {
            return local.to_owned();
        }
    }
    canonical.to_string_lossy().into_owned()
}

fn park_forever() -> ! {
    loop {
        std::thread::park();
    }
}

fn run_owned(args: &[String]) {
    let mode = args.first().map(String::as_str).unwrap_or("echo");
    match mode {
        "challenge" => {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let challenge = format!("challenge-{}-{nanos}\n", process::id());
            let mut stdout = io::stdout().lock();
            stdout
                .write_all(challenge.as_bytes())
                .expect("write owned challenge");
            stdout.flush().expect("flush owned challenge");
            let mut input = Vec::new();
            io::stdin()
                .lock()
                .read_to_end(&mut input)
                .expect("read owned challenge stdin");
            if let Some(rest) = input.strip_prefix(challenge.as_bytes()) {
                stdout.write_all(rest).expect("write owned challenge reply");
                stdout.flush().expect("flush owned challenge reply");
            } else {
                let _ = io::stderr().write_all(b"owned probe challenge mismatch\n");
                process::exit(23);
            }
        }
        "hold" => {
            park_forever();
        }
        "reject" => {
            let _ = io::stderr().write_all(b"owned probe rejected input\n");
            let _ = io::stderr().flush();
            process::exit(23);
        }
        "context" => {
            let cwd = canonical_path_string(&env::current_dir().expect("probe cwd"));
            let value = std::env::var("SODA_PROCESS_PROBE").unwrap_or_default();
            let removed =
                std::env::var("SODA_PROCESS_REMOVE").unwrap_or_else(|_| "cleared".to_owned());
            let payload = format!(
                "{{\"cwd\":{},\"value\":{},\"removedValue\":{}}}",
                json_escape(&cwd),
                json_escape(&value),
                json_escape(&removed),
            );
            let mut stderr = io::stderr().lock();
            stderr
                .write_all(payload.as_bytes())
                .expect("write context json");
            stderr.flush().expect("flush context json");
            io::copy(&mut io::stdin().lock(), &mut io::stdout().lock())
                .expect("copy context stdin to stdout");
        }
        _ => {
            io::copy(&mut io::stdin().lock(), &mut io::stdout().lock())
                .expect("copy echo stdin to stdout");
        }
    }
}

fn run_sidequest(args: &[String]) {
    let mode = args.first().map(String::as_str).unwrap_or("");
    match mode {
        "success" => {
            let _ = io::stdout().write_all(b"probe stdout\n");
            let _ = io::stderr().write_all(b"probe stderr\n");
        }
        "nonzero" => {
            let _ = io::stderr().write_all(b"probe nonzero\n");
            process::exit(23);
        }
        "hold" => {
            park_forever();
        }
        "descendant-child" => {
            let port: u16 = args
                .get(1)
                .and_then(|value| value.parse().ok())
                .expect("descendant-child port");
            let mut stream =
                TcpStream::connect(("127.0.0.1", port)).expect("connect descendant ready socket");
            let _ = writeln!(stream, "{}", process::id());
            let _ = stream.flush();
            drop(stream);
            park_forever();
        }
        "descendant" => {
            let listener =
                TcpListener::bind(("127.0.0.1", 0)).expect("bind descendant ready listener");
            let port = listener.local_addr().expect("listener addr").port();
            let exe = env::current_exe().expect("current exe");
            let mut child = Command::new(exe)
                .args(["sidequest", "descendant-child", &port.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .expect("spawn descendant-child");
            let (mut stream, _) = listener.accept().expect("accept descendant ready");
            let mut buf = String::new();
            let _ = stream.read_to_string(&mut buf);
            let _ = io::stdout().write_all(b"descendant ready\n");
            let _ = io::stdout().flush();
            // Intentionally detach child so it keeps inherited stdout/stderr pipes open
            // after this parent exits, exercising owned-process tree reaping.
            let _ = &mut child;
            process::exit(0);
        }
        other => {
            let _ = writeln!(io::stderr(), "unknown probe mode: {other}");
            process::exit(64);
        }
    }
}

fn read_exact_or_eof(reader: &mut impl Read, len: usize, allow_eof: bool) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; len];
    let mut offset = 0;
    while offset < len {
        match reader.read(&mut buf[offset..]) {
            Ok(0) => {
                if allow_eof && offset == 0 {
                    return None;
                }
                panic!("truncated filter protocol input");
            }
            Ok(n) => offset += n,
            Err(error) => panic!("filter protocol read failed: {error}"),
        }
    }
    Some(buf)
}

fn read_pkt_list(reader: &mut impl Read) -> Option<Vec<Vec<u8>>> {
    let mut packets = Vec::new();
    loop {
        let header = read_exact_or_eof(reader, 4, true)?;
        let header_str = std::str::from_utf8(&header).expect("ascii pkt header");
        let length = usize::from_str_radix(header_str, 16).expect("hex pkt length");
        if length == 0 {
            return Some(packets);
        }
        assert!(length >= 4, "unexpected packet terminator");
        let data = read_exact_or_eof(reader, length - 4, false).expect("packet payload");
        packets.push(data);
    }
}

fn write_pkt(writer: &mut impl Write, bytes: &[u8]) {
    let header = format!("{:04x}", bytes.len() + 4);
    writer.write_all(header.as_bytes()).expect("write pkt hdr");
    writer.write_all(bytes).expect("write pkt payload");
}

fn write_pkt_list(writer: &mut impl Write, lines: &[&[u8]]) {
    for line in lines {
        write_pkt(writer, line);
    }
    writer.write_all(b"0000").expect("write pkt flush");
    writer.flush().expect("flush pkt list");
}

fn write_pkt_content(writer: &mut impl Write, bytes: &[u8]) {
    for chunk in bytes.chunks(MAX_DATA_LEN) {
        write_pkt(writer, chunk);
    }
    writer.write_all(b"0000").expect("write content flush");
    writer.flush().expect("flush content");
}

fn append_line(path: &Path, line: &str) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("open receipt file");
    writeln!(file, "{line}").expect("append receipt line");
}

fn run_filter_contract(args: &[String]) {
    let mut receipt_path: Option<PathBuf> = None;
    let mut positional = Vec::new();
    for arg in args {
        if let Some(path) = arg.strip_prefix("--receipt=") {
            receipt_path = Some(PathBuf::from(path));
        } else {
            positional.push(arg.as_str());
        }
    }
    let receipt = receipt_path.expect("missing owned filter-contract receipt path");
    assert_eq!(
        positional.first().copied(),
        Some("process"),
        "expected process operation"
    );
    let _mode = positional.get(1).copied().unwrap_or("success");

    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();

    let _greeting = read_pkt_list(&mut stdin).expect("missing client greeting");
    write_pkt_list(&mut stdout, &[b"git-filter-server\n", b"version=2\n"]);
    let _caps = read_pkt_list(&mut stdin).expect("missing client capabilities");
    write_pkt_list(&mut stdout, &[b"capability=clean\n", b"capability=smudge\n"]);

    while let Some(headers) = read_pkt_list(&mut stdin) {
        let mut command = String::new();
        let mut pathname = String::new();
        for line in headers {
            let text = String::from_utf8(line).expect("utf8 header");
            if let Some(rest) = text.strip_prefix("command=") {
                command = rest.trim_end_matches('\n').to_owned();
            } else if let Some(rest) = text.strip_prefix("pathname=") {
                pathname = rest.trim_end_matches('\n').to_owned();
            }
        }
        let content_packets = read_pkt_list(&mut stdin).expect("missing request content list");
        let input_packet_count = content_packets.len();
        let input: Vec<u8> = content_packets.into_iter().flatten().collect();
        let output: Vec<u8> = match command.as_str() {
            "smudge" => {
                let mut out = Vec::with_capacity(5 + input.len());
                out.extend_from_slice(b"WORK:");
                out.extend_from_slice(&input);
                out
            }
            "clean" => input.get(5..).unwrap_or(&[]).to_vec(),
            other => panic!("unknown filter direction {other}"),
        };
        let output_packet_count = output.len().div_ceil(MAX_DATA_LEN);
        append_line(
            &receipt,
            &format!(
                "{{\"kind\":\"process-request\",\"direction\":{},\"pathname\":{},\"inputPacketCount\":{input_packet_count},\"outputPacketCount\":{output_packet_count},\"status\":\"success\"}}",
                json_escape(&command),
                json_escape(&pathname),
            ),
        );
        write_pkt_list(&mut stdout, &[b"status=success\n"]);
        write_pkt_content(&mut stdout, &output);
        write_pkt_list(&mut stdout, &[]);
    }
    append_line(
        &receipt,
        "{\"kind\":\"process-exit\",\"stdinEof\":true,\"exited\":true}",
    );
}

fn run_checkout_sdk(args: &[String]) {
    let root = args.first().expect("checkout-sdk root");
    let mode = args.get(1).map(String::as_str).expect("checkout-sdk mode");
    let owned_root = canonical_path_string(Path::new(root));
    let cwd = canonical_path_string(&env::current_dir().expect("checkout-sdk cwd"));
    assert_eq!(cwd, owned_root, "owned checkout probe escaped fixture: {cwd}");

    match mode {
        "watch-grandchild" => {
            let port: u16 = args
                .get(2)
                .and_then(|value| value.parse().ok())
                .expect("watch-grandchild port");
            let mut stream =
                TcpStream::connect(("127.0.0.1", port)).expect("connect grandchild socket");
            let _ = writeln!(stream, "{}", process::id());
            let _ = stream.flush();
            drop(stream);
            park_forever();
        }
        "badhello-descendant" => {
            let listener =
                TcpListener::bind(("127.0.0.1", 0)).expect("bind badhello ready listener");
            let port = listener.local_addr().expect("listener addr").port();
            let exe = env::current_exe().expect("current exe");
            let mut child = Command::new(exe)
                .args([
                    "checkout-sdk",
                    root,
                    "watch-grandchild",
                    &port.to_string(),
                ])
                .current_dir(root)
                .stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .expect("spawn watch-grandchild");
            let (mut stream, _) = listener.accept().expect("accept grandchild ready");
            let mut pid_text = String::new();
            let _ = stream.read_to_string(&mut pid_text);
            let child_pid: u32 = pid_text.trim().parse().expect("grandchild pid");
            let mut stderr = io::stderr().lock();
            writeln!(stderr, "{{\"descendantReady\":{child_pid}}}").expect("write ready pid");
            stderr.flush().expect("flush ready pid");

            let mut stdout = io::stdout().lock();
            write_pkt_list(&mut stdout, &[b"git-filter-wrong\n", b"version=2\n"]);
            let mut discard = Vec::new();
            let _ = io::stdin().lock().read_to_end(&mut discard);
            let _ = &mut child;
        }
        other => panic!("unknown checkout-sdk mode: {other}"),
    }
}

fn parse_flat_json_object(text: &str) -> BTreeMap<String, String> {
    // Minimal parser for the flat {"exitCode":N,"stdout":"...","stderr":"..."} fixture config.
    let mut map = BTreeMap::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    let skip_ws = |idx: &mut usize| {
        while *idx < bytes.len() && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
    };
    let parse_str = |idx: &mut usize| -> String {
        assert_eq!(bytes[*idx], b'"');
        *idx += 1;
        let mut out = String::new();
        while *idx < bytes.len() {
            let b = bytes[*idx];
            *idx += 1;
            if b == b'"' {
                return out;
            }
            if b == b'\\' {
                let esc = bytes[*idx];
                *idx += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0c}'),
                    b'u' => {
                        let hex = std::str::from_utf8(&bytes[*idx..*idx + 4]).expect("u escape");
                        *idx += 4;
                        let code = u32::from_str_radix(hex, 16).expect("hex u escape");
                        out.push(char::from_u32(code).expect("unicode scalar"));
                    }
                    other => out.push(other as char),
                }
            } else {
                // Collect contiguous UTF-8 bytes directly.
                let start = *idx - 1;
                while *idx < bytes.len() && bytes[*idx] != b'"' && bytes[*idx] != b'\\' {
                    *idx += 1;
                }
                out.push_str(std::str::from_utf8(&bytes[start..*idx]).expect("utf8 json string"));
            }
        }
        panic!("unterminated json string");
    };

    skip_ws(&mut i);
    assert_eq!(bytes[i], b'{');
    i += 1;
    loop {
        skip_ws(&mut i);
        if bytes[i] == b'}' {
            break;
        }
        let key = parse_str(&mut i);
        skip_ws(&mut i);
        assert_eq!(bytes[i], b':');
        i += 1;
        skip_ws(&mut i);
        let value = if bytes[i] == b'"' {
            parse_str(&mut i)
        } else {
            let start = i;
            while i < bytes.len()
                && !matches!(bytes[i], b',' | b'}' | b' ' | b'\n' | b'\r' | b'\t')
            {
                i += 1;
            }
            std::str::from_utf8(&bytes[start..i])
                .expect("json scalar")
                .to_owned()
        };
        map.insert(key, value);
        skip_ws(&mut i);
        if bytes[i] == b',' {
            i += 1;
        }
    }
    map
}

fn run_fake_pm(args: &[String]) {
    let mut manager = String::new();
    let mut log_path = PathBuf::new();
    let mut config_path = PathBuf::new();
    let mut forwarded: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                forwarded = args[i + 1..].to_vec();
                break;
            }
            "--manager" => {
                i += 1;
                manager = args.get(i).cloned().unwrap_or_default();
            }
            "--log" => {
                i += 1;
                log_path = PathBuf::from(args.get(i).cloned().unwrap_or_default());
            }
            "--config" => {
                i += 1;
                config_path = PathBuf::from(args.get(i).cloned().unwrap_or_default());
            }
            _ => {}
        }
        i += 1;
    }

    let cfg_text = fs::read_to_string(&config_path).expect("read fake-pm config");
    let cfg = parse_flat_json_object(&cfg_text);
    let exit_code: i32 = cfg
        .get("exitCode")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let stdout_text = cfg.get("stdout").cloned().unwrap_or_default();
    let stderr_text = cfg.get("stderr").cloned().unwrap_or_default();
    let cwd = env::current_dir()
        .expect("fake-pm cwd")
        .to_string_lossy()
        .into_owned();
    let argv_json = forwarded
        .iter()
        .map(|arg| json_escape(arg))
        .collect::<Vec<_>>()
        .join(",");
    let record = format!(
        "{{\"manager\":{},\"argv\":[{argv_json}],\"cwd\":{},\"exitCode\":{exit_code},\"stdout\":{},\"stderr\":{}}}",
        json_escape(&manager),
        json_escape(&cwd),
        json_escape(&stdout_text),
        json_escape(&stderr_text),
    );
    append_line(&log_path, &record);
    if !stdout_text.is_empty() {
        let _ = io::stdout().write_all(stdout_text.as_bytes());
    }
    if !stderr_text.is_empty() {
        let _ = io::stderr().write_all(stderr_text.as_bytes());
    }
    process::exit(exit_code);
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("owned") => run_owned(&args[1..]),
        Some("sidequest") => run_sidequest(&args[1..]),
        Some("filter-contract") => run_filter_contract(&args[1..]),
        Some("checkout-sdk") => run_checkout_sdk(&args[1..]),
        Some("fake-pm") => run_fake_pm(&args[1..]),
        other => {
            let _ = writeln!(io::stderr(), "unknown process_probe_fixture mode: {other:?}");
            process::exit(64);
        }
    }
}
