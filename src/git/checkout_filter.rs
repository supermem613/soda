use crate::checkout_form::CheckoutFormError;
use crate::owned_process::{self, ProcessIo, ProcessOutput, DEFAULT_TIMEOUT};
use gix_filter::driver::{process::Status, Operation};
use gix_packetline::{
    blocking_io::{encode, StreamingPeekableIter, Writer},
    PacketLineRef,
};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

#[derive(Clone)]
pub(crate) struct Driver {
    pub name: String,
    pub command: Option<String>,
    pub process: bool,
    pub required: bool,
}

impl Driver {
    pub(crate) fn apply(
        &self,
        root: &Path,
        path: &Path,
        input: &[u8],
        operation: Operation,
    ) -> Result<Vec<u8>, CheckoutFormError> {
        let failure = |reason| CheckoutFormError::FilterFailed {
            filter: self.name.clone(),
            operation: operation.as_str().to_owned(),
            reason,
        };
        let Some(configured) = self.command.as_deref() else {
            return if self.required {
                Err(failure("no filter command is configured".to_owned()))
            } else {
                Ok(input.to_vec())
            };
        };
        let result = self.execute(configured, root, path, input, operation);
        match result {
            Ok(output) if output.status == 0 => {
                report_diagnostic(&output.stderr).map_err(failure)?;
                Ok(output.stdout)
            }
            result => {
                let reason = match result {
                    Ok(output) => format!(
                        "exit {}: {}",
                        output.status,
                        String::from_utf8_lossy(&output.stderr)
                    ),
                    Err(error) => error,
                };
                let error = failure(reason);
                if self.required {
                    Err(error)
                } else {
                    report_diagnostic(
                        format!("soda: {error}; using unfiltered input\n").as_bytes(),
                    )
                    .map_err(failure)?;
                    Ok(input.to_vec())
                }
            }
        }
    }

    fn execute(
        &self,
        configured: &str,
        root: &Path,
        path: &Path,
        input: &[u8],
        operation: Operation,
    ) -> Result<ProcessOutput, String> {
        let pathname = path
            .to_str()
            .ok_or_else(|| "filter pathname is not UTF-8".to_owned())?;
        let script = if self.process {
            configured.to_owned()
        } else {
            // Git substitutes an already shell-quoted pathname, not a raw argument.
            let quoted = format!("'{}'", pathname.replace('\'', "'\\''"));
            configured.replace("%f", &quoted)
        };
        let prepared = prepare_direct_filter_command(&script)
            .unwrap_or_else(|| gix_command::prepare(script).command_may_be_shell_script());
        let command = owned_process::prepare_command(prepared, root)?;
        if self.process {
            let pathname = pathname.to_owned();
            let input = input.to_vec();
            Ok(owned_process::run_interactive(
                command,
                DEFAULT_TIMEOUT,
                move |process_io| run_v2(process_io, &pathname, &input, operation),
            ))
        } else {
            Ok(owned_process::run_prepared(
                command,
                Some(input.to_vec()),
                DEFAULT_TIMEOUT,
            ))
        }
    }
}

pub(crate) fn report_diagnostic(bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Ok(());
    }
    std::io::stderr()
        .lock()
        .write_all(bytes)
        .map_err(|error| format!("could not write filter diagnostic: {error}"))
}

fn write_list(process_io: &mut ProcessIo, packets: &[&[u8]]) -> Result<(), String> {
    let mut writer = Writer::new(process_io);
    for packet in packets {
        writer
            .write_all(packet)
            .map_err(|error| format!("could not write filter packet: {error}"))?;
    }
    encode::flush_to_write(writer.inner_mut())
        .map_err(|error| format!("could not write filter flush: {error}"))?;
    writer
        .flush()
        .map_err(|error| format!("could not flush filter input: {error}"))
}

fn read_list(
    process_io: &mut ProcessIo,
    mut receive: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let mut reader = StreamingPeekableIter::new(process_io, &[], false);
    loop {
        let packet = reader
            .read_line()
            .ok_or_else(|| "filter output ended before a flush packet".to_owned())?
            .map_err(|error| format!("could not read filter packet: {error}"))?
            .map_err(|error| format!("could not decode filter packet: {error}"))?;
        match packet {
            PacketLineRef::Data(bytes) => receive(bytes)?,
            PacketLineRef::Flush => return Ok(()),
            PacketLineRef::Delimiter | PacketLineRef::ResponseEnd => {
                return Err(format!("unexpected filter packet terminator: {packet:?}"));
            }
        }
    }
}

