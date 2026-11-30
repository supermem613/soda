use std::borrow::Cow;
use std::cell::RefCell;
use std::io::{self, IsTerminal, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

// Match the TypeScript progress renderer's established visual cadence.
const FRAME_INTERVAL: Duration = Duration::from_millis(80);
const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

#[derive(Clone)]
enum EventKind {
    Phase(&'static str),
    Detail(String),
}

impl EventKind {
    fn as_str(&self) -> &str {
        match self {
            Self::Phase(message) => message,
            Self::Detail(message) => message.as_str(),
        }
    }
}

#[derive(Clone)]
struct Event {
    command: String,
    message: EventKind,
}

struct Sink {
    command: String,
    sender: Sender<Event>,
}

thread_local! {
    static SINK: RefCell<Option<Sink>> = const { RefCell::new(None) };
}

struct SinkGuard(Option<Sink>);

impl SinkGuard {
    fn install(command: &str, sender: Sender<Event>) -> Self {
        Self(SINK.replace(Some(Sink {
            command: command.to_owned(),
            sender,
        })))
    }
}

impl Drop for SinkGuard {
    fn drop(&mut self) {
        SINK.set(self.0.take());
    }
}

pub(crate) fn phase(message: &'static str) {
    emit(EventKind::Phase(message));
}

pub(crate) fn detail(message: impl Into<Cow<'static, str>>) {
    let text = message.into().into_owned();
    if text.is_empty() {
        return;
    }
    emit(EventKind::Detail(text));
}

fn emit(message: EventKind) {
    SINK.with_borrow(|sink| {
        if let Some(sink) = sink {
            // The joined renderer reports any I/O failure to the CLI.
            let _ = sink.sender.send(Event {
                command: sink.command.clone(),
                message,
            });
        }
    });
}

pub(crate) fn terminal<T>(command: &str, run: impl FnOnce() -> T) -> T {
    let stderr = io::stderr();
    if !stderr.is_terminal() {
        return run();
    }
    let Ok((columns, _)) = crossterm::terminal::size() else {
        return run();
    };
    with_writer(command, stderr, usize::from(columns), run)
}

fn with_writer<T, W: Write + Send>(
    command: &str,
    writer: W,
    columns: usize,
    run: impl FnOnce() -> T,
) -> T {
    thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        let Ok(worker) = thread::Builder::new()
            .spawn_scoped(scope, move || render_events(receiver, writer, columns))
        else {
            return run();
        };
        let guard = SinkGuard::install(command, sender);
        let output = run();
        drop(guard);
        // Progress rendering is best-effort: a terminal/stderr error must never
        // discard or overwrite the committed command output or exit code.
        let _ = worker.join();
        output
    })
}

fn render_events(receiver: Receiver<Event>, writer: impl Write, columns: usize) {
    let mut renderer = Renderer::new(writer, columns);
    loop {
        match receiver.recv_timeout(FRAME_INTERVAL) {
            Ok(event) => {
                renderer.current = Some(event);
                if renderer.tick().is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if renderer.tick().is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = renderer.finish();
                return;
            }
        }
    }
}

struct Renderer<W> {
    writer: W,
    columns: usize,
    current: Option<Event>,
    frame: usize,
}

impl<W: Write> Renderer<W> {
    fn new(writer: W, columns: usize) -> Self {
        Self {
            writer,
            columns,
            current: None,
            frame: 0,
        }
    }

