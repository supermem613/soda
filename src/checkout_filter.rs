use crate::checkout_form::CheckoutFormError;
use crate::owned_process::{self, ProcessIo, ProcessOutput, DEFAULT_TIMEOUT};
use gix_filter::driver::{process::Status, Operation};
use gix_packetline::{
    blocking_io::{encode, StreamingPeekableIter, Writer},
    PacketLineRef,
};
use std::io::Write;
use std::path::Path;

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

fn run_v2(
    process_io: &mut ProcessIo,
    pathname: &str,
    input: &[u8],
    operation: Operation,
) -> Result<Vec<u8>, String> {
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
    process_io
        .close_input()
        .map_err(|error| format!("could not close filter input: {error}"))?;
    Ok(output)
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