fn read_lines(process_io: &mut ProcessIo) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    read_list(process_io, |bytes| {
        lines.push(
            std::str::from_utf8(bytes)
                .map_err(|error| format!("filter protocol header is not UTF-8: {error}"))?
                .trim_end()
                .to_owned(),
        );
        Ok(())
    })?;
    Ok(lines)
}

fn read_status(process_io: &mut ProcessIo) -> Result<Status, String> {
    let lines = read_lines(process_io)?;
    let mut status = if lines.is_empty() {
        Status::Previous
    } else {
        Status::Unset
    };
    for line in lines {
        if let Some(name) = line.strip_prefix("status=") {
            status = Status::Named(name.to_owned());
        }
    }
    Ok(status)
}

fn v2_handshake(process_io: &mut ProcessIo) -> Result<Vec<String>, String> {
    write_list(process_io, &[b"git-filter-client\n", b"version=2\n"])?;
    let greeting = read_lines(process_io)?;
    if greeting != ["git-filter-server", "version=2"] {
        return Err(format!("invalid filter server greeting: {greeting:?}"));
    }
    write_list(process_io, &[b"capability=clean\n", b"capability=smudge\n"])?;
    let capabilities = read_lines(process_io)?;
    for capability in &capabilities {
        if capability
            .strip_prefix("capability=")
            .is_some_and(|name| !matches!(name, "clean" | "smudge"))
        {
            return Err(format!("unrequested filter {capability}"));
        }
    }
    Ok(capabilities)
}

fn v2_exchange(
    process_io: &mut ProcessIo,
    capabilities: &[String],
    pathname: &str,
    input: &[u8],
    operation: Operation,
) -> Result<Vec<u8>, String> {
    let needed = format!("capability={}", operation.as_str());
    if !capabilities.contains(&needed) {
        return Err(format!("filter did not negotiate {needed}"));
    }
    let command = format!("command={}\n", operation.as_str());
    let pathname = format!("pathname={pathname}\n");
    write_list(process_io, &[command.as_bytes(), pathname.as_bytes()])?;
    write_list(process_io, &[input])?;
    let status = read_status(process_io)?;
    if !matches!(&status, Status::Named(name) if name == "success") {
        return Err(format!("filter returned initial status {status:?}"));
    }
    let mut output = Vec::new();
    read_list(process_io, |bytes| {
        output.extend_from_slice(bytes);
        Ok(())
    })?;
    let final_status = read_status(process_io)?;
    if !final_status.is_success() {
        return Err(format!("filter returned final status {final_status:?}"));
    }
    Ok(output)
}

fn run_v2(
    process_io: &mut ProcessIo,
    pathname: &str,
    input: &[u8],
    operation: Operation,
) -> Result<Vec<u8>, String> {
    let capabilities = v2_handshake(process_io)?;
    let output = v2_exchange(process_io, &capabilities, pathname, input, operation)?;
    process_io
        .close_input()
        .map_err(|error| format!("could not close filter input: {error}"))?;
    Ok(output)
}

struct FilterRequest {
    pathname: String,
    input: Vec<u8>,
    operation: Operation,
    reply_tx: mpsc::SyncSender<Result<Vec<u8>, String>>,
}

struct FilterProcessSession {
    driver_name: String,
    required: bool,
    last_operation: Operation,
    req_tx: Option<mpsc::SyncSender<FilterRequest>>,
    worker: Option<JoinHandle<ProcessOutput>>,
}