    fn tick(&mut self) -> io::Result<()> {
        let Some(event) = self.current.as_ref() else {
            return Ok(());
        };
        let command = if event.command == "sd" {
            "sd".to_owned()
        } else {
            format!("sd {}", event.command)
        };
        let mut line = format!(
            "{} {} · {}",
            FRAMES[self.frame],
            command,
            event.message.as_str()
        );
        // Leave the final column free so redraws cannot wrap onto another row.
        let width = self.columns.saturating_sub(1);
        if line.chars().count() > width {
            line = line.chars().take(width.saturating_sub(1)).collect();
            if width > 0 {
                line.push('…');
            }
        }
        write!(self.writer, "\r\x1b[2K{line}")?;
        self.writer.flush()?;
        self.frame = (self.frame + 1) % FRAMES.len();
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        if self.current.take().is_some() {
            self.writer.write_all(b"\n")?;
            self.writer.flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn capture<T>(command: &'static str, run: impl FnOnce() -> T) -> (T, Vec<&'static str>) {
    let (sender, receiver) = mpsc::channel();
    let guard = SinkGuard::install(command, sender);
    let output = run();
    drop(guard);
    (
        output,
        receiver
            .into_iter()
            .filter_map(|event| match event.message {
                EventKind::Phase(message) => Some(message),
                EventKind::Detail(_) => None,
            })
            .collect(),
    )
}

#[cfg(test)]
pub(crate) fn capture_details<T>(
    command: &'static str,
    run: impl FnOnce() -> T,
) -> (T, Vec<String>) {
    let (sender, receiver) = mpsc::channel();
    let guard = SinkGuard::install(command, sender);
    let output = run();
    drop(guard);
    (
        output,
        receiver
            .into_iter()
            .filter_map(|event| match event.message {
                EventKind::Detail(message) => Some(message),
                EventKind::Phase(_) => None,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_worker_animates_while_the_command_is_blocked() -> io::Result<()> {
        struct Frames {
            sender: Sender<Vec<u8>>,
            line: Vec<u8>,
        }

        impl Write for Frames {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.line.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                self.sender
                    .send(std::mem::take(&mut self.line))
                    .map_err(|error| io::Error::other(error.to_string()))
            }
        }

        let (sender, receiver) = mpsc::channel();
        // Windows baseline: 20 redraw intervals measured 92.9-95.3 ms.
        // This test-only deadline tolerates scheduling delays but bounds a stalled test.
        let deadline = Duration::from_secs(60);
        let frames = Frames {
            sender,
            line: Vec::new(),
        };
        let (first, second) = with_writer("clone", frames, 80, || {
            phase("Cloning repository");
            let first = receiver.recv_timeout(deadline).map_err(io::Error::other)?;
            let second = receiver.recv_timeout(deadline).map_err(io::Error::other)?;
            Ok::<_, io::Error>((first, second))
        })?;
        assert_eq!(
            (first.as_slice(), second.as_slice()),
            (
                "\r\x1b[2K⠋ sd clone · Cloning repository".as_bytes(),
                "\r\x1b[2K⠙ sd clone · Cloning repository".as_bytes()
            )
        );
        Ok(())
    }

    #[test]
    fn progress_redraws_without_new_events_and_finishes_the_line() -> io::Result<()> {
        let mut bytes = Vec::new();
        let mut renderer = Renderer::new(&mut bytes, 80);
        renderer.current = Some(Event {
            command: "clone".to_owned(),
            message: EventKind::Phase("Cloning repository"),
        });
        renderer.tick()?;
        renderer.tick()?;
        renderer.finish()?;
        assert_eq!(
            String::from_utf8(bytes).expect("UTF-8 progress"),
            "\r\x1b[2K⠋ sd clone · Cloning repository\r\x1b[2K⠙ sd clone · Cloning repository\n"
        );
        Ok(())
    }

    #[test]
    fn progress_does_not_duplicate_the_program_name() -> io::Result<()> {
        let mut bytes = Vec::new();
        let mut renderer = Renderer::new(&mut bytes, 80);
        renderer.current = Some(Event {
            command: "sd".to_owned(),
            message: EventKind::Phase("Comparing local and remote history"),
        });
        renderer.tick()?;
        renderer.finish()?;
        assert_eq!(
            String::from_utf8(bytes).expect("UTF-8 progress"),
            "\r\x1b[2K⠋ sd · Comparing local and remote history\n"
        );
        Ok(())
    }

    #[test]
    fn progress_worker_keeps_sync_label_and_preserves_command_result() -> io::Result<()> {
        let mut bytes = Vec::new();
        let output = with_writer("sync", &mut bytes, 80, || {
            phase("Fetching remote changes");
            phase("Pushing local changes");
            42
        });
        let text = String::from_utf8(bytes).map_err(io::Error::other)?;
        assert_eq!(output, 42);
        assert!(text.contains("sd sync · Fetching remote changes"));
        assert!(text.contains("sd sync · Pushing local changes"));
        assert!(text.ends_with('\n'));
        Ok(())
    }

    #[test]
    fn progress_worker_finishes_before_returning_a_command_failure() -> io::Result<()> {
        let mut bytes = Vec::new();
        let output = with_writer("push", &mut bytes, 80, || {
            phase("Running pre-push hooks");
            Err::<(), _>("hook refused")
        });
        let text = String::from_utf8(bytes).map_err(io::Error::other)?;
        assert_eq!(output, Err("hook refused"));
        assert!(text.contains("sd push · Running pre-push hooks"));
        assert!(text.ends_with('\n'));
        Ok(())
    }

    #[test]
    fn progress_fits_the_terminal_without_splitting_unicode() -> io::Result<()> {
        let mut bytes = Vec::new();
        let mut renderer = Renderer::new(&mut bytes, 16);
        renderer.current = Some(Event {
            command: "clone".to_owned(),
            message: EventKind::Phase("Cloning repository"),
        });
        renderer.tick()?;
        renderer.finish()?;
        assert_eq!(
            String::from_utf8(bytes).expect("UTF-8 progress"),
            "\r\x1b[2K⠋ sd clone · C…\n"
        );
        Ok(())
    }

    #[test]
    fn progress_renders_dynamic_details_without_polluting_phase_capture() -> io::Result<()> {
        let mut bytes = Vec::new();
        with_writer("clone", &mut bytes, 80, || {
            phase("Cloning repository");
            detail("Receiving objects 42/100 (1.5 MB)");
        });
        let rendered = String::from_utf8(bytes).map_err(io::Error::other)?;
        assert!(rendered.contains("sd clone · Receiving objects 42/100 (1.5 MB)"));

        let (_, phases) = capture("clone", || {
            phase("Cloning repository");
            detail("remote: Found 10 objects to send.");
            phase("Initializing workspace");
        });
        assert_eq!(phases, ["Cloning repository", "Initializing workspace"]);

        let (_, details) = capture_details("clone", || {
            phase("Cloning repository");
            detail("remote: Found 10 objects to send.");
            detail("Receiving objects 10/10 (4 KB)");
        });
        assert_eq!(
            details,
            [
                "remote: Found 10 objects to send.",
                "Receiving objects 10/10 (4 KB)",
            ]
        );
        Ok(())
    }

    #[test]
    fn progress_restores_the_outer_scope() {
        let (inner, outer) = capture("sync", || {
            phase("Fetching remote changes");
            let (_, inner) = capture("pull", || phase("Updating worktree"));
            phase("Pushing local changes");
            inner
        });
        assert_eq!(
            (inner, outer),
            (
                vec!["Updating worktree"],
                vec!["Fetching remote changes", "Pushing local changes"]
            )
        );
    }

    #[test]
    fn progress_ignores_renderer_io_failure_and_preserves_command_output() {
        struct Refused;

        impl Write for Refused {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "fixture"))
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "fixture"))
            }
        }

        let output = with_writer("pull", Refused, 80, || {
            phase("Fetching remote changes");
            42
        });
        assert_eq!(output, 42);
    }
}
