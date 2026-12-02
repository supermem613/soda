use super::*;
use std::path::PathBuf;

fn process_probe() -> &'static Path {
    soda_test_support::process_probe_binary()
}

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn owned_prepared_input_preserves_binary_payload() -> Result<(), Box<dyn std::error::Error>> {
    let expected = [0x00, 0xff, 0x80, 0x0a, 0x41, 0x00];
    let result = crate::owned_process::run_prepared(
        owned_prepared_command("echo")?,
        Some(expected.to_vec()),
        DEFAULT_TIMEOUT,
    );
    assert_eq!(result.status, 0, "binary probe exited successfully");
    assert_eq!(result.stdout, expected, "binary payload assertion");
    Ok(())
}

#[test]
fn owned_interactive_responds_to_runtime_challenge() -> Result<(), Box<dyn std::error::Error>> {
    let expected = vec![0, 255, 128, 10, 65, 0];
    let input = expected.clone();
    let result = run_interactive(
        owned_prepared_command("challenge")?,
        DEFAULT_TIMEOUT,
        move |process_io| {
            use std::io::BufRead;
            let mut challenge = String::new();
            {
                let mut reader = io::BufReader::new(&mut *process_io);
                if reader
                    .read_line(&mut challenge)
                    .map_err(|error| error.to_string())?
                    == 0
                {
                    return Err("owned challenge was not received".to_owned());
                }
            }
            process_io
                .write_all(challenge.as_bytes())
                .map_err(|error| error.to_string())?;
            process_io
                .write_all(&input)
                .map_err(|error| error.to_string())?;
            process_io
                .close_input()
                .map_err(|error| error.to_string())?;
            let mut bytes = Vec::new();
            process_io
                .read_to_end(&mut bytes)
                .map_err(|error| error.to_string())?;
            Ok(bytes)
        },
    );
    assert_eq!(result.stdout, expected);
    assert_eq!(
        result.status,
        0,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

fn multi_packet_input() -> Vec<u8> {
    /* WHY: gix-packetline 0.24.0 defines a 65,516-byte protocol payload maximum, so this
    workload crosses two packet boundaries rather than setting an application cap. */
    (0..65_516_usize * 2 + 1)
        .map(|index| index.to_le_bytes()[0])
        .collect()
}

#[test]
fn owned_prepared_stream_preserves_large_input_and_context(
) -> Result<(), Box<dyn std::error::Error>> {
    let expected = multi_packet_input();
    let mut command = owned_prepared_command("context")?;
    command
        .env("SODA_PROCESS_PROBE", "owned \u{e9} value")
        .env("SODA_PROCESS_REMOVE", "discard")
        .env_remove("SODA_PROCESS_REMOVE");
    let result =
        crate::owned_process::run_prepared(command, Some(expected.clone()), DEFAULT_TIMEOUT);
    assert_eq!(
        result.status,
        0,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, expected);
    let context: serde_json::Value = serde_json::from_slice(&result.stderr)?;
    assert_eq!(context["value"], "owned \u{e9} value");
    assert_eq!(context["removedValue"], "cleared");
    assert_eq!(
        std::fs::canonicalize(context["cwd"].as_str().ok_or("probe cwd is missing")?)?,
        std::fs::canonicalize(env!("CARGO_MANIFEST_DIR"))?,
    );
    Ok(())
}

#[test]
fn owned_prepared_input_returns_explicit_child_failure() -> Result<(), Box<dyn std::error::Error>> {
    let result = crate::owned_process::run_prepared(
        owned_prepared_command("reject")?,
        Some(multi_packet_input()),
        DEFAULT_TIMEOUT,
    );
    assert_eq!(
        result.status, -1,
        "stdin write must fail after the child closes it"
    );
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("could not write owned stdin"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stderr).contains("owned probe rejected input"));
    Ok(())
}

#[test]
fn owned_prepared_deadline_joins_input_worker() -> Result<(), Box<dyn std::error::Error>> {
    let result = run_prepared(
        owned_prepared_command("hold")?,
        Some(multi_packet_input()),
        Duration::ZERO,
    );
    assert_eq!(result.status, 124);
    assert!(result.timed_out);
    Ok(())
}

#[test]
fn owned_prepared_reaps_descendant_with_piped_input() -> Result<(), Box<dyn std::error::Error>> {
    let command = prepare_command(
        gix_command::prepare(process_probe())
            .arg("sidequest")
            .arg("descendant"),
        manifest_dir(),
    )?;
    let result = run_prepared(command, Some(Vec::new()), DEFAULT_TIMEOUT);
    assert_eq!(
        result.status,
        0,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("descendant ready"));
    Ok(())
}

fn write_packets(process_io: &mut ProcessIo, packets: &[&[u8]]) -> Result<(), String> {
    let mut writer = gix_packetline::blocking_io::Writer::new(process_io);
    for packet in packets {
        writer
            .write_all(packet)
            .map_err(|error| format!("write SDK packet: {error}"))?;
    }
    gix_packetline::blocking_io::encode::flush_to_write(writer.inner_mut())
        .map_err(|error| format!("write SDK flush: {error}"))?;
    Ok(())
}

fn read_packets(process_io: &mut ProcessIo) -> Result<Vec<Vec<u8>>, String> {
    use gix_packetline::{blocking_io::StreamingPeekableIter, PacketLineRef};
    let mut reader = StreamingPeekableIter::new(process_io, &[], false);
    let mut packets = Vec::new();
    loop {
        let packet = reader
            .read_line()
            .ok_or_else(|| "SDK packet stream ended before flush".to_owned())?
            .map_err(|error| format!("read SDK packet: {error}"))?
            .map_err(|error| format!("decode SDK packet: {error}"))?;
        match packet {
            PacketLineRef::Data(bytes) => packets.push(bytes.to_vec()),
            PacketLineRef::Flush => return Ok(packets),
            PacketLineRef::Delimiter | PacketLineRef::ResponseEnd => {
                return Err(format!("unexpected SDK packet terminator: {packet:?}"));
            }
        }
    }
}

fn require_packets(actual: Vec<Vec<u8>>, expected: &[&[u8]], label: &str) -> Result<(), String> {
    if actual
        .iter()
        .map(Vec::as_slice)
        .eq(expected.iter().copied())
    {
        Ok(())
    } else {
        Err(format!("unexpected {label}: {actual:?}"))
    }
}

#[test]
fn owned_interactive_sdk_roundtrips_multi_packet_content_on_one_child(
) -> Result<(), Box<dyn std::error::Error>> {
    let receipt = std::env::temp_dir().join(format!(
        "soda-owned-interactive-{}.jsonl",
        uuid::Uuid::new_v4()
    ));
    let command = prepare_command(
        gix_command::prepare(process_probe())
            .arg("filter-contract")
            .arg(format!("--receipt={}", receipt.to_string_lossy()))
            .arg("process")
            .arg("success"),
        manifest_dir(),
    )?;
    let canonical = multi_packet_input();
    let worktree = [b"WORK:".as_slice(), canonical.as_slice()].concat();
    let expected = worktree.clone();
    let result = run_interactive(command, DEFAULT_TIMEOUT, move |process_io| {
        write_packets(process_io, &[b"git-filter-client\n", b"version=2\n"])?;
        require_packets(
            read_packets(process_io)?,
            &[b"git-filter-server\n", b"version=2\n"],
            "server greeting",
        )?;
        write_packets(process_io, &[b"capability=clean\n", b"capability=smudge\n"])?;
        require_packets(
            read_packets(process_io)?,
            &[b"capability=clean\n", b"capability=smudge\n"],
            "server capabilities",
        )?;
        let mut output = Vec::new();
        for (direction, input, expected) in [
            ("clean", worktree.as_slice(), canonical.as_slice()),
            ("smudge", canonical.as_slice(), worktree.as_slice()),
        ] {
            let header = format!("command={direction}\n");
            write_packets(
                process_io,
                &[header.as_bytes(), b"pathname=owned transport.bin\n"],
            )?;
            write_packets(process_io, &[input])?;
            require_packets(
                read_packets(process_io)?,
                &[b"status=success\n"],
                "response status",
            )?;
            let packets = read_packets(process_io)?;
            if packets.len() < 3 {
                return Err(format!(
                    "multi-packet response had {} packets",
                    packets.len()
                ));
            }
            output = packets.concat();
            if output != expected {
                return Err(format!("incorrect {direction} binary response"));
            }
            require_packets(read_packets(process_io)?, &[], "final response status")?;
        }
        process_io
            .close_input()
            .map_err(|error| format!("close SDK input: {error}"))?;
        Ok(output)
    });
    let recorded = std::fs::read_to_string(&receipt);
    let cleanup = std::fs::remove_file(&receipt);
    cleanup?;
    let records = recorded?
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        result.status,
        0,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, expected);
    let requests = records
        .iter()
        .filter(|record| record["kind"] == "process-request")
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), 2);
    for (request, direction) in requests.iter().zip(["clean", "smudge"]) {
        assert_eq!(request["direction"], direction);
        assert_eq!(request["pathname"], "owned transport.bin");
        assert_eq!(request["inputPacketCount"], 3);
        assert_eq!(request["outputPacketCount"], 3);
        assert_eq!(request["status"], "success");
    }
    let exits = records
        .iter()
        .filter(|record| record["kind"] == "process-exit")
        .collect::<Vec<_>>();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0]["stdinEof"], true);
    assert_eq!(exits[0]["exited"], true);
    Ok(())
}

