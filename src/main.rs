use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;

use soda_rs::{output_to_stderr, render};

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut args = Vec::new();
    let mut explicit_home = None;
    let mut index = 0;
    while index < raw_args.len() {
        match raw_args[index].as_str() {
            "--home" => {
                index += 1;
                let Some(home) = raw_args.get(index) else {
                    return write_cli_diagnostic("sd: missing --home path", 2);
                };
                explicit_home = Some(std::path::PathBuf::from(home));
            }
            _ => args.push(raw_args[index].clone()),
        }
        index += 1;
    }
    soda_rs::config::set_explicit_home_dir(explicit_home);
    if matches!(args.as_slice(), [command, worker, ..] if command == "vdiff" && worker == "--__native-vdiff-worker")
    {
        let mut ready_path = None;
        let mut capture_path = None;
        let mut source_args = Vec::new();
        let mut index = 2;
        while index < args.len() {
            match args[index].as_str() {
                "--__ready-file" if ready_path.is_none() => {
                    index += 1;
                    let Some(path) = args.get(index) else {
                        return write_cli_diagnostic(
                            "sd vdiff native worker: missing ready file path",
                            1,
                        );
                    };
                    ready_path = Some(std::path::PathBuf::from(path));
                }
                "--__capture-file" if capture_path.is_none() => {
                    index += 1;
                    let Some(path) = args.get(index) else {
                        return write_cli_diagnostic(
                            "sd vdiff native worker: missing capture file path",
                            1,
                        );
                    };
                    capture_path = Some(std::path::PathBuf::from(path));
                }
                "--__source-arg" => {
                    index += 1;
                    let Some(argument) = args.get(index) else {
                        return write_cli_diagnostic(
                            "sd vdiff native worker: missing source argument",
                            1,
                        );
                    };
                    source_args.push(argument.clone());
                }
                argument => {
                    return write_cli_diagnostic(
                        format!("sd vdiff native worker: unsupported private argument {argument}"),
                        1,
                    );
                }
            }
            index += 1;
        }
        let Some(ready_path) = ready_path else {
            return write_cli_diagnostic("sd vdiff native worker: missing ready file path", 1);
        };
        let working_dir = match std::env::current_dir() {
            Ok(path) => path,
            Err(error) => {
                return write_cli_diagnostic(
                    format!(
                        "sd vdiff native worker: cannot determine the working directory: {error}"
                    ),
                    1,
                );
            }
        };
        if let Err(error) = soda_rs::run_native_vdiff_worker(
            &working_dir,
            &source_args,
            &ready_path,
            capture_path.as_deref(),
        ) {
            return write_cli_diagnostic(format!("sd vdiff native worker: {error}"), 1);
        }
        return ExitCode::SUCCESS;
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
        && soda_rs::review_tdiff::stdin_mode_requested(&args[1..])
    {
        return run_vdiff_stdin(&args[1..]);
    }
    if args.first().is_some_and(|command| command == "tdiff") {
        return run_tdiff(&args[1..]);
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
            return write_cli_diagnostic(
                format!("sd vdiff: cannot determine the working directory: {error}"),
                1,
            );
        }
    };
    let mut text = String::new();
    if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
        return write_cli_diagnostic(format!("sd vdiff: cannot read stdin: {error}"), 1);
    }
    write_output(soda_rs::render_vdiff_at(&working_dir, args, Some(&text)))
}

fn run_tdiff(args: &[String]) -> ExitCode {
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        let working_dir = match std::env::current_dir() {
            Ok(path) => path,
            Err(error) => {
                return write_cli_diagnostic(
                    format!("sd tdiff: cannot determine the working directory: {error}"),
                    1,
                );
            }
        };
        let stdin_text = if soda_rs::review_tdiff::stdin_mode_requested(args) {
            let mut text = String::new();
            if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
                return write_cli_diagnostic(format!("sd tdiff: cannot read stdin: {error}"), 1);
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
                let exit_code = outcome.exit_code();
                if let Some(message) = outcome.message() {
                    write_cli_diagnostic(message, exit_code)
                } else {
                    ExitCode::from(exit_code)
                }
            }
            Err(error) => write_cli_diagnostic(error, 1),
        };
    }
    let working_dir = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            return write_cli_diagnostic(
                format!("sd tdiff: cannot determine the working directory: {error}"),
                1,
            );
        }
    };
    let stdin_text = if soda_rs::review_tdiff::stdin_mode_requested(args) {
        let mut text = String::new();
        if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
            return write_cli_diagnostic(format!("sd tdiff: cannot read stdin: {error}"), 1);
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

fn write_output(output: soda_rs::CliOutput) -> ExitCode {
    write_cli_output(output, false)
}

fn write_cli_diagnostic(message: impl Into<String>, exit_code: u8) -> ExitCode {
    let mut stderr = message.into();
    stderr.push('\n');
    write_output(soda_rs::CliOutput {
        stdout: String::new(),
        stderr,
        exit_code,
    })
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
