//! Checked lifecycle and capture for an owned subprocess tree.

use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

// Frozen TypeScript 0.50.4 uses a 600,000 ms ordinary-command deadline
// and a 256 MiB capture contract. Keep the accepted limits shared.
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_millis(600_000);
const MAX_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
// Measured against `hook_protocol::tests::configured_timeout_wakes_before_descendant_keeps_stdout_open`:
// normal post-timeout termination and pipe EOF drains in ~20 ms (120 ms total for a 100 ms timeout)
// and up to ~1,000 ms under 23-way parallel test contention. A 2,000 ms cleanup deadline gives 100x
// margin over uncontended drain and 2x over heavy contention while strictly bounding escaped descendants
// that keep stdio pipes open after process-group termination.
const CLEANUP_DEADLINE: Duration = Duration::from_millis(2_000);
const INCOMPLETE_CONTAINMENT_ERROR: &str =
    "owned process cleanup deadline expired with incomplete containment";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitPhase {
    Running(Instant),
    DrainingCleanup(Instant),
}

impl WaitPhase {
    fn start(now: Instant, timeout: Duration) -> Self {
        Self::Running(now + timeout)
    }

    fn begin_cleanup(&mut self, now: Instant, cleanup_deadline: Duration) {
        if matches!(self, Self::Running(_)) {
            *self = Self::DrainingCleanup(now + cleanup_deadline);
        }
    }

    fn remaining(self, now: Instant) -> Duration {
        let deadline = match self {
            Self::Running(deadline) | Self::DrainingCleanup(deadline) => deadline,
        };
        deadline.saturating_duration_since(now)
    }

    fn is_draining(self) -> bool {
        matches!(self, Self::DrainingCleanup(_))
    }
}

