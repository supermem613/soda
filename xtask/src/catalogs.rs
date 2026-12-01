use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::Result;

struct Schema {
    global_flags: Vec<String>,
    commands: Vec<SchemaCommand>,
}

struct SchemaCommand {
    path: Vec<String>,
    flags: Vec<String>,
    value_flags: Vec<String>,
}

struct Contracts {
    commands: Vec<Contract>,
}

struct Contract {
    path: Vec<String>,
    help: String,
    arguments: Vec<Argument>,
    value_flags: Vec<String>,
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

fn parse_flag_names(value: Option<&Value>, context: &str) -> Result<Vec<String>> {
    let Some(items) = value else {
        return Ok(Vec::new());
    };
    let items = items
        .as_array()
        .ok_or_else(|| format!("non-array flags field in `{context}`"))?;
    items
        .iter()
        .map(|flag| {
            flag.get("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("flag entry missing `name` string in `{context}`").into())
        })
        .collect()
}

fn parse_value_flag_names(value: Option<&Value>, context: &str) -> Result<Vec<String>> {
    let Some(items) = value else {
        return Ok(Vec::new());
    };
    let items = items
        .as_array()
        .ok_or_else(|| format!("non-array flags field in `{context}`"))?;
    let mut out = Vec::new();
    for flag in items {
        let name = flag
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("flag entry missing `name` string in `{context}`"))?;
        let flag_type = flag.get("type").and_then(Value::as_str);
        if !matches!(flag_type, None | Some("boolean" | "bool")) {
            out.push(name.to_owned());
        }
    }
    Ok(out)
}

fn parse_schema(value: &Value) -> Result<Schema> {
    let global_flags = parse_flag_names(value.get("globalFlags"), "globalFlags")?;
    let commands = value
        .get("commands")
        .and_then(Value::as_array)
        .ok_or("schema catalog missing `commands` array")?
        .iter()
        .map(|entry| {
            let path = parse_string_vec(entry, "path")?;
            let flags_val = entry.get("input").and_then(|input| input.get("flags"));
            let flags = parse_flag_names(flags_val, &path.join(" "))?;
            let value_flags = parse_value_flag_names(flags_val, &path.join(" "))?;
            Ok(SchemaCommand {
                path,
                flags,
                value_flags,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Schema {
        global_flags,
        commands,
    })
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
            let value_flags = parse_string_vec(entry, "valueFlags")?;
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
                value_flags,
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

fn is_single_letter_switch(flag: &str) -> bool {
    let bytes = flag.as_bytes();
    bytes.len() == 2 && bytes[0] == b'-' && bytes[1].is_ascii_alphanumeric()
}

fn validate_help_switches(command_name: &str, help: &str) -> Result<()> {
    let mut in_options = false;
    for raw_line in help.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            in_options = false;
            continue;
        }
        if trimmed == "Options:" {
            in_options = true;
            continue;
        }
        if !raw_line.starts_with(' ') && trimmed.ends_with(':') {
            in_options = false;
        }
        if trimmed.starts_with("Usage: sd ") || trimmed.starts_with("sd ") {
            for raw_token in trimmed.split_whitespace() {
                let token = raw_token.trim_matches(|ch| matches!(ch, '[' | ']' | ',' | '(' | ')'));
                if !token.starts_with('-') {
                    continue;
                }
                if !is_single_letter_switch(token) && !matches!(token, "--" | "--help" | "--home") {
                    return Err(format!(
                        "usage for {command_name} declares disallowed switch `{token}`"
                    )
                    .into());
                }
            }
            continue;
        }
        if !in_options || !raw_line.starts_with("  -") {
            continue;
        }
        let declaration = raw_line.trim_start();
        let spec = declaration.split("  ").next().unwrap_or(declaration).trim();
        for raw_token in spec.split(|ch: char| ch.is_whitespace() || ch == ',') {
            let token = raw_token.trim_matches(|ch| matches!(ch, '[' | ']'));
            if !token.starts_with('-') {
                continue;
            }
            if !is_single_letter_switch(token) && token != "--help" {
                return Err(format!(
                    "help for {command_name} declares disallowed switch `{token}`"
                )
                .into());
            }
        }
    }
    Ok(())
}

fn validate(schema: &Schema, contracts: &Contracts) -> Result<usize> {
    for flag in &schema.global_flags {
        if !is_single_letter_switch(flag) {
            return Err(format!("disallowed global schema switch `{flag}`").into());
        }
    }
    let mut paths = BTreeSet::new();
    let mut schema_value_flags = std::collections::BTreeMap::new();
    for command in &schema.commands {
        if command.path.is_empty() || !paths.insert(command.path.clone()) {
            return Err(format!("empty or duplicate schema command: {:?}", command.path).into());
        }
        for flag in &command.flags {
            if !is_single_letter_switch(flag) {
                return Err(format!(
                    "schema for {} declares disallowed switch `{flag}`",
                    command.path.join(" ")
                )
                .into());
            }
        }
        let mut expected_vf: BTreeSet<String> = command.value_flags.iter().cloned().collect();
        if command.path.as_slice() == ["vdiff"] {
            // Retired `vdiff -o <path>` stays in valueFlags so arity lets vdiff emit its explicit refusal.
            expected_vf.insert("-o".to_owned());
        }
        schema_value_flags.insert(command.path.clone(), expected_vf);
    }
    let mut contract_paths = BTreeSet::new();
    for command in &contracts.commands {
        if !contract_paths.insert(command.path.clone()) {
            return Err(format!("duplicate contract command: {:?}", command.path).into());
        }
        for flag in &command.value_flags {
            if !is_single_letter_switch(flag) {
                return Err(format!(
                    "contract valueFlags for {} declares disallowed switch `{flag}`",
                    command.path.join(" ")
                )
                .into());
            }
        }
        if let Some(expected_vf) = schema_value_flags.get(&command.path) {
            let actual_vf: BTreeSet<String> = command.value_flags.iter().cloned().collect();
            if actual_vf != *expected_vf {
                return Err(format!(
                    "contract valueFlags for {} ({actual_vf:?}) differ from schema ({expected_vf:?})",
                    command.path.join(" ")
                )
                .into());
            }
        }
        if !command.help.lines().any(|line| {
            let line = line.trim();
            line.starts_with("Usage: sd ") || line.starts_with("sd ")
        }) {
            return Err(format!("invalid help for {}", command.path.join(" ")).into());
        }
        validate_help_switches(&command.path.join(" "), &command.help)?;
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
    use serde_json::json;

    #[test]
    fn validates_matching_paths_and_variadic_help() {
        let schema = super::Schema {
            global_flags: vec!["-h".into()],
            commands: vec![super::SchemaCommand {
                path: vec!["print".into()],
                flags: vec![],
                value_flags: vec![],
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
                value_flags: vec![],
            }],
        };
        assert_eq!(
            super::validate(&schema, &contracts).expect("valid catalogs"),
            1
        );
    }

    #[test]
    fn rejects_long_and_multi_letter_switches_in_schema_and_help() {
        let contracts_ok = super::parse_contracts(&json!({
            "commands": [{
                "path": ["update"],
                "help": "Usage: sd update [options]\n\nOptions:\n  -h  display help for command\n",
                "arguments": [],
                "valueFlags": []
            }]
        }))
        .expect("parse valid contracts");

        for bad_flag in ["--from", "-foo", "-"] {
            let bad_schema = super::parse_schema(&json!({
                "globalFlags": [{ "name": "-h", "type": "boolean" }],
                "commands": [{
                    "path": ["update"],
                    "input": {
                        "flags": [{ "name": bad_flag, "type": "string" }]
                    }
                }]
            }))
            .expect("parse schema with invalid flag");
            assert!(
                super::validate(&bad_schema, &contracts_ok).is_err(),
                "expected schema flag `{bad_flag}` to be rejected"
            );
        }

        let schema_ok = super::parse_schema(&json!({
            "globalFlags": [{ "name": "-h", "type": "boolean" }],
            "commands": [{
                "path": ["update"],
                "input": {
                    "flags": [{ "name": "-n", "type": "boolean" }]
                }
            }]
        }))
        .expect("parse valid schema");

        for bad_help in [
            "Usage: sd update [options]\n\nOptions:\n  --from <path>  source path\n  -h             display help for command\n",
            "Usage: sd update [options]\n\nOptions:\n  -foo  invalid multi-letter switch\n  -h    display help for command\n",
            "Usage: sd update [--from <path>]\n\nOptions:\n  -h  display help for command\n",
        ] {
            let bad_contracts = super::parse_contracts(&json!({
                "commands": [{
                    "path": ["update"],
                    "help": bad_help,
                    "arguments": [],
                    "valueFlags": []
                }]
            }))
            .expect("parse contracts with invalid help");
            assert!(
                super::validate(&schema_ok, &bad_contracts).is_err(),
                "expected contract help `{bad_help}` to be rejected"
            );
        }

        let allowed_help_contracts = super::parse_contracts(&json!({
            "commands": [{
                "path": ["update"],
                "help": "Usage: sd update [options]\n\nOptions:\n  -h, --help  display help for command\n",
                "arguments": [],
                "valueFlags": []
            }]
        }))
        .expect("parse contracts with --help exception");
        assert_eq!(
            super::validate(&schema_ok, &allowed_help_contracts).expect("valid --help exception"),
            1
        );

        let drifted_vf_contracts = super::parse_contracts(&json!({
            "commands": [{
                "path": ["update"],
                "help": "Usage: sd update [options]\n\nOptions:\n  -h  display help for command\n",
                "arguments": [],
                "valueFlags": ["-x"]
            }]
        }))
        .expect("parse contracts with drifted valueFlags");
        assert!(
            super::validate(&schema_ok, &drifted_vf_contracts).is_err(),
            "contract valueFlags must match schema non-boolean flags"
        );
    }
}
