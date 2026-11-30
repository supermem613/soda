use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::Result;

struct Schema {
    commands: Vec<SchemaCommand>,
}

struct SchemaCommand {
    path: Vec<String>,
}

struct Contracts {
    commands: Vec<Contract>,
}

struct Contract {
    path: Vec<String>,
    help: String,
    arguments: Vec<Argument>,
}

struct Argument {
    name: String,
    required: bool,
    variadic: bool,
}

fn parse_string_vec(value: &Value, field: &str) -> Result<Vec<String>> {
    let items = value
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing string array field `{field}`"))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("non-string entry in `{field}`").into())
        })
        .collect()
}

fn parse_schema(value: &Value) -> Result<Schema> {
    let commands = value
        .get("commands")
        .and_then(Value::as_array)
        .ok_or("schema catalog missing `commands` array")?
        .iter()
        .map(|entry| {
            Ok(SchemaCommand {
                path: parse_string_vec(entry, "path")?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Schema { commands })
}

fn parse_contracts(value: &Value) -> Result<Contracts> {
    let commands = value
        .get("commands")
        .and_then(Value::as_array)
        .ok_or("command contract catalog missing `commands` array")?
        .iter()
        .map(|entry| {
            let path = parse_string_vec(entry, "path")?;
            let help = entry
                .get("help")
                .and_then(Value::as_str)
                .ok_or("contract command missing `help` string")?
                .to_owned();
            let arguments = entry
                .get("arguments")
                .and_then(Value::as_array)
                .ok_or("contract command missing `arguments` array")?
                .iter()
                .map(|arg| {
                    Ok(Argument {
                        name: arg
                            .get("name")
                            .and_then(Value::as_str)
                            .ok_or("contract argument missing `name` string")?
                            .to_owned(),
                        required: arg
                            .get("required")
                            .and_then(Value::as_bool)
                            .ok_or("contract argument missing `required` bool")?,
                        variadic: arg
                            .get("variadic")
                            .and_then(Value::as_bool)
                            .ok_or("contract argument missing `variadic` bool")?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Contract {
                path,
                help,
                arguments,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Contracts { commands })
}

pub(crate) fn check(root: &Path) -> Result<usize> {
    let source = root.join("src");
    let schema_json: Value =
        serde_json::from_slice(&fs::read(source.join("schema_catalog.json"))?)?;
    let contracts_json: Value =
        serde_json::from_slice(&fs::read(source.join("command_contract_catalog.json"))?)?;
    let schema = parse_schema(&schema_json)?;
    let contracts = parse_contracts(&contracts_json)?;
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