impl FilterProcessSession {
    fn spawn(
        driver: &Driver,
        configured: &str,
        root: &Path,
        operation: Operation,
    ) -> Result<Self, String> {
        let prepared = prepare_direct_filter_command(configured)
            .unwrap_or_else(|| gix_command::prepare(configured).command_may_be_shell_script());
        let command = owned_process::prepare_command(prepared, root)?;
        let (req_tx, req_rx) = mpsc::sync_channel::<FilterRequest>(1);
        let (handshake_tx, handshake_rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let worker = thread::Builder::new()
            .name("filter-process-session".to_owned())
            .spawn(move || {
                owned_process::run_interactive(command, DEFAULT_TIMEOUT, move |process_io| {
                    let capabilities = match v2_handshake(process_io) {
                        Ok(capabilities) => {
                            let _ = handshake_tx.send(Ok(()));
                            capabilities
                        }
                        Err(error) => {
                            let _ = handshake_tx.send(Err(error.clone()));
                            return Err(error);
                        }
                    };
                    while let Ok(request) = req_rx.recv() {
                        match v2_exchange(
                            process_io,
                            &capabilities,
                            &request.pathname,
                            &request.input,
                            request.operation,
                        ) {
                            Ok(output) => {
                                let _ = request.reply_tx.send(Ok(output));
                            }
                            Err(error) => {
                                let _ = request.reply_tx.send(Err(error.clone()));
                                return Err(error);
                            }
                        }
                    }
                    process_io
                        .close_input()
                        .map_err(|error| format!("could not close filter input: {error}"))?;
                    Ok(Vec::new())
                })
            })
            .map_err(|error| format!("could not spawn filter session thread: {error}"))?;

        let mut session = Self {
            driver_name: driver.name.clone(),
            required: driver.required,
            last_operation: operation,
            req_tx: Some(req_tx),
            worker: Some(worker),
        };
        match handshake_rx.recv() {
            Ok(Ok(())) => Ok(session),
            Ok(Err(reason)) => {
                let shutdown_detail = session.shutdown_and_collect();
                Err(format_session_failure(&reason, shutdown_detail))
            }
            Err(_) => {
                let shutdown_detail = session.shutdown_and_collect();
                Err(format_session_failure(
                    "filter process exited before completing handshake",
                    shutdown_detail,
                ))
            }
        }
    }

    fn request(
        &mut self,
        pathname: &str,
        input: &[u8],
        operation: Operation,
    ) -> Result<Vec<u8>, String> {
        self.last_operation = operation;
        let Some(req_tx) = self.req_tx.as_ref() else {
            return Err("filter process session is closed".to_owned());
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let request = FilterRequest {
            pathname: pathname.to_owned(),
            input: input.to_vec(),
            operation,
            reply_tx,
        };
        if req_tx.send(request).is_err() {
            let shutdown_detail = self.shutdown_and_collect();
            return Err(format_session_failure(
                "filter process exited unexpectedly",
                shutdown_detail,
            ));
        }
        match reply_rx.recv() {
            Ok(Ok(output)) => Ok(output),
            Ok(Err(reason)) => {
                let shutdown_detail = self.shutdown_and_collect();
                Err(format_session_failure(&reason, shutdown_detail))
            }
            Err(_) => {
                let shutdown_detail = self.shutdown_and_collect();
                Err(format_session_failure(
                    "filter process exited before returning output",
                    shutdown_detail,
                ))
            }
        }
    }

    fn shutdown_and_collect(&mut self) -> Option<ProcessOutput> {
        self.req_tx.take();
        self.worker.take().and_then(|handle| handle.join().ok())
    }
}

impl Drop for FilterProcessSession {
    fn drop(&mut self) {
        let _ = self.shutdown_and_collect();
    }
}

fn format_session_failure(reason: &str, output: Option<ProcessOutput>) -> String {
    match output {
        Some(output) if output.status != 0 => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.is_empty() {
                format!("exit {}: {reason}", output.status)
            } else {
                format!("exit {}: {stderr}", output.status)
            }
        }
        _ => reason.to_owned(),
    }
}

/// Reuses long-running Git v2 `filter.<name>.process` child processes across
/// multiple files in a checkout and guarantees clean shutdown on finish or drop.
#[derive(Default)]
pub(crate) struct FilterSessionPool {
    sessions: HashMap<(String, String), FilterProcessSession>,
}

impl FilterSessionPool {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn apply(
        &mut self,
        driver: &Driver,
        root: &Path,
        path: &Path,
        input: &[u8],
        operation: Operation,
    ) -> Result<Vec<u8>, CheckoutFormError> {
        if !driver.process {
            return driver.apply(root, path, input, operation);
        }
        let failure = |reason| CheckoutFormError::FilterFailed {
            filter: driver.name.clone(),
            operation: operation.as_str().to_owned(),
            reason,
        };
        let Some(configured) = driver.command.as_deref() else {
            return if driver.required {
                Err(failure("no filter command is configured".to_owned()))
            } else {
                Ok(input.to_vec())
            };
        };
        let pathname = match path.to_str() {
            Some(pathname) => pathname,
            None => {
                let error = failure("filter pathname is not UTF-8".to_owned());
                return if driver.required {
                    Err(error)
                } else {
                    report_diagnostic(
                        format!("soda: {error}; using unfiltered input\n").as_bytes(),
                    )
                    .map_err(failure)?;
                    Ok(input.to_vec())
                };
            }
        };
        let key = (driver.name.clone(), configured.to_owned());
        if !self.sessions.contains_key(&key) {
            match FilterProcessSession::spawn(driver, configured, root, operation) {
                Ok(session) => {
                    self.sessions.insert(key.clone(), session);
                }
                Err(reason) => {
                    let error = failure(reason);
                    return if driver.required {
                        Err(error)
                    } else {
                        report_diagnostic(
                            format!("soda: {error}; using unfiltered input\n").as_bytes(),
                        )
                        .map_err(failure)?;
                        Ok(input.to_vec())
                    };
                }
            }
        }
        let response = match self.sessions.get_mut(&key) {
            Some(session) => session.request(pathname, input, operation),
            None => Err("filter process session missing".to_owned()),
        };
        match response {
            Ok(output) => Ok(output),
            Err(reason) => {
                self.sessions.remove(&key);
                let error = failure(reason);
                if driver.required {
                    Err(error)
                } else {
                    report_diagnostic(
                        format!("soda: {error}; using unfiltered input\n").as_bytes(),
                    )
                    .map_err(failure)?;
                    Ok(input.to_vec())
                }
            }
        }
    }