fn append_diagnostic(first_error: &mut Option<String>, detail: &str) {
    match first_error {
        Some(existing) => {
            existing.push_str("; ");
            existing.push_str(detail);
        }
        None => {
            *first_error = Some(detail.to_owned());
        }
    }
}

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
    Bytes {
        bytes: Vec<u8>,
        ignore_broken_pipe: bool,
    },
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
    ignore_broken_pipe: bool,
    done: impl FnOnce(Result<Vec<u8>, String>) + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("owned-stdin".to_owned())
        .spawn(move || {
            let completion = ProtocolCompletion { done: Some(done) };
            let result = match stdin.write_all(&bytes).and_then(|()| stdin.flush()) {
                Ok(()) => Ok(Vec::new()),
                Err(error) if ignore_broken_pipe && error.kind() == io::ErrorKind::BrokenPipe => {
                    Ok(Vec::new())
                }
                Err(error) => Err(format!("could not write owned stdin: {error}")),
            };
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

pub(crate) fn run_prepared_optional_input(
    command: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> ProcessOutput {
    run_prepared_with_stdin_mode(command, input, timeout, true)
}

/// The command must inherit its environment and use inspectable arguments.
/// SDK preparation satisfies this. Hidden `env_clear` or Windows `raw_arg`
/// state cannot be reconstructed by the Windows owned-spawn bridge.
pub(crate) fn run_prepared(
    command: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> ProcessOutput {
    run_prepared_with_stdin_mode(command, input, timeout, false)
}

fn run_prepared_with_stdin_mode(
    command: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
    ignore_broken_pipe: bool,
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
        return run_prepared_input(
            command,
            Some(ProcessInput::Bytes {
                bytes,
                ignore_broken_pipe,
            }),
            timeout,
        );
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
        append_diagnostic, claim_output, start_input, start_protocol, ProcessCommand, ProcessInput,
        ProcessOutput, WaitPhase, CLEANUP_DEADLINE, INCOMPLETE_CONTAINMENT_ERROR, MAX_OUTPUT_BYTES,
    };
    use rustix::event::{poll, PollFd, PollFlags};
    use rustix::io::{fcntl_setfd, FdFlags};
    use rustix::pipe::pipe;
    use rustix::process::{kill_process_group, waitid, Pid, Signal, WaitId, WaitIdOptions};
    use std::io::Read;
    use std::os::fd::{AsFd, OwnedFd};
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

    fn create_cancel_pipe() -> Option<(Arc<OwnedFd>, OwnedFd)> {
        let (read_fd, write_fd) = pipe().ok()?;
        let _ = fcntl_setfd(&read_fd, FdFlags::CLOEXEC);
        let _ = fcntl_setfd(&write_fd, FdFlags::CLOEXEC);
        Some((Arc::new(read_fd), write_fd))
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

    fn read_stream<R: Read + AsFd>(
        mut reader: R,
        cancel_fd: Option<Arc<OwnedFd>>,
        budget: Arc<AtomicUsize>,
        tx: mpsc::Sender<Event>,
        stdout: bool,
    ) {
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 8192];
        let mut overflow_sent = false;
        let mut read_error = None;
        loop {
            if let Some(cancel) = cancel_fd.as_ref() {
                let mut fds = [
                    PollFd::new(&reader, PollFlags::IN),
                    PollFd::new(cancel.as_ref(), PollFlags::IN),
                ];
                match poll(&mut fds, None) {
                    Ok(_) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(error) => {
                        read_error = Some(error.to_string());
                        break;
                    }
                }
                if !fds[1].revents().is_empty() {
                    break;
                }
                if fds[0].revents().is_empty() {
                    continue;
                }
            }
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
        run_with_cleanup_deadline(source, input, timeout, CLEANUP_DEADLINE)
    }

    pub(super) fn run_with_cleanup_deadline(
        source: ProcessCommand<'_>,
        input: Option<ProcessInput>,
        timeout: Duration,
        cleanup_deadline: Duration,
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
            Some(ProcessInput::Bytes {
                bytes,
                ignore_broken_pipe,
            }) => {
                let stdin_tx = tx.clone();
                let result = child
                    .stdin
                    .take()
                    .ok_or_else(|| "owned process stdin pipe was not created".to_owned())
                    .and_then(|stdin| {
                        start_input(stdin, bytes, ignore_broken_pipe, move |result| {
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
        let (cancel_read, mut cancel_write) = match create_cancel_pipe() {
            Some((read_fd, write_fd)) => (Some(read_fd), Some(write_fd)),
            None => (None, None),
        };
        let cancel_active = cancel_read.is_some();
        let stdout_thread = stdout
            .map(|stdout| {
                let stdout_tx = tx.clone();
                let stdout_budget = Arc::clone(&budget);
                let stdout_cancel = cancel_read.as_ref().map(Arc::clone);
                thread::Builder::new()
                    .name("sidequest-stdout".to_owned())
                    .spawn(move || {
                        read_stream(stdout, stdout_cancel, stdout_budget, stdout_tx, true)
                    })
            })
            .transpose();
        let stderr_tx = tx.clone();
        let stderr_budget = Arc::clone(&budget);
        let stderr_cancel = cancel_read.as_ref().map(Arc::clone);
        let stderr_thread = thread::Builder::new()
            .name("sidequest-stderr".to_owned())
            .spawn(move || read_stream(stderr, stderr_cancel, stderr_budget, stderr_tx, false));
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

        let mut wait_phase = WaitPhase::start(Instant::now(), timeout);
        let mut stdout_bytes = (interactive && stdin_thread.is_none()).then(Vec::new);
        let mut stderr_bytes = None;
        let mut root_exited = false;
        let mut status = None;
        let mut timed_out = false;
        let mut incomplete_containment = false;
        let mut stdin_done = !has_input || stdin_spawn_error.is_some();
        let mut first_error = stdin_spawn_error
            .or(reader_spawn_error)
            .or(root_spawn_error);
        let mut capture_limit_hit = false;
        if first_error.is_some() {
            stop_group(pid, &mut child, &mut first_error);
            wait_phase.begin_cleanup(Instant::now(), cleanup_deadline);
        }

        while !root_exited || !stdin_done || stdout_bytes.is_none() || stderr_bytes.is_none() {
            let wait = wait_phase.remaining(Instant::now());
            let event = rx.recv_timeout(wait);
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
                            wait_phase.begin_cleanup(Instant::now(), cleanup_deadline);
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
                    wait_phase.begin_cleanup(Instant::now(), cleanup_deadline);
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
                    wait_phase.begin_cleanup(Instant::now(), cleanup_deadline);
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
                    wait_phase.begin_cleanup(Instant::now(), cleanup_deadline);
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
                    wait_phase.begin_cleanup(Instant::now(), cleanup_deadline);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if wait_phase.is_draining() {
                        incomplete_containment = true;
                        cancel_write.take();
                        append_diagnostic(&mut first_error, INCOMPLETE_CONTAINMENT_ERROR);
                        break;
                    }
                    timed_out = true;
                    if first_error.is_none() {
                        first_error = Some("owned process timed out".to_owned());
                    }
                    if !root_exited {
                        stop_group(pid, &mut child, &mut first_error);
                    }
                    wait_phase.begin_cleanup(Instant::now(), cleanup_deadline);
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

        drop(cancel_write);
        if let Some(handle) = root_thread {
            if (root_exited || !incomplete_containment)
                && handle.join().is_err()
                && first_error.is_none()
            {
                first_error = Some("owned process wait thread panicked".to_owned());
            }
        }
        if let Some(handle) = stdin_thread {
            if (stdin_done || !incomplete_containment)
                && handle.join().is_err()
                && first_error.is_none()
            {
                first_error = Some("owned process I/O worker panicked".to_owned());
            }
        }
        if let Some(handle) = stdout_thread {
            if (stdout_bytes.is_some() || cancel_active || !incomplete_containment)
                && handle.join().is_err()
                && first_error.is_none()
            {
                first_error = Some("owned process I/O worker panicked".to_owned());
            }
        }
        if let Some(handle) = stderr_thread {
            if (stderr_bytes.is_some() || cancel_active || !incomplete_containment)
                && handle.join().is_err()
                && first_error.is_none()
            {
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
                capture_limit_hit,
                duration_ms,
            }
        }
    }
}

#[cfg(windows)]
mod windows_process {
    use super::{
        append_diagnostic, claim_output, start_input, start_protocol, ProcessCommand, ProcessInput,
        ProcessOutput, WaitPhase, CLEANUP_DEADLINE, INCOMPLETE_CONTAINMENT_ERROR, MAX_OUTPUT_BYTES,
    };
    use std::ffi::{OsStr, OsString};
    use std::io::Read;
    use std::os::windows::io::{AsHandle, OwnedHandle};
    use std::os::windows::process::ExitStatusExt;
    use std::path::Path;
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

    fn is_windows_batch_script(path: &Path) -> bool {
        path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
            ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
        })
    }

    fn windows_pathext_entries() -> Vec<String> {
        let raw = std::env::var_os("PATHEXT")
            .and_then(|value| value.into_string().ok())
            .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_owned());
        let mut entries: Vec<String> = raw
            .split(';')
            .map(str::trim)
            .filter(|ext| ext.starts_with('.') && ext.len() > 1)
            .map(ToOwned::to_owned)
            .collect();
        if entries.is_empty() {
            entries.extend([
                ".COM".to_owned(),
                ".EXE".to_owned(),
                ".BAT".to_owned(),
                ".CMD".to_owned(),
            ]);
        }
        entries
    }

    fn resolve_candidate_with_pathext(base: &Path, pathext: &[String]) -> Option<std::path::PathBuf> {
        if base.extension().is_some() && base.is_file() {
            return Some(base.to_path_buf());
        }
        let base_str = base.to_string_lossy();
        for ext in pathext {
            let candidate = std::path::PathBuf::from(format!("{base_str}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if base.is_file() {
            return Some(base.to_path_buf());
        }
        None
    }

    fn resolve_windows_program(program: &OsStr, cwd: &Path) -> Option<std::path::PathBuf> {
        let path = Path::new(program);
        let pathext = windows_pathext_entries();
        let has_separator = program
            .to_string_lossy()
            .chars()
            .any(|ch| ch == '\\' || ch == '/' || ch == ':');
        if has_separator {
            let candidate = if path.is_absolute() {
                path.to_path_buf()
            } else {
                cwd.join(path)
            };
            return resolve_candidate_with_pathext(&candidate, &pathext);
        }
        let path_env = std::env::var_os("PATH")?;
        for dir in std::env::split_paths(&path_env) {
            // Skip relative PATH entries so CWD cannot hijack bare tool names.
            if !dir.is_absolute() {
                continue;
            }
            let candidate = dir.join(path);
            if let Some(resolved) = resolve_candidate_with_pathext(&candidate, &pathext) {
                return Some(resolved);
            }
        }
        None
    }

    fn quote_windows_batch_argument(value: &str) -> Result<String, String> {
        if value
            .chars()
            .any(|ch| matches!(ch, '"' | '%' | '\0' | '\r' | '\n'))
        {
            return Err(
                "Windows batch command argument contains unsafe shell metacharacter".to_owned(),
            );
        }
        Ok(format!("\"{value}\""))
    }

    fn batch_command_line(batch_program: &Path, args: &[String]) -> Result<String, String> {
        let program = batch_program
            .to_str()
            .ok_or_else(|| "Windows batch command path is not valid UTF-8".to_owned())?;
        let mut values = Vec::with_capacity(args.len() + 1);
        values.push(quote_windows_batch_argument(program)?);
        for arg in args {
            values.push(quote_windows_batch_argument(arg)?);
        }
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
                if let Some(resolved) = resolve_windows_program(program, cwd) {
                    if is_windows_batch_script(&resolved) {
                        let line = match batch_command_line(&resolved, args) {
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
                    } else {
                        let mut command = Command::new(resolved);
                        command.args(args).current_dir(cwd);
                        command
                    }
                } else {
                    let mut command = Command::new(program);
                    command.args(args).current_dir(cwd);
                    command
                }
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
            Some(ProcessInput::Bytes {
                bytes,
                ignore_broken_pipe,
            }) => {
                let stdin_tx = tx.clone();
                let result = child
                    .stdin
                    .take()
                    .ok_or_else(|| "owned process stdin pipe was not created".to_owned())
                    .and_then(|stdin| {
                        start_input(stdin, bytes, ignore_broken_pipe, move |result| {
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

        let mut wait_phase = WaitPhase::start(Instant::now(), timeout);
        let mut root_output = None;
        let mut stdout_bytes = None;
        let mut stderr_bytes = None;
        let mut timed_out = false;
        let mut incomplete_containment = false;
        let mut stdin_done = !has_input;
        let mut first_error = root_spawn_error;
        let mut capture_limit_hit = false;
        if first_error.is_some() {
            if let Some(error) = termination_error(&job) {
                append_diagnostic(&mut first_error, &error);
            }
            wait_phase.begin_cleanup(Instant::now(), CLEANUP_DEADLINE);
        }

        while root_output.is_none()
            || !stdin_done
            || stdout_bytes.is_none()
            || stderr_bytes.is_none()
        {
            let wait = wait_phase.remaining(Instant::now());
            let event = rx.recv_timeout(wait);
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
                                append_diagnostic(&mut first_error, &cleanup);
                            }
                            wait_phase.begin_cleanup(Instant::now(), CLEANUP_DEADLINE);
                        }
                    }
                }
                Ok(Event::Root(Ok(output))) => root_output = Some(output),
                Ok(Event::Root(Err(error))) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    if let Some(cleanup) = termination_error(&job) {
                        append_diagnostic(&mut first_error, &cleanup);
                    }
                    wait_phase.begin_cleanup(Instant::now(), CLEANUP_DEADLINE);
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
                        append_diagnostic(&mut first_error, &cleanup);
                    }
                    wait_phase.begin_cleanup(Instant::now(), CLEANUP_DEADLINE);
                }
                Ok(Event::Stderr(Ok(bytes))) => stderr_bytes = Some(bytes),
                Ok(Event::Stderr(Err(error))) => {
                    stderr_bytes = Some(Vec::new());
                    if first_error.is_none() {
                        first_error = Some(format!("could not read owned stderr: {error}"));
                    }
                    if let Some(cleanup) = termination_error(&job) {
                        append_diagnostic(&mut first_error, &cleanup);
                    }
                    wait_phase.begin_cleanup(Instant::now(), CLEANUP_DEADLINE);
                }
                Ok(Event::Overflow) => {
                    capture_limit_hit = true;
                    if first_error.is_none() {
                        first_error = Some(format!(
                            "owned process output exceeded the {MAX_OUTPUT_BYTES}-byte limit"
                        ));
                    }
                    if let Some(cleanup) = termination_error(&job) {
                        append_diagnostic(&mut first_error, &cleanup);
                    }
                    wait_phase.begin_cleanup(Instant::now(), CLEANUP_DEADLINE);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if wait_phase.is_draining() {
                        incomplete_containment = true;
                        append_diagnostic(&mut first_error, INCOMPLETE_CONTAINMENT_ERROR);
                        break;
                    }
                    timed_out = true;
                    if first_error.is_none() {
                        first_error = Some("owned process timed out".to_owned());
                    }
                    if let Some(cleanup) = termination_error(&job) {
                        append_diagnostic(&mut first_error, &cleanup);
                    }
                    wait_phase.begin_cleanup(Instant::now(), CLEANUP_DEADLINE);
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
            if (root_output.is_some() || !incomplete_containment)
                && handle.join().is_err()
                && first_error.is_none()
            {
                first_error = Some("owned process wait thread panicked".to_owned());
            }
        }
        if let Some(handle) = stdin_thread {
            if (stdin_done || !incomplete_containment)
                && handle.join().is_err()
                && first_error.is_none()
            {
                first_error = Some("owned process I/O worker panicked".to_owned());
            }
        }
        if let Some(handle) = stdout_thread {
            if (stdout_bytes.is_some() || !incomplete_containment)
                && handle.join().is_err()
                && first_error.is_none()
            {
                first_error = Some("owned process I/O worker panicked".to_owned());
            }
        }
        if let Some(handle) = stderr_thread {
            if (stderr_bytes.is_some() || !incomplete_containment)
                && handle.join().is_err()
                && first_error.is_none()
            {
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

    fn process_probe() -> &'static Path {
        soda_test_support::process_probe_binary()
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
        let mut command =
            Command::try_from(gix_command::prepare(process_probe()).arg("owned").arg(mode))?;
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
        let mut command = Command::try_from(
            gix_command::prepare(process_probe())
                .arg("sidequest")
                .arg("descendant"),
        )?;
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
        let mut command = Command::try_from(
            gix_command::prepare(process_probe())
                .arg("filter-contract")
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
        let mut command = Command::try_from(
            gix_command::prepare(process_probe())
                .arg("checkout-sdk")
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

        // Subsequent begin_cleanup calls must not extend the active cleanup deadline.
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
        let command =
            prepare_command(gix_command::prepare("/bin/sh").arg("-c").arg(script), &root)?;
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
        let dir = std::env::temp_dir().join(format!(
            "soda-owned-proc-sec-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir)?;
        let marker = dir.join("pwned.txt");
        let shim = dir.join("echo-arg.cmd");
        std::fs::write(&shim, "@echo off\r\necho %~1\r\n")?;

        // Safe batch argument runs cleanly through the .cmd shim.
        let ok = run_process(
            shim.as_os_str(),
            &["safe-value".to_owned()],
            &dir,
            DEFAULT_TIMEOUT,
            true,
        );
        assert_eq!(ok.status, 0, "stderr: {}", String::from_utf8_lossy(&ok.stderr));
        assert!(String::from_utf8_lossy(&ok.stdout).contains("safe-value"));

        // Batch quote-breakout and percent expansion payloads must be rejected before cmd.exe runs.
        for payload in [
            format!(r#"x"&echo pwned>"{}"&"#, marker.display()),
            "%OS%".to_owned(),
            "line1\nline2".to_owned(),
        ] {
            let blocked = run_process(
                shim.as_os_str(),
                &[payload.clone()],
                &dir,
                DEFAULT_TIMEOUT,
                true,
            );
            assert_eq!(blocked.status, -1, "expected batch payload {payload:?} to be rejected");
            assert!(!marker.exists(), "batch payload executed command: {payload:?}");
        }

        // Native .exe runs directly without cmd.exe even when windows_shell is true.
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
}
