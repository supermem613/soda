use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use soda_rs::{output_to_stderr, render, CliOutput};

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let (args, cli_config) = match soda_rs::extract_global_config_overrides(&raw_args) {
        Ok(parsed) => parsed,
        Err(message) => return write_cli_diagnostic(format!("sd: {message}"), 2),
    };
    soda_rs::config::set_explicit_cli_config(cli_config);
    // The vdiff launcher starts this private worker. It takes named fields, not switches.
    if args
        .first()
        .is_some_and(|command| command == "native-vdiff-worker")
    {
        #[cfg(not(windows))]
        {
            return write_cli_diagnostic("sd vdiff native worker is only supported on Windows", 1);
        }
        #[cfg(windows)]
        {
            let mut ready_path = None;
            let mut capture_path = None;
            let mut source_args = Vec::new();
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "ready-file" if ready_path.is_none() => {
                        index += 1;
                        let Some(path) = args.get(index) else {
                            return write_cli_diagnostic(
                                "sd vdiff native worker: missing ready file path",
                                1,
                            );
                        };
                        ready_path = Some(std::path::PathBuf::from(path));
                    }
                    "capture-file" if capture_path.is_none() => {
                        index += 1;
                        let Some(path) = args.get(index) else {
                            return write_cli_diagnostic(
                                "sd vdiff native worker: missing capture file path",
                                1,
                            );
                        };
                        capture_path = Some(std::path::PathBuf::from(path));
                    }
                    "source-arg" => {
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
                            format!(
                                "sd vdiff native worker: unsupported private argument {argument}"
                            ),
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
    }
    if args
        .iter()
        .take_while(|argument| argument.as_str() != "--")
        .any(|argument| argument == "-h")
    {
        let write_to_stderr = output_to_stderr(&args);
        return write_cli_output(render(args), write_to_stderr);
    }
    let review_args = soda_rs::args_without_capture_flags(&args);
    if review_args
        .first()
        .is_some_and(|command| command == "vdiff")
        && !soda_rs::review_vdiff::is_static_export_request(&review_args[1..])
        && soda_rs::review_tdiff::stdin_mode_requested(&review_args[1..])
    {
        return run_review(&args, run_vdiff_stdin);
    }
    if review_args
        .first()
        .is_some_and(|command| command == "tdiff")
    {
        return run_review(&args, run_tdiff);
    }

    let write_to_stderr = output_to_stderr(&args);
    write_cli_output(soda_rs::render_with_progress(args), write_to_stderr)
}

fn run_review(args: &[String], run: fn(&Path, &[String]) -> CliOutput) -> ExitCode {
    match std::env::current_dir() {
        Ok(working_dir) => write_output(soda_rs::render_captured_at(&working_dir, args, |args| {
            run(&working_dir, args)
        })),
        Err(error) => write_cli_diagnostic(
            format!(
                "sd {}: cannot determine the working directory: {error}",
                args[0]
            ),
            1,
        ),
    }
}

fn run_vdiff_stdin(working_dir: &Path, args: &[String]) -> CliOutput {
    let mut text = String::new();
    if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
        return cli_diagnostic(format!("sd vdiff: cannot read stdin: {error}"), 1);
    }
    soda_rs::render_vdiff_at(working_dir, args, Some(&text))
}

fn run_tdiff(working_dir: &Path, args: &[String]) -> CliOutput {
    let stdin_text = if soda_rs::review_tdiff::stdin_mode_requested(args) {
        let mut text = String::new();
        if let Err(error) = io::stdin().lock().read_to_string(&mut text) {
            return cli_diagnostic(format!("sd tdiff: cannot read stdin: {error}"), 1);
        }
        Some(text)
    } else {
        None
    };
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return soda_rs::render_tdiff_at(working_dir, args, stdin_text.as_deref());
    }
    match soda_rs::review_tdiff_interactive::run(args, working_dir, stdin_text.as_deref()) {
        Ok(outcome) => {
            let exit_code = outcome.exit_code();
            match outcome.message() {
                Some(message) => cli_diagnostic(message, exit_code),
                None => CliOutput {
                    stdout: String::new(),
                    stderr: String::new(),
                    exit_code,
                },
            }
        }
        Err(error) => cli_diagnostic(error, 1),
    }
}

fn write_output(output: CliOutput) -> ExitCode {
    write_cli_output(output, false)
}

fn write_cli_diagnostic(message: impl Into<String>, exit_code: u8) -> ExitCode {
    write_output(cli_diagnostic(message, exit_code))
}

fn cli_diagnostic(message: impl Into<String>, exit_code: u8) -> CliOutput {
    let mut stderr = message.into();
    stderr.push('\n');
    CliOutput {
        stdout: String::new(),
        stderr,
        exit_code,
    }
}

fn write_cli_output(output: CliOutput, write_to_stderr: bool) -> ExitCode {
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
