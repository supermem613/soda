use serde::Deserialize;
use std::sync::OnceLock;

const CATALOG_JSON: &str = include_str!("../command_contract_catalog.json");
static CATALOG: OnceLock<Result<Catalog, String>> = OnceLock::new();

#[derive(Deserialize)]
struct Catalog {
    commands: Vec<CommandContract>,
}

#[derive(Deserialize)]
struct CommandContract {
    path: Vec<String>,
    help: String,
    arguments: Vec<ArgumentContract>,
    #[serde(rename = "valueFlags")]
    value_flags: Vec<String>,
}

#[derive(Deserialize)]
struct ArgumentContract {
    name: String,
    required: bool,
    variadic: bool,
}

pub(crate) struct ArityError {
    pub command: String,
    pub message: String,
    pub missing_parameter: Option<String>,
}

pub(crate) fn render_help(args: &[String]) -> Option<&'static str> {
    if !args
        .iter()
        .take_while(|argument| argument.as_str() != "--")
        .any(|argument| argument == "-h")
    {
        return None;
    }
    let catalog = CATALOG
        .get_or_init(|| serde_json::from_str(CATALOG_JSON).map_err(|error| error.to_string()))
        .as_ref()
        .ok()?;
    catalog
        .commands
        .iter()
        .filter(|candidate| {
            candidate.path.len() <= args.len()
                && candidate
                    .path
                    .iter()
                    .zip(args)
                    .all(|(expected, actual)| expected == actual)
        })
        .max_by_key(|candidate| candidate.path.len())
        .map(|contract| contract.help.as_str())
}

pub(crate) fn validate(args: &[String]) -> Result<(), ArityError> {
    let Some(command) = args.first() else {
        return Ok(());
    };
    if matches!(command.as_str(), "-h" | "-V" | "help") {
        return Ok(());
    }
    let catalog = CATALOG
        .get_or_init(|| serde_json::from_str(CATALOG_JSON).map_err(|error| error.to_string()))
        .as_ref()
        .map_err(|error| ArityError {
            command: command.clone(),
            message: format!("soda: internal error: command contract catalog is invalid: {error}"),
            missing_parameter: None,
        })?;
    let Some(contract) = catalog
        .commands
        .iter()
        .filter(|candidate| {
            candidate.path.len() <= args.len()
                && candidate
                    .path
                    .iter()
                    .zip(args)
                    .all(|(expected, actual)| expected == actual)
        })
        .max_by_key(|candidate| candidate.path.len())
    else {
        return Ok(());
    };
    if let Some((old, new)) = retired_switch(args, contract) {
        return Err(ArityError {
            command: command.clone(),
            message: format!("soda: {command} {old} is now {new}. Use {new}."),
            missing_parameter: None,
        });
    }
    if contract.arguments.is_empty() {
        if let Some(subcommand) = args
            .get(contract.path.len())
            .filter(|arg| !arg.starts_with('-'))
        {
            let has_subcommands = catalog.commands.iter().any(|candidate| {
                candidate.path.len() == contract.path.len() + 1
                    && candidate.path.starts_with(&contract.path)
            });
            if has_subcommands {
                return Err(ArityError {
                    command: command.clone(),
                    message: format!("soda: unknown command '{subcommand}'"),
                    missing_parameter: None,
                });
            }
        }
    }
    let positionals = positional_count(&args[contract.path.len()..], &contract.value_flags);
    if contract.path.as_slice() == ["assign"]
        && positionals == 0
        && !slice_has_flag(&args[contract.path.len()..], &contract.value_flags, "-f")
    {
        return Err(ArityError {
            command: command.clone(),
            message: "soda: missing required argument 'files'".to_owned(),
            missing_parameter: Some("files".to_owned()),
        });
    }
    let required = contract
        .arguments
        .iter()
        .take_while(|argument| argument.required)
        .count();
    if positionals < required {
        let missing = &contract.arguments[positionals].name;
        return Err(ArityError {
            command: command.clone(),
            message: format!("soda: missing required argument '{missing}'"),
            missing_parameter: Some(missing.clone()),
        });
    }
    let variadic = contract.arguments.iter().any(|argument| argument.variadic);
    if !variadic && positionals > contract.arguments.len() {
        let display_name = contract.path.last().unwrap_or(command);
        // WHY: `-z <path>` selected sparse paths up to 1.26.1, so an old call leaves its path here.
        let sparse_hint = if args.starts_with(&["sidequest".to_owned(), "start".to_owned()]) {
            " Select each sparse path with -w <path>."
        } else {
            ""
        };
        return Err(ArityError {
            command: command.clone(),
            message: format!(
                "soda: too many arguments for '{display_name}'. Expected {} arguments but got {positionals}.{sparse_hint}",
                contract.arguments.len()
            ),
            missing_parameter: None,
        });
    }
    Ok(())
}

/// Switches that changed in 1.28.0 because their letter has a different shared meaning.
///
/// An old call stops here and names the new switch. The old letter is never an alias.
const RETIRED_SWITCHES: &[(&[&str], &str, &str)] = &[
    (&["chunk"], "-d", "-u"),
    (&["clone"], "-d", "-m"),
    (&["config"], "-g", "-s"),
    (&["conflicts"], "-c", "-l"),
    (&["history"], "-n", "-x"),
    (&["journal"], "-c", "-v"),
    (&["resolve"], "-c", "-l"),
    (&["sidequest", "start"], "-m", "-p"),
];

