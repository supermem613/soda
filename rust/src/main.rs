use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;

use serde_json::{Map, Value};
use soda_rs::{output_to_stderr, render};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.as_slice(), [command, worker, ..] if command == "vdiff" && worker == "--__vdiff-worker")
    {
        let mut ready_path = None;
        let mut history_depth = None;
        let mut source_args = Vec::new();
        let mut capture_path = None;
        let mut index = 2;
        while index < args.len() {
            match args[index].as_str() {
                "--__ready-file" if ready_path.is_none() => {
                    index += 1;
                    let Some(path) = args.get(index) else {
                        eprintln!("sd vdiff worker: missing ready file path");
                        return ExitCode::from(1);
                    };
                    ready_path = Some(std::path::PathBuf::from(path));
                }
                "--__history-depth" => {
                    index += 1;
                    let Some(depth) = args
                        .get(index)
                        .and_then(|value| value.parse::<usize>().ok())
                    else {
                        eprintln!("sd vdiff worker: invalid history depth");
                        return ExitCode::from(1);
                    };
                    history_depth = Some(depth);
                }
                "--__source-arg" => {
                    index += 1;
                    let Some(argument) = args.get(index) else {
                        eprintln!("sd vdiff worker: missing source argument");
                        return ExitCode::from(1);
                    };
                    source_args.push(argument.clone());
                }
                "--__capture-file" if capture_path.is_none() => {
                    index += 1;
                    let Some(path) = args.get(index) else {
                        eprintln!("sd vdiff worker: missing capture file path");
                        return ExitCode::from(1);
                    };
                    capture_path = Some(std::path::PathBuf::from(path));
                }
                argument => {
                    eprintln!("sd vdiff worker: unsupported private argument {argument}");
                    return ExitCode::from(1);
                }
            }
            index += 1;
        }
        let mode = match (history_depth, source_args.is_empty(), capture_path) {
            (Some(depth), true, None) => {
                soda_rs::review_vdiff_worker::ReviewVdiffWorkerMode::History { depth }
            }
            (None, false, None) => {
                soda_rs::review_vdiff_worker::ReviewVdiffWorkerMode::Source { args: source_args }
            }
            (None, true, Some(path)) => {
                soda_rs::review_vdiff_worker::ReviewVdiffWorkerMode::Captured { path }
            }
            (None, true, None) => soda_rs::review_vdiff_worker::ReviewVdiffWorkerMode::WorkingTree,
            _ => {
                eprintln!(
                    "sd vdiff worker: history, source, and capture arguments cannot be combined"
                );
                return ExitCode::from(1);
            }
        };
        return run_vdiff_worker(ready_path, mode);
    }
    if args
        .iter()
        .take_while(|argument| argument.as_str() != "--")
        .any(|argument| argument == "-h")
    {
        let write_to_stderr = output_to_stderr(&args);
        return write_cli_output(render(args), write_to_stderr);
    }
    if args.first().is_some_and(|command| command == "vdiff")
        && !soda_rs::review_vdiff::is_static_export_request(&args[1..])
        && args[1..].iter().any(|argument| argument == "-i")
    {
        return run_vdiff_stdin(&args[1..]);
    }
    if args.first().is_some_and(|command| command == "tdiff") {
        return run_tdiff(&args[1..]);
    }
    if matches!(args.as_slice(), [command, subcommand] if command == "review" && subcommand == "mcp")
    {
        return run_review_mcp();
    }

    fn run_vdiff_worker(
        ready_path: Option<std::path::PathBuf>,
        mode: soda_rs::review_vdiff_worker::ReviewVdiffWorkerMode,
    ) -> ExitCode {
        let working_dir = match std::env::current_dir() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("sd vdiff worker: cannot determine the working directory: {error}");
                return ExitCode::from(1);
            }
        };
        if let Err(error) = soda_rs::review_vdiff_worker::run(
            &working_dir,
            &mut io::stdout().lock(),
            ready_path.as_deref(),
            mode,
        ) {
            eprintln!("sd vdiff worker: {error}");
            return ExitCode::from(1);
        }
        ExitCode::SUCCESS
    }

    let write_to_stderr = output_to_stderr(&args);
    match soda_rs::render_with_progress(args) {
        Ok(output) => write_cli_output(output, write_to_stderr),
        Err(error) => write_output(soda_rs::CliOutput {
            stdout: String::new(),
            stderr: format!("soda: could not display progress: {error}\n"),
            exit_code: 1,
        }),
    }
}

