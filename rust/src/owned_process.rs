//! Checked lifecycle and capture for an owned subprocess tree.

use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

// Frozen TypeScript 0.50.4 uses a 600,000 ms ordinary-command deadline
// and a 256 MiB capture contract. Keep the accepted limits shared.
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_millis(600_000);
const MAX_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

pub(crate) struct ProcessOutput {
    pub(crate) status: i32,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
    pub(crate) timed_out: bool,
    pub(crate) capture_limit_hit: bool,
    pub(crate) duration_ms: u64,
}

impl fmt::Debug for ProcessOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProcessOutput")
            .field("status", &self.status)
            .field("stdout", &self.stdout)
            .field("stderr", &self.stderr)
            .field("timed_out", &self.timed_out)
            .field("capture_limit_hit", &self.capture_limit_hit)
            .field("duration_ms", &self.duration_ms)
            .finish()
    }
}
enum ProcessCommand<'a> {
    Legacy {
        program: &'a OsStr,
        args: &'a [String],
        cwd: &'a Path,
    },
    Prepared(Command),
}

pub(crate) struct ProcessIo {
    reader: Box<dyn Read + Send>,
    writer: Option<Box<dyn Write + Send>>,
    received_bytes: usize,
}

impl ProcessIo {
    pub(crate) fn close_input(&mut self) -> io::Result<()> {
        self.writer
            .take()
            .map_or(Ok(()), |mut writer| writer.flush())
    }
}

impl Read for ProcessIo {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let read = self.reader.read(bytes)?;
        self.received_bytes += read;
        Ok(read)
    }
}

impl Write for ProcessIo {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self.writer.as_mut() {
            Some(writer) => writer.write(bytes),
            None => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "owned stdin is closed",
            )),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.writer.as_mut() {
            Some(writer) => writer.flush(),
            None => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "owned stdin is closed",
            )),
        }
    }
}

pub(crate) fn prepare_command(
    prepared: gix_command::Prepare,
    cwd: &Path,
) -> Result<Command, String> {
    let mut command = Command::try_from(prepared)
        .map_err(|error| format!("could not prepare owned command: {error}"))?;
    command.current_dir(cwd);
    Ok(command)
}

pub(crate) fn run_interactive(
    command: Command,
    timeout: Duration,
    callback: impl FnOnce(&mut ProcessIo) -> Result<Vec<u8>, String> + Send + 'static,
) -> ProcessOutput {
    run_prepared_input(
        command,
        Some(ProcessInput::Interactive(Box::new(callback))),
        timeout,
    )
}

type Protocol = Box<dyn FnOnce(&mut ProcessIo) -> Result<Vec<u8>, String> + Send>;

enum ProcessInput {
    Bytes(Vec<u8>),
    Interactive(Protocol),
}

fn claim_output(budget: &AtomicUsize, read: usize) -> bool {
    let previous = budget.fetch_add(read, Ordering::AcqRel);
    previous <= MAX_OUTPUT_BYTES && read <= MAX_OUTPUT_BYTES - previous
}

struct BudgetedReader<R> {
    reader: R,
    budget: Arc<AtomicUsize>,
}

impl<R: Read> Read for BudgetedReader<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let read = self.reader.read(bytes)?;
        if claim_output(&self.budget, read) {
            Ok(read)
        } else {
            Err(io::Error::other(format!(
                "owned process output exceeded the {MAX_OUTPUT_BYTES}-byte limit"
            )))
        }
    }
}

struct ProtocolCompletion<F: FnOnce(Result<Vec<u8>, String>)> {
    done: Option<F>,
}

impl<F: FnOnce(Result<Vec<u8>, String>)> ProtocolCompletion<F> {
    fn complete(mut self, result: Result<Vec<u8>, String>) {
        if let Some(done) = self.done.take() {
            done(result);
        }
    }
}

impl<F: FnOnce(Result<Vec<u8>, String>)> Drop for ProtocolCompletion<F> {
    fn drop(&mut self) {
        // A callback panic must wake the owner before it waits for the deadline.
        if let Some(done) = self.done.take() {
            done(Err(
                "owned protocol worker stopped before reporting its result".to_owned(),
            ));
        }
    }
}

