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
        let command = owned_process::prepare_command(
            gix_command::prepare(script).command_may_be_shell_script(),
            root,
        )?;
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