fn retired_switch(
    args: &[String],
    contract: &CommandContract,
) -> Option<(&'static str, &'static str)> {
    RETIRED_SWITCHES
        .iter()
        .find(|(path, old, _)| {
            path.len() <= args.len()
                && path
                    .iter()
                    .zip(args)
                    .all(|(expected, actual)| expected == actual)
                && slice_has_flag(&args[path.len()..], &contract.value_flags, old)
        })
        .map(|(_, old, new)| (*old, *new))
}

fn slice_has_flag(args: &[String], value_flags: &[String], flag: &str) -> bool {
    let mut index = 0;
    while let Some(argument) = args.get(index) {
        if argument == "--" {
            break;
        }
        if argument == flag {
            return true;
        }
        if value_flags.iter().any(|vf| vf == argument) {
            index += 1;
        }
        index += 1;
    }
    false
}

fn positional_count(args: &[String], value_flags: &[String]) -> usize {
    let mut positionals = 0;
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        if argument == "--" {
            positionals += args.len().saturating_sub(index + 1);
            break;
        }
        if argument.starts_with('-') {
            if value_flags.iter().any(|flag| flag == argument) {
                index += 1;
            }
        } else {
            positionals += 1;
        }
        index += 1;
    }
    positionals
}

pub(crate) fn has_flag(args: &[String], flag: &str) -> Result<bool, String> {
    if args.is_empty() {
        return Ok(false);
    }
    let catalog = CATALOG
        .get_or_init(|| serde_json::from_str(CATALOG_JSON).map_err(|error| error.to_string()))
        .as_ref()
        .map_err(Clone::clone)?;
    let Some(contract) = catalog
        .commands
        .iter()
        .filter(|candidate| {
            candidate.path.len() <= args.len()
                && candidate
                    .path
                    .iter()
                    .zip(args)
                    .all(|(expected, actual)| expected == actual)
        })
        .max_by_key(|candidate| candidate.path.len())
    else {
        return Ok(false);
    };
    let mut index = contract.path.len();
    while let Some(argument) = args.get(index) {
        if argument == "--" {
            break;
        }
        if argument == flag {
            return Ok(true);
        }
        if contract.value_flags.iter().any(|vf| vf == argument) {
            index += 1;
        }
        index += 1;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::{has_flag, validate};

    #[test]
    fn flag_detection_skips_option_values() {
        let preview = ["unsubmit", "-a", "-n"].map(str::to_owned).to_vec();
        assert!(has_flag(&preview, "-n").expect("read unsubmit flags"));

        let description = ["reword", "-c", "default", "-d", "-n"]
            .map(str::to_owned)
            .to_vec();
        assert!(!has_flag(&description, "-n").expect("read reword flags"));
    }

    #[test]
    fn push_n_does_not_require_a_positional_branch() {
        let args = vec!["push".to_owned(), "-n".to_owned()];
        assert!(validate(&args).is_ok());
    }

    #[test]
    fn sidequest_metadata_repeatable_value_flags_are_not_extra_arguments() {
        let args = [
            "sidequest",
            "metadata",
            "fixture-name",
            "-p",
            "run.host=copilot",
            "-p",
            "run.sessionRef=abc",
            "-p",
            "run.attemptId=def",
            "-p",
            "run.updatedAt=2026-10-06T18:07:15.250Z",
        ]
        .map(str::to_owned)
        .to_vec();

        assert!(validate(&args).is_ok());
    }

    #[test]
    fn sidequest_value_flags_never_consume_positional_word_sd_or_remote() {
        // Previously, option_value_flags scraped help-text bullet lines (`- sd ... <mergeCommit>`
        // and `- Remote ... <target>`), turning literal words `sd` and `Remote` into value flags.
        let args = ["sidequest", "path", "sd", "extra-arg"]
            .map(str::to_owned)
            .to_vec();
        let error = validate(&args).expect_err("3 positionals must fail arity");
        assert!(
            error.message.contains("too many arguments"),
            "expected too many arguments, got: {}",
            error.message
        );

        let vdiff_export = ["vdiff", "-o", "out.html"].map(str::to_owned).to_vec();
        assert!(
            validate(&vdiff_export).is_ok(),
            "retired `vdiff -o <path>` must pass arity so vdiff emits its explicit refusal"
        );

        let dry_run_named_sd = ["sidequest", "finish", "sd", "-n"]
            .map(str::to_owned)
            .to_vec();
        assert!(
            has_flag(&dry_run_named_sd, "-n").expect("check -n after positional named `sd`"),
            "positional `sd` must never swallow a following `-n` flag"
        );
    }
}

#[derive(Debug)]
pub(crate) enum CliCommandError {
    Invalid(String),
    Failed(String),
    FailedWithHint {
        error: String,
        hint: &'static str,
    },
    FailedWithDetail {
        error: String,
        hint: &'static str,
        detail: String,
    },
}

impl CliCommandError {
    pub(crate) fn message(&self) -> String {
        match self {
            Self::Invalid(message) | Self::Failed(message) => message.clone(),
            Self::FailedWithHint { error, hint } | Self::FailedWithDetail { error, hint, .. } => {
                format!("{error} {hint}")
            }
        }
    }
}