    pub(crate) fn finish(mut self) -> Result<(), CheckoutFormError> {
        let sessions: Vec<_> = self.sessions.drain().collect();
        for (_, mut session) in sessions {
            let driver_name = session.driver_name.clone();
            let last_operation = session.last_operation;
            let required = session.required;
            let failure = |reason| CheckoutFormError::FilterFailed {
                filter: driver_name.clone(),
                operation: last_operation.as_str().to_owned(),
                reason,
            };
            let Some(output) = session.shutdown_and_collect() else {
                let error = failure("filter process thread did not finish cleanly".to_owned());
                if required {
                    return Err(error);
                }
                continue;
            };
            if output.status == 0 {
                report_diagnostic(&output.stderr).map_err(failure)?;
            } else {
                let error = failure(format!(
                    "exit {}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr)
                ));
                if required {
                    return Err(error);
                }
                report_diagnostic(format!("soda: {error}\n").as_bytes()).map_err(failure)?;
            }
        }
        Ok(())
    }
}

/// Splits a simple filter command into literal argv words only when POSIX shell
/// execution would perform no expansion, redirection, pipeline, or control flow.
fn parse_direct_filter_argv(script: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut chars = script.chars().peekable();
    while let Some(&ch) = chars.peek() {
        match ch {
            ' ' | '\t' => {
                chars.next();
            }
            '\r' | '\n' => return None,
            _ => {
                let mut word = String::new();
                while let Some(&c) = chars.peek() {
                    match c {
                        ' ' | '\t' => break,
                        '\r' | '\n' => return None,
                        '\'' => {
                            chars.next();
                            let mut closed = false;
                            for inner in chars.by_ref() {
                                if inner == '\'' {
                                    closed = true;
                                    break;
                                }
                                word.push(inner);
                            }
                            if !closed {
                                return None;
                            }
                        }
                        '"' => {
                            chars.next();
                            let mut closed = false;
                            for inner in chars.by_ref() {
                                match inner {
                                    '"' => {
                                        closed = true;
                                        break;
                                    }
                                    '$' | '`' | '\\' | '!' => return None,
                                    _ => word.push(inner),
                                }
                            }
                            if !closed {
                                return None;
                            }
                        }
                        '|' | '&' | ';' | '<' | '>' | '(' | ')' | '$' | '`' | '\\' | '*' | '?'
                        | '[' | ']' | '#' | '~' | '=' | '!' | '{' | '}' => return None,
                        _ => {
                            chars.next();
                            word.push(c);
                        }
                    }
                }
                words.push(word);
            }
        }
    }
    (!words.is_empty()).then_some(words)
}

fn is_windows_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

fn is_msys_sensitive_arg(arg: &str) -> bool {
    if arg.starts_with('/') || arg.starts_with('~') {
        return true;
    }
    // MSYS2 converts attached POSIX path options such as `-I/c/include` and `--dir=/c/x`.
    if arg.starts_with('-') && arg.contains('/') {
        return true;
    }
    let rest = if is_windows_drive_path(arg) {
        &arg[3..]
    } else {
        arg
    };
    rest.contains("=/") || rest.contains(":/") || rest.contains(",/") || rest.contains(";/")
}

/// Bypasses MSYS2 `sh.exe` on Windows when a filter command directly invokes a
/// concrete absolute `.exe` path with literal, non-MSYS-sensitive arguments.
fn prepare_direct_filter_command(script: &str) -> Option<gix_command::Prepare> {
    if !cfg!(windows) {
        return None;
    }
    let words = parse_direct_filter_argv(script)?;
    let (program, args) = words.split_first()?;
    if !is_windows_drive_path(program) || args.iter().any(|arg| is_msys_sensitive_arg(arg)) {
        return None;
    }
    let program_path = Path::new(program);
    if !program_path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        || !program_path.is_file()
    {
        return None;
    }
    Some(gix_command::prepare(program_path).args(args))
}

#[cfg(test)]
mod tests {
    use super::{parse_direct_filter_argv, prepare_direct_filter_command};