fn start_protocol(
    stdin: impl Write + Send + 'static,
    stdout: impl Read + Send + 'static,
    budget: Arc<AtomicUsize>,
    callback: Protocol,
    done: impl FnOnce(Result<Vec<u8>, String>) + Send + 'static,
) -> std::io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("owned-protocol".to_owned())
        .spawn(move || {
            let completion = ProtocolCompletion { done: Some(done) };
            let mut process_io = ProcessIo {
                reader: Box::new(BudgetedReader {
                    reader: stdout,
                    budget,
                }),
                writer: Some(Box::new(stdin)),
                received_bytes: 0,
            };
            let callback_result = callback(&mut process_io);
            let close_result = process_io
                .close_input()
                .map_err(|error| format!("could not close owned stdin: {error}"));
            let result = match (callback_result, close_result) {
                (Err(error), Err(close)) => Err(format!("{error}; {close}")),
                (Err(error), Ok(())) => Err(error),
                (Ok(_), Err(error)) => Err(error),
                (Ok(bytes), Ok(())) => {
                    let mut next = [0_u8; 1];
                    loop {
                        match process_io.read(&mut next) {
                            Ok(0) if bytes.len() <= process_io.received_bytes => break Ok(bytes),
                            Ok(0) => {
                                break Err("owned callback returned more output than it received"
                                    .to_owned())
                            }
                            Ok(_) => {
                                break Err(
                                    "owned protocol returned unexpected trailing stdout".to_owned()
                                )
                            }
                            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                            Err(error) => {
                                break Err(format!("could not finish owned stdout: {error}"))
                            }
                        }
                    }
                }
            };
            drop(process_io);
            completion.complete(result);
        })
}

fn start_input(
    mut stdin: impl Write + Send + 'static,
    bytes: Vec<u8>,
    done: impl FnOnce(Result<Vec<u8>, String>) + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("owned-stdin".to_owned())
        .spawn(move || {
            let completion = ProtocolCompletion { done: Some(done) };
            let result = stdin
                .write_all(&bytes)
                .and_then(|()| stdin.flush())
                .map(|()| Vec::new())
                .map_err(|error| format!("could not write owned stdin: {error}"));
            drop(stdin);
            completion.complete(result);
        })
}

pub(crate) fn run_process(
    program: &OsStr,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
    windows_shell: bool,
) -> ProcessOutput {
    if cfg!(windows) && windows_shell {
        return run_command(ProcessCommand::Legacy { program, args, cwd }, None, timeout);
    }
    let mut command = Command::new(program);
    command.args(args).current_dir(cwd);
    run_prepared(command, None, timeout)
}

