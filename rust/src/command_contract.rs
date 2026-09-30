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
    let positionals = args[contract.path.len()..]
        .iter()
        .take_while(|argument| argument.as_str() != "--")
        .filter(|argument| !argument.starts_with('-'))
        .count();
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
