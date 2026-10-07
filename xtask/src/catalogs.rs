use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::Result;

#[derive(Deserialize)]
struct Schema {
    commands: Vec<SchemaCommand>,
}

#[derive(Deserialize)]
struct SchemaCommand {
    path: Vec<String>,
}

#[derive(Deserialize)]
struct Contracts {
    commands: Vec<Contract>,
}

#[derive(Deserialize)]
struct Contract {
    path: Vec<String>,
    help: String,
    arguments: Vec<Argument>,
}

#[derive(Deserialize)]
struct Argument {
    name: String,
    required: bool,
    variadic: bool,
}

pub(crate) fn check(root: &Path) -> Result<usize> {
    let source = root.join("rust").join("src");
    let schema: Schema = serde_json::from_slice(&fs::read(source.join("schema_catalog.json"))?)?;
    let contracts: Contracts =
        serde_json::from_slice(&fs::read(source.join("command_contract_catalog.json"))?)?;
    validate(&schema, &contracts)
}

fn validate(schema: &Schema, contracts: &Contracts) -> Result<usize> {
    let mut paths = BTreeSet::new();
    for command in &schema.commands {
        if command.path.is_empty() || !paths.insert(command.path.clone()) {
            return Err(format!("empty or duplicate schema command: {:?}", command.path).into());
        }
    }
    let mut contract_paths = BTreeSet::new();
    for command in &contracts.commands {
        if !contract_paths.insert(command.path.clone()) {
            return Err(format!("duplicate contract command: {:?}", command.path).into());
        }
        if !command.help.lines().any(|line| {
            let line = line.trim();
            line.starts_with("Usage: sd ") || line.starts_with("sd ")
        }) {
            return Err(format!("invalid help for {}", command.path.join(" ")).into());
        }
        for argument in &command.arguments {
            let name = if argument.variadic {
                format!("{}...", argument.name)
            } else {
                argument.name.clone()
            };
            let token = if argument.required {
                format!("<{name}>")
            } else {
                format!("[{name}]")
            };
            if !command.help.contains(&token) {
                return Err(format!(
                    "help for {} does not declare argument {token}",
                    command.path.join(" ")
                )
                .into());
            }
        }
    }
    if paths != contract_paths {
        return Err(format!(
            "catalog command paths differ: schema-only {:?}; contract-only {:?}",
            paths.difference(&contract_paths).collect::<Vec<_>>(),
            contract_paths.difference(&paths).collect::<Vec<_>>()
        )
        .into());
    }
    Ok(paths.len())
}

#[cfg(test)]
mod tests {
    #[test]
    fn validates_matching_paths_and_variadic_help() {
        let schema = super::Schema {
            commands: vec![super::SchemaCommand {
                path: vec!["print".into()],
            }],
        };
        let contracts = super::Contracts {
            commands: vec![super::Contract {
                path: vec!["print".into()],
                help: "Usage: sd print <path...>\n".into(),
                arguments: vec![super::Argument {
                    name: "path".into(),
                    required: true,
                    variadic: true,
                }],
            }],
        };
        assert_eq!(
            super::validate(&schema, &contracts).expect("valid catalogs"),
            1
        );
    }
}