/// The command must inherit its environment and use inspectable arguments.
/// SDK preparation satisfies this. Hidden `env_clear` or Windows `raw_arg`
/// state cannot be reconstructed by the Windows owned-spawn bridge.
pub(crate) fn run_prepared(
    command: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> ProcessOutput {
    if let Some(bytes) = input {
        if bytes.is_empty() {
            return run_interactive(command, timeout, |process_io| {
                process_io
                    .close_input()
                    .map_err(|error| format!("could not close owned stdin: {error}"))?;
                let mut output = Vec::new();
                process_io
                    .read_to_end(&mut output)
                    .map_err(|error| format!("could not read owned stdout: {error}"))?;
                Ok(output)
            });
        }
        // Buffered input must be written while stdout drains to avoid a pipe deadlock.
        return run_prepared_input(command, Some(ProcessInput::Bytes(bytes)), timeout);
    }
    run_prepared_input(command, None, timeout)
}

fn run_prepared_input(
    command: Command,
    input: Option<ProcessInput>,
    timeout: Duration,
) -> ProcessOutput {
    if command.get_current_dir().is_none() {
        return ProcessOutput {
            status: -1,
            stdout: Vec::new(),
            stderr: b"owned prepared command requires an explicit working directory".to_vec(),
            timed_out: false,
            capture_limit_hit: false,
            duration_ms: 0,
        };
    }
    run_command(ProcessCommand::Prepared(command), input, timeout)
}

fn run_command(
    command: ProcessCommand<'_>,
    input: Option<ProcessInput>,
    timeout: Duration,
) -> ProcessOutput {
    #[cfg(windows)]
    {
        windows_process::run(command, input, timeout)
    }
    #[cfg(unix)]
    {
        unix_process::run(command, input, timeout)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (command, input, timeout);
        ProcessOutput {
            status: -1,
            stdout: Vec::new(),
            stderr: b"owned subprocesses are unsupported on this platform".to_vec(),
            timed_out: false,
            capture_limit_hit: false,
            duration_ms: 0,
        }
    }
}

#[cfg(unix)]
mod unix_process {
    use super::{
        claim_output, start_input, start_protocol, ProcessCommand, ProcessInput, ProcessOutput,
        MAX_OUTPUT_BYTES,
    };
    use rustix::process::{kill_process_group, waitid, Pid, Signal, WaitId, WaitIdOptions};
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::sync::atomic::AtomicUsize;
    use std::sync::{mpsc, Arc};
    use std::thread;
    use std::time::{Duration, Instant};

    enum Event {
        Root(Result<(), String>),
        Stdout(Result<Vec<u8>, String>),
        Stderr(Result<Vec<u8>, String>),
        Stdin(Result<Vec<u8>, String>),
        Overflow,
    }

    fn terminate_group(pid: Pid) -> Result<(), String> {
        kill_process_group(pid, Signal::KILL).map_err(|error| {
            if error == rustix::io::Errno::SRCH {
                String::new()
            } else {
                format!("could not terminate owned process group: {error}")
            }
        })
    }

    fn read_stream<R: Read>(
        mut reader: R,
        budget: Arc<AtomicUsize>,
        tx: mpsc::Sender<Event>,
        stdout: bool,
    ) {
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 8192];
        let mut overflow_sent = false;
        let mut read_error = None;
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    if claim_output(&budget, read) {
                        bytes.extend_from_slice(&buffer[..read]);
                    } else if !overflow_sent {
                        overflow_sent = true;
                        let _ = tx.send(Event::Overflow);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    read_error = Some(error.to_string());
                    break;
                }
            }
        }
        let result = match read_error {
            Some(error) => Err(error),
            None => Ok(bytes),
        };
        let event = if stdout {
            Event::Stdout(result)
        } else {
            Event::Stderr(result)
        };
        let _ = tx.send(event);
    }

    fn wait_for_root(pid: Pid, tx: mpsc::Sender<Event>) {
        let result = waitid(
            WaitId::Pid(pid),
            WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
        )
        .map(|status| {
            if status.is_some_and(|status| status.exited() || status.killed()) {
                Ok(())
            } else {
                Err("owned process wait returned without an exited root".to_owned())
            }
        })
        .unwrap_or_else(|error| Err(format!("could not wait for owned process: {error}")));
        let _ = tx.send(Event::Root(result));
    }

    fn status_code(status: ExitStatus) -> i32 {
        status.code().unwrap_or(-1)
    }

    fn stop_group(pid: Pid, child: &mut Child, first_error: &mut Option<String>) {
        if let Err(error) = terminate_group(pid) {
            if !error.is_empty() && first_error.is_none() {
                *first_error = Some(error);
            }
            if let Err(kill_error) = child.kill() {
                if first_error.is_none() {
                    *first_error = Some(format!(
                        "could not terminate owned process after group cleanup failed: {kill_error}"
                    ));
                }
            }
        }
    }

    pub(super) fn run(
        source: ProcessCommand<'_>,
        input: Option<ProcessInput>,
        timeout: Duration,
    ) -> ProcessOutput {
        let started = Instant::now();
        let mut command = match source {
            ProcessCommand::Prepared(command) => command,
            ProcessCommand::Legacy { program, args, cwd } => {
                let mut command = Command::new(program);
                command.args(args).current_dir(cwd);
                command
            }
        };
        let has_input = input.is_some();
        command
            .stdin(if has_input {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                return ProcessOutput {
                    status: -1,
                    stdout: Vec::new(),
                    stderr: error.to_string().into_bytes(),
                    timed_out: false,
                    capture_limit_hit: false,
                    duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                };
            }
        };
        let pid = Pid::from_child(&child);
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return ProcessOutput {
                status: -1,
                stdout: Vec::new(),
                stderr: b"owned process stdout pipe was not created".to_vec(),
                timed_out: false,
                capture_limit_hit: false,
                duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            };
        };
        let Some(stderr) = child.stderr.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return ProcessOutput {
                status: -1,
                stdout: Vec::new(),
                stderr: b"owned process stderr pipe was not created".to_vec(),
                timed_out: false,
                capture_limit_hit: false,
                duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            };
        };
        let (tx, rx) = mpsc::channel();
        let budget = Arc::new(AtomicUsize::new(0));
        let interactive = matches!(input.as_ref(), Some(ProcessInput::Interactive(_)));
        let (stdin_thread, stdin_spawn_error, stdout) = match input {
            Some(ProcessInput::Interactive(callback)) => {
                let stdin_tx = tx.clone();
                let result = child
                    .stdin
                    .take()
                    .ok_or_else(|| "owned process stdin pipe was not created".to_owned())
                    .and_then(|stdin| {
                        start_protocol(
                            stdin,
                            stdout,
                            Arc::clone(&budget),
                            callback,
                            move |result| {
                                let _ = stdin_tx.send(Event::Stdin(result));
                            },
                        )
                        .map_err(|error| format!("could not start owned protocol worker: {error}"))
                    });
                match result {
                    Ok(handle) => (Some(handle), None, None),
                    Err(error) => (None, Some(error), None),
                }
            }
            Some(ProcessInput::Bytes(bytes)) => {
                let stdin_tx = tx.clone();
                let result = child
                    .stdin
                    .take()
                    .ok_or_else(|| "owned process stdin pipe was not created".to_owned())
                    .and_then(|stdin| {
                        start_input(stdin, bytes, move |result| {
                            let _ = stdin_tx.send(Event::Stdin(result));
                        })
                        .map_err(|error| format!("could not start owned stdin writer: {error}"))
                    });
                match result {
                    Ok(handle) => (Some(handle), None, Some(stdout)),
                    Err(error) => (None, Some(error), Some(stdout)),
                }
            }
            None => (None, None, Some(stdout)),
        };
        let stdout_thread = stdout
            .map(|stdout| {
                let stdout_tx = tx.clone();
                let stdout_budget = Arc::clone(&budget);
                thread::Builder::new()
                    .name("sidequest-stdout".to_owned())
                    .spawn(move || read_stream(stdout, stdout_budget, stdout_tx, true))
            })
            .transpose();
        let stderr_tx = tx.clone();
        let stderr_budget = Arc::clone(&budget);
        let stderr_thread = thread::Builder::new()
            .name("sidequest-stderr".to_owned())
            .spawn(move || read_stream(stderr, stderr_budget, stderr_tx, false));
        let reader_spawn_error = stdout_thread
            .as_ref()
            .err()
            .or_else(|| stderr_thread.as_ref().err())
            .map(ToString::to_string);
        let stdout_thread = stdout_thread.ok().flatten();
        let stderr_thread = stderr_thread.ok();
        let root_tx = tx.clone();
        let root_thread = thread::Builder::new()
            .name("sidequest-wait".to_owned())
            .spawn(move || wait_for_root(pid, root_tx));
        let root_spawn_error = root_thread.as_ref().err().map(ToString::to_string);
        let root_thread = root_thread.ok();
        drop(tx);

        let deadline = Instant::now() + timeout;
        let mut stdout_bytes = (interactive && stdin_thread.is_none()).then(Vec::new);
        let mut stderr_bytes = None;
        let mut root_exited = false;
        let mut status = None;
        let mut timed_out = false;
        let mut stdin_done = !has_input || stdin_spawn_error.is_some();
        let mut first_error = stdin_spawn_error
            .or(reader_spawn_error)
            .or(root_spawn_error);
        let mut capture_limit_hit = false;
        if first_error.is_some() {
            stop_group(pid, &mut child, &mut first_error);
        }

        while !root_exited || !stdin_done || stdout_bytes.is_none() || stderr_bytes.is_none() {
            let wait = deadline.saturating_duration_since(Instant::now());
            let event = if timed_out {
                rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            } else {
                rx.recv_timeout(wait)
            };
            match event {
                Ok(Event::Stdin(result)) => {
                    stdin_done = true;
                    match result {
                        Ok(bytes) => {
                            if interactive {
                                stdout_bytes = Some(bytes);
                            }
                        }
                        Err(error) => {
                            if interactive {
                                stdout_bytes = Some(Vec::new());
                            }
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                            if !root_exited {
                                stop_group(pid, &mut child, &mut first_error);
                            }
                        }
                    }
                }
                Ok(Event::Root(Ok(()))) => {
                    root_exited = true;
                    match terminate_group(pid) {
                        Ok(()) => {}
                        Err(error) if error.is_empty() => {}
                        Err(error) => {
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                            if let Err(kill_error) = child.kill() {
                                if first_error.is_none() {
                                    first_error = Some(format!(
                                        "could not terminate owned process after group cleanup failed: {kill_error}"
                                    ));
                                }
                            }
                        }
                    }
                    match child.wait() {
                        Ok(exit) => status = Some(status_code(exit)),
                        Err(error) => {
                            if first_error.is_none() {
                                first_error =
                                    Some(format!("could not reap owned process: {error}"));
                            }
                        }
                    }
                }
                Ok(Event::Root(Err(error))) => {
                    root_exited = true;
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    stop_group(pid, &mut child, &mut first_error);
                    match child.wait() {
                        Ok(exit) => status = Some(status_code(exit)),
                        Err(error) => {
                            if first_error.is_none() {
                                first_error =
                                    Some(format!("could not reap owned process: {error}"));
                            }
                        }
                    }
                }
                Ok(Event::Stdout(Ok(bytes))) => stdout_bytes = Some(bytes),
                Ok(Event::Stdout(Err(error))) => {
                    stdout_bytes = Some(Vec::new());
                    if first_error.is_none() {
                        first_error = Some(format!("could not read owned stdout: {error}"));
                    }
                    if !root_exited {
                        stop_group(pid, &mut child, &mut first_error);
                    }
                }
                Ok(Event::Stderr(Ok(bytes))) => stderr_bytes = Some(bytes),
                Ok(Event::Stderr(Err(error))) => {
                    stderr_bytes = Some(Vec::new());
                    if first_error.is_none() {
                        first_error = Some(format!("could not read owned stderr: {error}"));
                    }
                    if !root_exited {
                        stop_group(pid, &mut child, &mut first_error);
                    }
                }
                Ok(Event::Overflow) => {
                    capture_limit_hit = true;
                    if first_error.is_none() {
                        first_error = Some(format!(
                            "owned process output exceeded the {MAX_OUTPUT_BYTES}-byte limit"
                        ));
                    }
                    if !root_exited {
                        stop_group(pid, &mut child, &mut first_error);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    timed_out = true;
                    if first_error.is_none() {
                        first_error = Some("owned process timed out".to_owned());
                    }
                    if !root_exited {
                        stop_group(pid, &mut child, &mut first_error);
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if first_error.is_none() {
                        first_error = Some("owned process control channel closed early".to_owned());
                    }
                    if !root_exited {
                        stop_group(pid, &mut child, &mut first_error);
                        match child.wait() {
                            Ok(exit) => status = Some(status_code(exit)),
                            Err(error) => {
                                first_error =
                                    Some(format!("could not reap owned process: {error}"));
                            }
                        }
                        root_exited = true;
                    }
                    stdout_bytes.get_or_insert_with(Vec::new);
                    stderr_bytes.get_or_insert_with(Vec::new);
                    stdin_done = true;
                }
            }
        }

        if let Some(handle) = root_thread {
            if handle.join().is_err() && first_error.is_none() {
                first_error = Some("owned process wait thread panicked".to_owned());
            }
        }
        for handle in [stdin_thread, stdout_thread, stderr_thread]
            .into_iter()
            .flatten()
        {
            if handle.join().is_err() && first_error.is_none() {
                first_error = Some("owned process I/O worker panicked".to_owned());
            }
        }
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let stdout = stdout_bytes.unwrap_or_default();
        let mut stderr = stderr_bytes.unwrap_or_default();
        if let Some(error) = first_error {
            if has_input {
                if !stderr.is_empty() {
                    stderr.push(b'\n');
                }
                stderr.extend_from_slice(error.as_bytes());
            } else {
                stderr = error.into_bytes();
            }
            ProcessOutput {
                status: if timed_out { 124 } else { -1 },
                stdout,
                stderr,
                timed_out,
                capture_limit_hit,
                duration_ms,
            }
        } else {
            ProcessOutput {
                status: status.unwrap_or(-1),
                stdout,
                stderr,
                timed_out,
                duration_ms,
            }
        }
    }
}

