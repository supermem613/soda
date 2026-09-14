pub mod checkout_form;
pub mod chunks;
pub mod git_engine;
pub mod journal;
pub mod locks;
pub mod path_policy;
pub mod restore;
pub mod sidecar;
pub mod snapshot;
pub mod undo;
pub mod workspace;
pub mod workspace_init;
pub mod workspace_ops;
pub mod workspace_paths;
pub mod workspace_repair;
pub mod workspace_store;
pub use git_engine::{
    rel_repo_path, repository_from_remote_url, GitErrorDetails, GitRepository, GitRepositoryError,
    ObjectFormat, RepositoryInfo, RepositoryState,
};

pub const VERSION: &str = "0.1.0";
pub const SCHEMA_VERSION: u8 = 2;
pub const SUCCESS_EXIT_CODE: u8 = 0;
pub const INVALID_INPUT_EXIT_CODE: u8 = 2;

use std::time::Instant;

#[cfg(test)]
pub(crate) mod test_support {
    use std::fmt::Debug;

    pub trait Required<T> {
        fn required(self, message: &str) -> T;
    }

    impl<T, E: Debug> Required<T> for Result<T, E> {
        fn required(self, message: &str) -> T {
            match self {
                Ok(value) => value,
                Err(error) => panic!("{message}: {error:?}"),
            }
        }
    }

    impl<T> Required<T> for Option<T> {
        fn required(self, message: &str) -> T {
            match self {
                Some(value) => value,
                None => panic!("{message}"),
            }
        }
    }

    pub trait RequiredErr<E> {
        fn required_err(self, message: &str) -> E;
    }

    impl<T: Debug, E> RequiredErr<E> for Result<T, E> {
        fn required_err(self, message: &str) -> E {
            match self {
                Ok(value) => panic!("{message}: unexpected Ok({value:?})"),
                Err(error) => error,
            }
        }
    }
}

const HELP_TEXT: &str = "\
sd v0.1.0 (soda-rs)

Usage: sd <command> [options]

Options:
  -h, --help  Show this help text
  -V          Show the version

No Soda product commands are implemented yet.
";
const VERSION_TEXT: &str = "sd v0.1.0\n";
const USAGE_HINT: &str = "Run 'sd --help' for usage.";

#[derive(Debug, Eq, PartialEq)]
pub enum Classification {
    Help,
    Version,
    MissingCommand,
    UnsupportedCommand(String),
}

#[derive(Debug, Eq, PartialEq)]
pub struct CliOutput {
    pub stdout: String,
    pub exit_code: u8,
}

pub fn classify<I, S>(args: I) -> Classification
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_owned())
        .collect();
    match args.as_slice() {
        [] => Classification::MissingCommand,
        [arg] if arg == "-h" || arg == "--help" => Classification::Help,
        [arg] if arg == "-V" => Classification::Version,
        [arg, ..] => Classification::UnsupportedCommand(arg.clone()),
    }
}

pub fn render<I, S>(args: I) -> CliOutput
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let started_at = Instant::now();
    match classify(args) {
        Classification::Help => CliOutput {
            stdout: HELP_TEXT.to_owned(),
            exit_code: SUCCESS_EXIT_CODE,
        },
        Classification::Version => CliOutput {
            stdout: VERSION_TEXT.to_owned(),
            exit_code: SUCCESS_EXIT_CODE,
        },
        Classification::MissingCommand => CliOutput {
            stdout: error_envelope(
                "sd",
                "soda: a command is required",
                USAGE_HINT,
                started_at.elapsed().as_millis(),
            ),
            exit_code: INVALID_INPUT_EXIT_CODE,
        },
        Classification::UnsupportedCommand(command) => CliOutput {
            stdout: error_envelope(
                &command,
                &format!("soda: unsupported command '{command}'"),
                USAGE_HINT,
                started_at.elapsed().as_millis(),
            ),
            exit_code: INVALID_INPUT_EXIT_CODE,
        },
    }
}

