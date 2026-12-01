use std::io::{self, Read, Write};
use std::process::ExitCode;

fn read_exact_or_eof(reader: &mut impl Read, len: usize) -> io::Result<Option<Vec<u8>>> {
    let mut buf = vec![0_u8; len];
    let mut offset = 0;
    while offset < len {
        let count = reader.read(&mut buf[offset..])?;
        if count == 0 {
            if offset == 0 {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated owned filter packet",
            ));
        }
        offset += count;
    }
    Ok(Some(buf))
}

fn read_list(reader: &mut impl Read) -> io::Result<Option<Vec<Vec<u8>>>> {
    let mut packets = Vec::new();
    loop {
        let Some(header) = read_exact_or_eof(reader, 4)? else {
            return Ok(None);
        };
        let header_str = std::str::from_utf8(&header)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid packet header"))?;
        let length = usize::from_str_radix(header_str, 16)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid packet length"))?;
        if length == 0 {
            return Ok(Some(packets));
        }
        if length < 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid owned filter packet",
            ));
        }
        let payload = read_exact_or_eof(reader, length - 4)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated owned filter packet",
            )
        })?;
        packets.push(payload);
    }
}

fn send_packet(writer: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    let header = format!("{:04x}", bytes.len() + 4);
    writer.write_all(header.as_bytes())?;
    writer.write_all(bytes)
}

fn send_payload(writer: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    // Git pkt-line max length is 65520 bytes including the 4-byte length prefix.
    const MAX_PKT_DATA: usize = 65516;
    if bytes.is_empty() {
        return send_packet(writer, b"");
    }
    for chunk in bytes.chunks(MAX_PKT_DATA) {
        send_packet(writer, chunk)?;
    }
    Ok(())
}

fn flush_pkt(writer: &mut impl Write) -> io::Result<()> {
    writer.write_all(b"0000")?;
    writer.flush()
}

fn run_process() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    let greeting = read_list(&mut reader)?.unwrap_or_default().concat();
    if greeting != b"git-filter-client\nversion=2\n" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid owned filter greeting",
        ));
    }
    send_packet(&mut writer, b"git-filter-server\n")?;
    send_packet(&mut writer, b"version=2\n")?;
    flush_pkt(&mut writer)?;

    let _ = read_list(&mut reader)?;
    send_packet(&mut writer, b"capability=clean\n")?;
    send_packet(&mut writer, b"capability=smudge\n")?;
    flush_pkt(&mut writer)?;

    while let Some(headers) = read_list(&mut reader)? {
        let smudge = headers.iter().any(|packet| packet == b"command=smudge\n");
        let input = read_list(&mut reader)?.unwrap_or_default().concat();
        send_packet(&mut writer, b"status=success\n")?;
        flush_pkt(&mut writer)?;
        if smudge {
            let mut output = Vec::with_capacity(5 + input.len());
            output.extend_from_slice(b"WORK:");
            output.extend_from_slice(&input);
            send_payload(&mut writer, &output)?;
        } else {
            send_payload(&mut writer, &input[input.len().min(5)..])?;
        }
        flush_pkt(&mut writer)?;
        flush_pkt(&mut writer)?;
    }
    Ok(())
}

fn drain_stdin() {
    // Drain stdin to EOF before exiting with a failure status so fast native
    // exits do not race the parent's stdin pipe writer into a BrokenPipe error.
    let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let operation = args.get(1).map(String::as_str).unwrap_or("");
    match operation {
        "fail" => {
            drain_stdin();
            let _ = io::stderr().write_all(b"owned required filter failed");
            ExitCode::from(23)
        }
        "fail-trace" => {
            drain_stdin();
            if let Some(trace_path) = args.get(2) {
                if let Err(error) = std::fs::write(trace_path, b"required clean invoked\n") {
                    let _ = writeln!(io::stderr(), "failed to write trace: {error}");
                    return ExitCode::FAILURE;
                }
            }
            let _ = io::stderr().write_all(b"owned required filter failed");
            ExitCode::from(23)
        }
        "pass" => {
            let stdin = io::stdin();
            let stdout = io::stdout();
            if let Err(error) = io::copy(&mut stdin.lock(), &mut stdout.lock()) {
                let _ = writeln!(io::stderr(), "{error}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        "smudge-refuse" => {
            drain_stdin();
            let _ = io::stderr().write_all(b"owned smudge refusal");
            ExitCode::from(1)
        }
        "clean" | "smudge" => {
            let mut bytes = Vec::new();
            if let Err(error) = io::stdin().read_to_end(&mut bytes) {
                let _ = writeln!(io::stderr(), "{error}");
                return ExitCode::FAILURE;
            }
            let stdout = io::stdout();
            let mut out = stdout.lock();
            let result = if operation == "smudge" {
                out.write_all(b"WORK:")
                    .and_then(|()| out.write_all(&bytes))
            } else {
                out.write_all(&bytes[bytes.len().min(5)..])
            };
            if let Err(error) = result {
                let _ = writeln!(io::stderr(), "{error}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        "process" => match run_process() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                let _ = writeln!(io::stderr(), "{error}");
                ExitCode::FAILURE
            }
        },
        "process-trace" => {
            if let Some(trace_path) = args.get(2) {
                match std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(trace_path)
                {
                    Ok(mut file) => {
                        if let Err(error) = writeln!(file, "spawn") {
                            let _ = writeln!(io::stderr(), "failed to write process trace: {error}");
                            return ExitCode::FAILURE;
                        }
                    }
                    Err(error) => {
                        let _ = writeln!(io::stderr(), "failed to open process trace: {error}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            match run_process() {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    let _ = writeln!(io::stderr(), "{error}");
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            let _ = writeln!(io::stderr(), "unknown owned filter operation: {other}");
            ExitCode::FAILURE
        }
    }
}