#[cfg(windows)]
mod windows_process {
    use super::{
        claim_output, start_input, start_protocol, ProcessCommand, ProcessInput, ProcessOutput,
        MAX_OUTPUT_BYTES,
    };
    use std::ffi::{OsStr, OsString};
    use std::io::Read;
    use std::os::windows::io::{AsHandle, OwnedHandle};
    use std::os::windows::process::ExitStatusExt;
    use std::process::{ExitStatus, Output};
    use std::sync::atomic::AtomicUsize;
    use std::sync::{mpsc, Arc};
    use std::thread;
    use std::time::{Duration, Instant};
    use windows_spawn::{Command, DropPolicy, Job, SpawnOptions, Stdio};

    enum Event {
        Root(Result<Output, String>),
        Stdout(Result<Vec<u8>, String>),
        Stderr(Result<Vec<u8>, String>),
        Stdin(Result<Vec<u8>, String>),
        Overflow,
    }

    fn quote_windows_argument(value: &str) -> String {
        let mut quoted = String::from("\"");
        let mut backslashes = 0usize;
        for character in value.chars() {
            if character == '\\' {
                backslashes += 1;
            } else if character == '"' {
                quoted.extend(std::iter::repeat_n('\\', backslashes.saturating_mul(2) + 1));
                quoted.push('"');
                backslashes = 0;
            } else {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                quoted.push(character);
            }
        }
        quoted.extend(std::iter::repeat_n('\\', backslashes.saturating_mul(2)));
        quoted.push('"');
        quoted
    }

