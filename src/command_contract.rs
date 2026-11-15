use serde::Deserialize;
use std::sync::OnceLock;

const CATALOG_JSON: &str = include_str!("command_contract_catalog.json");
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
    let mut value_flags = option_value_flags(&contract.help);
    if command == "vdiff" {
        // Retired exports must reach the command's explicit refusal.
        value_flags.push("-o");
    }
    let positionals = positional_count(&args[contract.path.len()..], value_flags);
    let required = contract
        .arguments
        .iter()
        .take_while(|argument| argument_is_required(argument, &contract.help))
        .count();
    if positionals < required {
        let missing = &contract.arguments[positionals].name;
        return Err(ArityError {
            command: command.clone(),
            message: format!("soda: missing required argument '{missing}'"),
            missing_parameter: Some(missing.clone()),
        });
    }

    fn argument_is_required(argument: &ArgumentContract, help: &str) -> bool {
        let usage = help
            .split_once("\n\n")
            .map_or(help, |(synopsis, _)| synopsis);
        let required = if argument.variadic {
            format!("<{}...>", argument.name)
        } else {
            format!("<{}>", argument.name)
        };
        let optional = if argument.variadic {
            format!("[{}...]", argument.name)
        } else {
            format!("[{}]", argument.name)
        };
        if usage.contains(&required) {
            true
        } else if usage.contains(&optional) {
            false
        } else {
            argument.required
        }
    }
    let variadic = contract
        .arguments
        .last()
        .is_some_and(|argument| argument.variadic);
    if !variadic && positionals > contract.arguments.len() {
        let display_name = contract.path.last().unwrap_or(command);
        return Err(ArityError {
            command: command.clone(),
            message: format!(
                "soda: too many arguments for '{display_name}'. Expected {} arguments but got {positionals}.",
                contract.arguments.len()
            ),
            missing_parameter: None,
        });
    }
    Ok(())
}

fn option_value_flags(help: &str) -> Vec<&str> {
    help.lines()
        .map(str::trim)
        .filter(|line| line.starts_with('-'))
        .filter_map(|line| {
            let signature = line.split_once("  ").map_or(line, |(value, _)| value);
            let mut tokens = signature.split_whitespace();
            let first = tokens.next()?;
            let flag = if first == "-" { tokens.next()? } else { first };
            signature.contains('<').then_some(flag)
        })
        .collect()
}

fn positional_count(args: &[String], value_flags: Vec<&str>) -> usize {
    let mut positionals = 0;
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        if argument == "--" {
            positionals += args.len().saturating_sub(index + 1);
            break;
        }
        if argument.starts_with('-') {
            if value_flags.contains(&argument.as_str()) {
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
    let value_flags = option_value_flags(&contract.help);
    let mut index = contract.path.len();
    while let Some(argument) = args.get(index) {
        if argument == "--" {
            break;
        }
        if argument == flag {
            return Ok(true);
        }
        if value_flags.contains(&argument.as_str()) {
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
}