#[test]
fn owned_interactive_protocol_failure_reaps_ready_descendant(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let command = prepare_command(
        gix_command::prepare(process_probe())
            .arg("checkout-sdk")
            .arg(&root)
            .arg("badhello-descendant"),
        &root,
    )?;
    let result = run_interactive(command, DEFAULT_TIMEOUT, |process_io| {
        require_packets(
            read_packets(process_io)?,
            &[b"git-filter-server\n", b"version=2\n"],
            "server greeting",
        )?;
        Ok(Vec::new())
    });
    assert_eq!(result.status, -1);
    assert!(!result.timed_out);
    let diagnostics = String::from_utf8(result.stderr)?;
    assert!(
        diagnostics.contains("unexpected server greeting"),
        "{diagnostics}"
    );
    let ready = diagnostics
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|record| record["descendantReady"].as_u64());
    assert!(ready.is_some_and(|pid| pid > 0), "{diagnostics}");
    Ok(())
}

#[test]
fn owned_interactive_unwind_reports_worker_failure() -> Result<(), Box<dyn std::error::Error>> {
    let result = run_interactive(owned_prepared_command("hold")?, DEFAULT_TIMEOUT, |_| {
        panic!("intentional owned callback unwind")
    });
    assert_eq!(result.status, -1);
    assert!(!result.timed_out);
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("owned protocol worker stopped before reporting its result"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

#[test]
fn owned_interactive_checks_selected_output_budget() -> Result<(), Box<dyn std::error::Error>> {
    let result = run_interactive(
        owned_prepared_command("echo")?,
        DEFAULT_TIMEOUT,
        |process_io| {
            process_io
                .write_all(b"data")
                .map_err(|error| error.to_string())?;
            process_io
                .close_input()
                .map_err(|error| error.to_string())?;
            let mut output = Vec::new();
            process_io
                .read_to_end(&mut output)
                .map_err(|error| error.to_string())?;
            output.push(0);
            Ok(output)
        },
    );
    assert_eq!(result.status, -1);
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("owned callback returned more output than it received"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

#[test]
fn owned_interactive_checks_stdout_completion() -> Result<(), Box<dyn std::error::Error>> {
    let result = run_interactive(
        owned_prepared_command("echo")?,
        DEFAULT_TIMEOUT,
        |process_io| {
            process_io
                .write_all(b"data")
                .map_err(|error| error.to_string())?;
            process_io
                .close_input()
                .map_err(|error| error.to_string())?;
            Ok(Vec::new())
        },
    );
    assert_eq!(result.status, -1);
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("owned protocol returned unexpected trailing stdout"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

#[test]
fn wait_phase_bounds_post_timeout_cleanup_deadline() {
    let t0 = Instant::now();
    let mut phase = WaitPhase::start(t0, Duration::from_millis(100));
    assert!(!phase.is_draining());
    assert_eq!(phase.remaining(t0), Duration::from_millis(100));

    let t1 = t0 + Duration::from_millis(100);
    assert_eq!(phase.remaining(t1), Duration::ZERO);
    phase.begin_cleanup(t1, Duration::from_millis(250));
    assert!(phase.is_draining());
    assert_eq!(phase.remaining(t1), Duration::from_millis(250));

    // INVARIANT: Subsequent begin_cleanup calls must not extend the active cleanup deadline.
    let t2 = t1 + Duration::from_millis(150);
    phase.begin_cleanup(t2, Duration::from_millis(5_000));
    assert_eq!(phase.remaining(t2), Duration::from_millis(100));

    let t3 = t1 + Duration::from_millis(250);
    assert_eq!(phase.remaining(t3), Duration::ZERO);
}

#[cfg(unix)]
#[test]
fn unix_timeout_bounds_cleanup_when_detached_descendant_holds_stdout_open(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir();
    let script = concat!(
        "if command -v setsid >/dev/null 2>&1; then ",
        "setsid sh -c 'sleep 10' </dev/null & ",
        "else ",
        "python3 -c 'import os, time; os.setsid(); time.sleep(10)' </dev/null & ",
        "fi; ",
        "wait"
    );
    let command = prepare_command(gix_command::prepare("/bin/sh").arg("-c").arg(script), &root)?;
    let started = Instant::now();
    let result = unix_process::run_with_cleanup_deadline(
        ProcessCommand::Prepared(command),
        None,
        Duration::from_millis(100),
        Duration::from_millis(200),
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(3),
        "detached descendant holding stdout open hung caller for {elapsed:?}"
    );
    assert!(result.timed_out);
    assert_eq!(result.status, 124);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("incomplete containment"),
        "expected incomplete containment diagnostic, got: {stderr}"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn windows_shell_runs_exe_directly_and_rejects_batch_injection(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("soda-owned-proc-sec-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir)?;
    let marker = dir.join("pwned.txt");
    let shim = dir.join("echo-arg.cmd");
    std::fs::write(&shim, "@echo off\r\necho %~1\r\n")?;

    let ok = run_process(
        shim.as_os_str(),
        &["safe-value".to_owned()],
        &dir,
        DEFAULT_TIMEOUT,
        true,
    );
    assert_eq!(
        ok.status,
        0,
        "stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(String::from_utf8_lossy(&ok.stdout).contains("safe-value"));

    for payload in [
        format!(r#"x"&echo pwned>"{}"&"#, marker.display()),
        "%OS%".to_owned(),
        "line1\nline2".to_owned(),
    ] {
        let blocked = run_process(
            shim.as_os_str(),
            std::slice::from_ref(&payload),
            &dir,
            DEFAULT_TIMEOUT,
            true,
        );
        assert_eq!(
            blocked.status, -1,
            "expected batch payload {payload:?} to be rejected"
        );
        assert!(
            !marker.exists(),
            "batch payload executed command: {payload:?}"
        );
    }

    let exe_payload = r#"literal"&%OS%&"#;
    let native = run_process(
        OsStr::new("node"),
        &[
            "-e".to_owned(),
            "process.stdout.write(process.argv[1])".to_owned(),
            exe_payload.to_owned(),
        ],
        &dir,
        DEFAULT_TIMEOUT,
        true,
    );
    if native.status == 0 {
        assert_eq!(String::from_utf8_lossy(&native.stdout), exe_payload);
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