    fn command_line(program: &OsStr, args: &[String]) -> Result<String, String> {
        let program = program
            .to_str()
            .ok_or_else(|| "Windows process command is not valid UTF-8".to_owned())?;
        let values = std::iter::once(program)
            .chain(args.iter().map(String::as_str))
            .map(quote_windows_argument)
            .collect::<Vec<_>>();
        Ok(values.join(" "))
    }

    fn read_stream<R: Read>(
        mut reader: R,
        budget: Arc<AtomicUsize>,
        tx: mpsc::Sender<Event>,
        stdout: bool,
    ) {
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 8192];
        let mut overflow_sent = false;
        let mut read_error = None;
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    if claim_output(&budget, read) {
                        bytes.extend_from_slice(&buffer[..read]);
                    } else if !overflow_sent {
                        overflow_sent = true;
                        let _ = tx.send(Event::Overflow);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    read_error = Some(error.to_string());
                    break;
                }
            }
        }
        let result = match read_error {
            Some(error) => Err(error),
            None => Ok(bytes),
        };
        let event = if stdout {
            Event::Stdout(result)
        } else {
            Event::Stderr(result)
        };
        let _ = tx.send(event);
    }

    fn status_code(status: ExitStatus) -> i32 {
        status.code().unwrap_or(-1)
    }

    fn termination_error(job: &Job) -> Option<String> {
        job.terminate(1)
            .err()
            .map(|error| format!("could not terminate owned Windows Job: {error}"))
    }

    pub(super) fn run(
        source: ProcessCommand<'_>,
        input: Option<ProcessInput>,
        timeout: Duration,
    ) -> ProcessOutput {
        let started = Instant::now();
        let job = match Job::create() {
            Ok(job) => job,
            Err(error) => {
                return ProcessOutput {
                    status: -1,
                    stdout: Vec::new(),
                    stderr: format!("could not create owned Windows Job: {error}").into_bytes(),
                    timed_out: false,
                    capture_limit_hit: false,
                    duration_ms: 0,
                };
            }
        };
        if let Err(error) = job.set_kill_on_close(true) {
            return ProcessOutput {
                status: -1,
                stdout: Vec::new(),
                stderr: format!("could not configure owned Windows Job: {error}").into_bytes(),
                timed_out: false,
                capture_limit_hit: false,
                duration_ms: 0,
            };
        }
        let mut command = match source {
            ProcessCommand::Prepared(source) => {
                let mut command = Command::new(source.get_program());
                command.args(source.get_args());
                if let Some(cwd) = source.get_current_dir() {
                    command.current_dir(cwd);
                }
                for (key, value) in source.get_envs() {
                    match value {
                        Some(value) => {
                            command.env(key, value);
                        }
                        None => {
                            command.env_remove(key);
                        }
                    }
                }
                command
            }
            ProcessCommand::Legacy { program, args, cwd } => {
                let line = match command_line(program, args) {
                    Ok(line) => line,
                    Err(error) => {
                        return ProcessOutput {
                            status: -1,
                            stdout: Vec::new(),
                            stderr: error.into_bytes(),
                            timed_out: false,
                            capture_limit_hit: false,
                            duration_ms: 0,
                        };
                    }
                };
                let mut command = Command::new(OsString::from("cmd.exe"));
                command
                    .args(["/d", "/s", "/c"])
                    .raw_arg(format!("\"{line}\""))
                    .current_dir(cwd);
                command
            }
        };
        let has_input = input.is_some();
        command
            .stdin(if has_input {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let options = SpawnOptions::new()
            .job(&job)
            .drop_policy(DropPolicy::KillTree);
        let mut child = match command.spawn_with(options) {
            Ok(child) => child,
            Err(error) => {
                return ProcessOutput {
                    status: -1,
                    stdout: Vec::new(),
                    stderr: error.to_string().into_bytes(),
                    timed_out: false,
                    capture_limit_hit: false,
                    duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                };
            }
        };
        let _process_handle: OwnedHandle = match child.as_handle().try_clone_to_owned() {
            Ok(handle) => handle,
            Err(error) => {
                if let Some(cleanup) = termination_error(&job) {
                    return ProcessOutput {
                        status: -1,
                        stdout: Vec::new(),
                        stderr: format!(
                            "could not retain owned process handle: {error}; {cleanup}"
                        )
                        .into_bytes(),
                        timed_out: false,
                        capture_limit_hit: false,
                        duration_ms: u64::try_from(started.elapsed().as_millis())
                            .unwrap_or(u64::MAX),
                    };
                }
                let _ = child.wait_with_output();
                return ProcessOutput {
                    status: -1,
                    stdout: Vec::new(),
                    stderr: format!("could not retain owned process handle: {error}").into_bytes(),
                    timed_out: false,
                    capture_limit_hit: false,
                    duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                };
            }
        };
        let Some(stdout) = child.stdout.take() else {
            let cleanup = termination_error(&job);
            let _ = child.wait_with_output();
            return ProcessOutput {
                status: -1,
                stdout: Vec::new(),
                stderr: format!(
                    "owned process stdout pipe was not created{}",
                    cleanup
                        .map(|error| format!("; {error}"))
                        .unwrap_or_default()
                )
                .into_bytes(),
                timed_out: false,
                capture_limit_hit: false,
                duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            };
        };
        let Some(stderr) = child.stderr.take() else {
            let cleanup = termination_error(&job);
            let _ = child.wait_with_output();
            return ProcessOutput {
                status: -1,
                stdout: Vec::new(),
                stderr: format!(
                    "owned process stderr pipe was not created{}",
                    cleanup
                        .map(|error| format!("; {error}"))
                        .unwrap_or_default()
                )
                .into_bytes(),
                timed_out: false,
                capture_limit_hit: false,
                duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            };
        };

        let (tx, rx) = mpsc::channel();
        let budget = Arc::new(AtomicUsize::new(0));
        let interactive = matches!(input.as_ref(), Some(ProcessInput::Interactive(_)));
        let (stdin_thread, stdin_spawn_error, stdout) = match input {
            Some(ProcessInput::Interactive(callback)) => {
                let stdin_tx = tx.clone();
                let result = child
                    .stdin
                    .take()
                    .ok_or_else(|| "owned process stdin pipe was not created".to_owned())
                    .and_then(|stdin| {
                        start_protocol(
                            stdin,
                            stdout,
                            Arc::clone(&budget),
                            callback,
                            move |result| {
                                let _ = stdin_tx.send(Event::Stdin(result));
                            },
                        )
                        .map_err(|error| format!("could not start owned protocol worker: {error}"))
                    });
                match result {
                    Ok(handle) => (Some(handle), None, None),
                    Err(error) => (None, Some(error), None),
                }
            }
            Some(ProcessInput::Bytes(bytes)) => {
                let stdin_tx = tx.clone();
                let result = child
                    .stdin
                    .take()
                    .ok_or_else(|| "owned process stdin pipe was not created".to_owned())
                    .and_then(|stdin| {
                        start_input(stdin, bytes, move |result| {
                            let _ = stdin_tx.send(Event::Stdin(result));
                        })
                        .map_err(|error| format!("could not start owned stdin writer: {error}"))
                    });
                match result {
                    Ok(handle) => (Some(handle), None, Some(stdout)),
                    Err(error) => (None, Some(error), Some(stdout)),
                }
            }
            None => (None, None, Some(stdout)),
        };
        let stdout_thread = stdout
            .map(|stdout| {
                let tx = tx.clone();
                let budget = Arc::clone(&budget);
                thread::Builder::new()
                    .name("sidequest-stdout".to_owned())
                    .spawn(move || read_stream(stdout, budget, tx, true))
            })
            .transpose();
        let stderr_thread = {
            let tx = tx.clone();
            let budget = Arc::clone(&budget);
            thread::Builder::new()
                .name("sidequest-stderr".to_owned())
                .spawn(move || read_stream(stderr, budget, tx, false))
        };
        let reader_spawn_error = stdin_spawn_error.or_else(|| {
            stdout_thread
                .as_ref()
                .err()
                .or_else(|| stderr_thread.as_ref().err())
                .map(ToString::to_string)
        });
        let stdout_thread = stdout_thread.ok().flatten();
        let stderr_thread = stderr_thread.ok();
        if let Some(error) = reader_spawn_error {
            let cleanup = termination_error(&job);
            let wait = child.wait_with_output();
            for handle in [stdin_thread, stdout_thread, stderr_thread]
                .into_iter()
                .flatten()
            {
                let _ = handle.join();
            }
            return ProcessOutput {
                status: -1,
                stdout: Vec::new(),
                stderr: format!(
                    "could not start owned output reader: {error}{}{}",
                    cleanup
                        .map(|error| format!("; {error}"))
                        .unwrap_or_default(),
                    wait.err()
                        .map(|error| format!("; could not reap owned process: {error}"))
                        .unwrap_or_default()
                )
                .into_bytes(),
                timed_out: false,
                capture_limit_hit: false,
                duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            };
        }

        let root_tx = tx.clone();
        let root_thread = thread::Builder::new()
            .name("sidequest-wait".to_owned())
            .spawn(move || {
                let result = child
                    .wait_with_output()
                    .map_err(|error| format!("could not wait for owned process: {error}"));
                let _ = root_tx.send(Event::Root(result));
            });
        let root_spawn_error = root_thread.as_ref().err().map(ToString::to_string);
        let root_thread = root_thread.ok();
        drop(tx);

        let deadline = Instant::now() + timeout;
        let mut root_output = None;
        let mut stdout_bytes = None;
        let mut stderr_bytes = None;
        let mut timed_out = false;
        let mut stdin_done = !has_input;
        let mut first_error = root_spawn_error;
        let mut capture_limit_hit = false;
        if first_error.is_some() {
            if let Some(error) = termination_error(&job) {
                first_error = Some(format!(
                    "{}; {error}",
                    first_error.as_deref().unwrap_or_default()
                ));
            }
        }

        while root_output.is_none()
            || !stdin_done
            || stdout_bytes.is_none()
            || stderr_bytes.is_none()
        {
            let wait = deadline.saturating_duration_since(Instant::now());
            let event = if timed_out {
                rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            } else {
                rx.recv_timeout(wait)
            };
            match event {
                Ok(Event::Stdin(result)) => {
                    stdin_done = true;
                    match result {
                        Ok(bytes) => {
                            if interactive {
                                stdout_bytes = Some(bytes);
                            }
                        }
                        Err(error) => {
                            if interactive {
                                stdout_bytes = Some(Vec::new());
                            }
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                            if let Some(cleanup) = termination_error(&job) {
                                first_error = Some(format!(
                                    "{}; {cleanup}",
                                    first_error.as_deref().unwrap_or_default()
                                ));
                            }
                        }
                    }
                }
                Ok(Event::Root(Ok(output))) => root_output = Some(output),
                Ok(Event::Root(Err(error))) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    if let Some(cleanup) = termination_error(&job) {
                        if first_error.is_some() {
                            first_error = Some(format!(
                                "{}; {cleanup}",
                                first_error.as_deref().unwrap_or_default()
                            ));
                        }
                    }
                    root_output = Some(Output {
                        status: std::process::ExitStatus::from_raw(1),
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    });
                }
                Ok(Event::Stdout(Ok(bytes))) => stdout_bytes = Some(bytes),
                Ok(Event::Stdout(Err(error))) => {
                    stdout_bytes = Some(Vec::new());
                    if first_error.is_none() {
                        first_error = Some(format!("could not read owned stdout: {error}"));
                    }
                    if let Some(cleanup) = termination_error(&job) {
                        first_error = Some(format!(
                            "{}; {cleanup}",
                            first_error.as_deref().unwrap_or_default()
                        ));
                    }
                }
                Ok(Event::Stderr(Ok(bytes))) => stderr_bytes = Some(bytes),
                Ok(Event::Stderr(Err(error))) => {
                    stderr_bytes = Some(Vec::new());
                    if first_error.is_none() {
                        first_error = Some(format!("could not read owned stderr: {error}"));
                    }
                    if let Some(cleanup) = termination_error(&job) {
                        first_error = Some(format!(
                            "{}; {cleanup}",
                            first_error.as_deref().unwrap_or_default()
                        ));
                    }
                }
                Ok(Event::Overflow) => {
                    capture_limit_hit = true;
                    if first_error.is_none() {
                        first_error = Some(format!(
                            "owned process output exceeded the {MAX_OUTPUT_BYTES}-byte limit"
                        ));
                    }
                    if let Some(cleanup) = termination_error(&job) {
                        first_error = Some(format!(
                            "{}; {cleanup}",
                            first_error.as_deref().unwrap_or_default()
                        ));
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    timed_out = true;
                    if first_error.is_none() {
                        first_error = Some("owned process timed out".to_owned());
                    }
                    if let Some(cleanup) = termination_error(&job) {
                        first_error = Some(format!(
                            "{}; {cleanup}",
                            first_error.as_deref().unwrap_or_default()
                        ));
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if first_error.is_none() {
                        first_error = Some("owned process control channel closed early".to_owned());
                    }
                    root_output.get_or_insert_with(|| Output {
                        status: std::process::ExitStatus::from_raw(1),
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    });
                    stdout_bytes.get_or_insert_with(Vec::new);
                    stderr_bytes.get_or_insert_with(Vec::new);
                    stdin_done = true;
                }
            }
        }
        if let Some(handle) = root_thread {
            if handle.join().is_err() && first_error.is_none() {
                first_error = Some("owned process wait thread panicked".to_owned());
            }
        }
        for handle in [stdin_thread, stdout_thread, stderr_thread]
            .into_iter()
            .flatten()
        {
            if handle.join().is_err() && first_error.is_none() {
                first_error = Some("owned process I/O worker panicked".to_owned());
            }
        }
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let output = root_output;
        let mut stdout = stdout_bytes.unwrap_or_default();
        let mut stderr = stderr_bytes.unwrap_or_default();
        if let Some(error) = first_error.as_ref() {
            if has_input {
                if !stderr.is_empty() {
                    stderr.push(b'\n');
                }
                stderr.extend_from_slice(error.as_bytes());
            } else {
                stderr = error.as_bytes().to_vec();
            }
        } else if let Some(output) = &output {
            if output.status.code().is_none() && status_code(output.status) == -1 {
                stderr.extend_from_slice(b"owned process returned no exit code");
            }
        }
        ProcessOutput {
            status: if timed_out {
                124
            } else if first_error.is_some() {
                -1
            } else {
                output
                    .map(|output| status_code(output.status))
                    .unwrap_or(-1)
            },
            stdout: std::mem::take(&mut stdout),
            stderr,
            timed_out,
            capture_limit_hit,
            duration_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn owned_process_probe() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("owned_process_probe.cjs")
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

    fn owned_prepared_command(mode: &str) -> Result<Command, Box<dyn std::error::Error>> {
        let mut command = Command::try_from(
            gix_command::prepare("node")
                .arg(owned_process_probe())
                .arg(mode),
        )?;
        command.current_dir(env!("CARGO_MANIFEST_DIR"));
        Ok(command)
    }

    fn multi_packet_input() -> Vec<u8> {
        // gix-packetline 0.24.0 defines a 65,516-byte protocol payload maximum.
        // This workload crosses two packet boundaries, not an application cap.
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
    fn owned_prepared_input_returns_explicit_child_failure(
    ) -> Result<(), Box<dyn std::error::Error>> {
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
    fn owned_prepared_reaps_descendant_with_piped_input() -> Result<(), Box<dyn std::error::Error>>
    {
        let probe = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("sidequest_runtime_probe.cjs");
        let mut command =
            Command::try_from(gix_command::prepare("node").arg(probe).arg("descendant"))?;
        command.current_dir(env!("CARGO_MANIFEST_DIR"));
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

    fn require_packets(
        actual: Vec<Vec<u8>>,
        expected: &[&[u8]],
        label: &str,
    ) -> Result<(), String> {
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
        let helper = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("filter_contract_probe.mjs");
        let mut command = Command::try_from(
            gix_command::prepare("node")
                .arg(helper)
                .arg(format!("--receipt={}", receipt.to_string_lossy()))
                .arg("process")
                .arg("success"),
        )?;
        command.current_dir(env!("CARGO_MANIFEST_DIR"));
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
        let helper = root
            .join("tests")
            .join("support")
            .join("checkout_sdk_probe.mjs");
        let mut command = Command::try_from(
            gix_command::prepare("node")
                .arg(helper)
                .arg(&root)
                .arg("badhello-descendant"),
        )?;
        command.current_dir(&root);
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
}