fn error_envelope(command: &str, error: &str, hint: &str, timing_ms: u128) -> String {
    format!(
        "{{\"ok\":false,\"command\":\"{}\",\"schemaVersion\":{},\"timingMs\":{},\"error\":\"{}\",\"hint\":\"{}\"}}\n",
        escape_json(command),
        SCHEMA_VERSION,
        timing_ms,
        escape_json(error),
        escape_json(hint),
    )
}

fn escape_json(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\u{08}' => escaped.push_str("\\b"),
            '\u{0C}' => escaped.push_str("\\f"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            character if character <= '\u{1F}' => {
                escaped.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::{
        classify, render, Classification, CliOutput, INVALID_INPUT_EXIT_CODE, SCHEMA_VERSION,
        SUCCESS_EXIT_CODE, VERSION,
    };
    use crate::test_support::Required;

    #[test]
    fn help_exceptions_render_text_and_succeed() {
        let expected = "sd v0.1.0 (soda-rs)\n\nUsage: sd <command> [options]\n\nOptions:\n  -h, --help  Show this help text\n  -V          Show the version\n\nNo Soda product commands are implemented yet.\n";

        assert_eq!(
            render(["-h"]),
            CliOutput {
                stdout: expected.to_owned(),
                exit_code: SUCCESS_EXIT_CODE,
            }
        );
        assert_eq!(
            render(["--help"]),
            CliOutput {
                stdout: expected.to_owned(),
                exit_code: SUCCESS_EXIT_CODE,
            }
        );
    }

    #[test]
    fn version_exception_renders_text_and_succeeds() {
        assert_eq!(
            render(["-V"]),
            CliOutput {
                stdout: format!("sd v{VERSION}\n"),
                exit_code: SUCCESS_EXIT_CODE,
            }
        );
    }

    #[test]
    fn missing_command_renders_the_error_envelope_and_exit_code_two() {
        let output = render(std::iter::empty::<&str>());
        let timing = extract_timing_ms(&output.stdout);

        assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
        assert_eq!(
            output.stdout,
            format!(
                "{{\"ok\":false,\"command\":\"sd\",\"schemaVersion\":2,\"timingMs\":{timing},\"error\":\"soda: a command is required\",\"hint\":\"Run 'sd --help' for usage.\"}}\n"
            )
        );
        assert!(output.stdout.contains("\"ok\":false"));
        assert!(output
            .stdout
            .contains(&format!("\"schemaVersion\":{SCHEMA_VERSION}")));
        assert!(output.stdout.contains("\"error\":"));
        assert!(output.stdout.contains("\"hint\":"));
    }

    #[test]
    fn unsupported_command_renders_the_error_envelope_and_exit_code_two() {
        let output = render(["status"]);
        let timing = extract_timing_ms(&output.stdout);

        assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
        assert_eq!(
            output.stdout,
            format!(
                "{{\"ok\":false,\"command\":\"status\",\"schemaVersion\":2,\"timingMs\":{timing},\"error\":\"soda: unsupported command 'status'\",\"hint\":\"Run 'sd --help' for usage.\"}}\n"
            )
        );
        assert!(!output.stdout.contains("\"ok\":true"));
        assert!(!output.stdout.contains("\"data\""));
    }

    #[test]
    fn classification_keeps_unsupported_command_input() {
        assert_eq!(
            classify(["status", "--json"]),
            Classification::UnsupportedCommand("status".to_owned())
        );
    }

    #[test]
    fn json_escaping_protects_unsupported_command_text() {
        let output = render(["bad\"command\\line\n"]);

        assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
        assert!(output
            .stdout
            .contains("\"command\":\"bad\\\"command\\\\line\\n\""));
        assert!(output
            .stdout
            .contains("\"error\":\"soda: unsupported command 'bad\\\"command\\\\line\\n'\""));
    }

    fn extract_timing_ms(output: &str) -> &str {
        let timing_ms = output
            .split_once("\"timingMs\":")
            .and_then(|(_, rest)| rest.split_once(','))
            .map(|(timing_ms, _)| timing_ms)
            .required("timingMs field is present");
        assert!(!timing_ms.is_empty());
        assert!(timing_ms
            .chars()
            .all(|character| character.is_ascii_digit()));
        timing_ms
    }
}