    #[test]
    fn parse_direct_filter_argv_accepts_literal_commands_and_quotes() {
        assert_eq!(
            parse_direct_filter_argv("C:/tools/filter.exe smudge 'dir/file.txt'"),
            Some(vec![
                "C:/tools/filter.exe".to_owned(),
                "smudge".to_owned(),
                "dir/file.txt".to_owned(),
            ])
        );
        assert_eq!(
            parse_direct_filter_argv("\"C:/Program Files/tool.exe\" fail-trace \"C:/a b/t.txt\""),
            Some(vec![
                "C:/Program Files/tool.exe".to_owned(),
                "fail-trace".to_owned(),
                "C:/a b/t.txt".to_owned(),
            ])
        );
    }

    #[test]
    fn parse_direct_filter_argv_rejects_shell_syntax() {
        for script in [
            "",
            "C:/tools/filter.exe | cat",
            "FOO=1 C:/tools/filter.exe smudge",
            "C:/tools/filter.exe $HOME",
            "\"C:/tools/filter.exe\" \"$HOME\"",
            "C:/tools/filter.exe 'unclosed",
            "C:/tools/filter.exe && echo ok",
        ] {
            assert_eq!(parse_direct_filter_argv(script), None, "script: {script}");
        }
    }

    #[test]
    fn prepare_direct_filter_command_requires_absolute_existing_exe_and_non_msys_args() {
        assert!(prepare_direct_filter_command("node filter.mjs smudge").is_none());
        assert!(prepare_direct_filter_command("C:/missing/filter.exe smudge").is_none());
        assert!(prepare_direct_filter_command("./filter.exe smudge").is_none());
        assert!(prepare_direct_filter_command("tools/filter.exe smudge").is_none());
        if let Ok(current_exe) = std::env::current_exe() {
            let exe = current_exe.to_string_lossy().replace('\\', "/");
            if cfg!(windows) {
                assert!(
                    prepare_direct_filter_command(&format!("\"{exe}\" smudge 'dir/file.txt'"))
                        .is_some()
                );
                assert!(
                    prepare_direct_filter_command(&format!("\"{exe}\" '/c/data/a#b'")).is_none()
                );
                assert!(
                    prepare_direct_filter_command(&format!("\"{exe}\" '-I/c/include#x'")).is_none()
                );
                assert!(
                    prepare_direct_filter_command(&format!("\"{exe}\" 'out=/c/data'")).is_none()
                );
                assert!(prepare_direct_filter_command(&format!("\"{exe}\" 'a,/c/data'")).is_none());
                assert!(prepare_direct_filter_command(&format!("\"{exe}\" '~user'")).is_none());
            }
        }
    }
}