fn run_vdiff_stdin(args: &[String]) -> ExitCode {
    let working_dir = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("sd vdiff: cannot determine the working directory: {error}");
            return ExitCode::from(1);
        }
    };
    let mut text = String::new();
    if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
        eprintln!("sd vdiff: cannot read stdin: {error}");
        return ExitCode::from(1);
    }
    write_output(soda_rs::render_vdiff_at(&working_dir, args, Some(&text)))
}

fn run_tdiff(args: &[String]) -> ExitCode {
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        let working_dir = match std::env::current_dir() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("sd tdiff: cannot determine the working directory: {error}");
                return ExitCode::from(1);
            }
        };
        let stdin_text = if args.iter().any(|argument| argument == "-i") {
            let mut text = String::new();
            if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
                eprintln!("sd tdiff: cannot read stdin: {error}");
                return ExitCode::from(1);
            }
            Some(text)
        } else {
            None
        };
        return match soda_rs::review_tdiff_interactive::run(
            args,
            &working_dir,
            stdin_text.as_deref(),
        ) {
            Ok(outcome) => {
                if let Some(message) = outcome.message() {
                    eprintln!("{message}");
                }
                ExitCode::from(outcome.exit_code())
            }
            Err(error) => {
                eprintln!("{error}");
                ExitCode::from(1)
            }
        };
    }
    let working_dir = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("sd tdiff: cannot determine the working directory: {error}");
            return ExitCode::from(1);
        }
    };
    let stdin_text = if args.iter().any(|argument| argument == "-i") {
        let mut text = String::new();
        if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
            eprintln!("sd tdiff: cannot read stdin: {error}");
            return ExitCode::from(1);
        }
        Some(text)
    } else {
        None
    };
    write_output(soda_rs::render_tdiff_at(
        &working_dir,
        args,
        stdin_text.as_deref(),
    ))
}

fn run_review_mcp() -> ExitCode {
    let repo_root = match std::env::current_dir() {
        Ok(path) => path,
        Err(_) => return write_output(render(["review", "mcp"])),
    };
    match soda_rs::review_sessions::is_workspace_initialized(&repo_root) {
        Ok(true) => {}
        Ok(false) | Err(_) => return write_output(render(["review", "mcp"])),
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut runner =
        |verb: &str, target: Option<&str>, options: &Map<String, Value>| -> Result<Value, String> {
            let args = review_command_args(verb, target, options)?;
            soda_rs::review_command::run(&args, &repo_root).map_err(|error| match error {
                soda_rs::review_command::ReviewCommandError::Invalid(message)
                | soda_rs::review_command::ReviewCommandError::Failed(message) => message,
                soda_rs::review_command::ReviewCommandError::InvalidSubcommand {
                    message, ..
                } => message,
            })
        };
    match soda_rs::review_mcp::run_review_mcp_stdio(stdin.lock(), stdout.lock(), &mut runner) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("sd review mcp: {error}");
            ExitCode::from(1)
        }
    }
}

fn review_command_args(
    verb: &str,
    target: Option<&str>,
    options: &Map<String, Value>,
) -> Result<Vec<String>, String> {
    let mut args = vec![verb.to_owned()];
    if let Some(target) = target {
        args.push(target.to_owned());
    }
    for (name, value) in options {
        let option = match name.as_str() {
            "thread" | "body" | "rev" => continue,
            "sessionId" => "--session",
            "file" => "--file",
            "patch" => {
                if value != &Value::Bool(true) {
                    continue;
                }
                "--patch"
            }
            "session" => "--session",
            "state" => "--state",
            "message" => "--message",
            "ifMatch" => "--if-match",
            "actor" => "--actor",
            "line" => "--line",
            "hunk" => "--hunk",
            _ => return Err(format!("unsupported review option '{name}'")),
        };
        args.push(option.to_owned());
        if option != "--patch" {
            args.push(review_option_value(value));
        }
    }
    Ok(args)
}

fn review_option_value(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(values) => values
            .iter()
            .map(|value| match value {
                Value::Null => String::new(),
                _ => review_option_value(value),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

fn write_output(output: soda_rs::CliOutput) -> ExitCode {
    write_cli_output(output, false)
}

fn write_cli_output(output: soda_rs::CliOutput, write_to_stderr: bool) -> ExitCode {
    let exit_code = output.exit_code;
    let mut stderr = io::stderr().lock();
    if stderr.write_all(output.stderr.as_bytes()).is_err() {
        return ExitCode::from(1);
    }
    let stdout_write = if write_to_stderr {
        stderr.write_all(output.stdout.as_bytes())
    } else {
        io::stdout().lock().write_all(output.stdout.as_bytes())
    };
    match stdout_write {
        Ok(()) => ExitCode::from(exit_code),
        Err(_) => ExitCode::from(1),
    }
}
