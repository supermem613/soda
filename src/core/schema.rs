use serde_json::Value;

const CATALOG_JSON: &str = include_str!("../schema_catalog.json");

#[derive(Debug)]
pub enum SchemaError {
    Invalid(String),
}

pub fn run(args: &[String], cli_version: &str, timing_ms: u128) -> Result<String, SchemaError> {
    let mut summary = false;
    let mut prefix = Vec::new();
    for arg in args {
        match arg.as_str() {
            "-s" | "--summary" => summary = true,
            flag if flag.starts_with('-') => {
                return Err(SchemaError::Invalid(format!(
                    "unknown schema flag '{flag}'. usage: sd schema [path...] [-s]"
                )));
            }
            part => prefix.push(part.to_owned()),
        }
    }

    let catalog = catalog()?;
    let commands = filter_commands(catalog, &prefix)?;
    let schema_version = required_field(catalog, "schemaVersion")?;
    let timing = Value::from(u64::try_from(timing_ms).unwrap_or(u64::MAX));
    let body = if summary {
        ordered_object(&[
            ("schemaVersion", schema_version),
            ("cliVersion", Value::String(cli_version.to_owned())),
            ("commandCount", Value::from(commands.len())),
            ("commandPaths", command_paths(&commands)?),
            ("timingMs", timing),
        ])
    } else {
        ordered_object(&[
            ("schemaVersion", schema_version),
            ("cliVersion", Value::String(cli_version.to_owned())),
            ("envelope", required_field(catalog, "envelope")?),
            ("globalFlags", required_field(catalog, "globalFlags")?),
            ("commands", Value::Array(commands)),
            ("errorCodes", required_field(catalog, "errorCodes")?),
            ("exitCodes", required_field(catalog, "exitCodes")?),
            ("timingMs", timing),
        ])
    };
    Ok(format!("{body}\n"))
}

pub(crate) fn catalog() -> Result<&'static Value, SchemaError> {
    use std::sync::OnceLock;
    static CATALOG: OnceLock<Result<Value, String>> = OnceLock::new();
    match CATALOG
        .get_or_init(|| serde_json::from_str(CATALOG_JSON).map_err(|error| error.to_string()))
    {
        Ok(value) => Ok(value),
        Err(error) => Err(SchemaError::Invalid(format!(
            "schema catalog is invalid: {error}"
        ))),
    }
}

pub(crate) fn public_flag_usage_from_args(args: &[String]) -> Option<(String, String)> {
    let catalog = catalog().ok()?;
    let tokens = command_tokens_from_args(args);
    if tokens.is_empty() {
        return format_global_usage(catalog).map(|usage| ("sd".to_owned(), usage));
    }

    let commands = catalog.get("commands")?.as_array()?;
    let mut best_match: Option<(usize, &Value)> = None;
    for command in commands {
        let Some(path) = command.get("path").and_then(Value::as_array) else {
            continue;
        };
        if path.is_empty() || path.len() > tokens.len() {
            continue;
        }
        let matches = path
            .iter()
            .enumerate()
            .all(|(index, part)| part.as_str() == Some(tokens[index]));
        if matches && best_match.is_none_or(|(best_len, _)| path.len() > best_len) {
            best_match = Some((path.len(), command));
        }
    }

    let (_, command) = best_match?;
    let path = command
        .get("path")?
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()?
        .join(" ");
    let usage = format_command_usage(&path, command);
    Some((path, usage))
}

fn command_tokens_from_args(args: &[String]) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "--" {
            break;
        }
        if arg == "-g" {
            index += 2;
            continue;
        }
        if !arg.starts_with('-') {
            tokens.push(arg);
        }
        index += 1;
    }
    tokens
}

fn format_global_usage(catalog: &Value) -> Option<String> {
    let flags = catalog.get("globalFlags")?.as_array()?;
    let mut parts = vec!["sd".to_owned()];
    for flag in flags {
        if let Some(formatted) = format_flag_spec(flag) {
            parts.push(formatted);
        }
    }
    parts.push("<command>".to_owned());
    Some(parts.join(" "))
}

fn format_command_usage(path: &str, command: &Value) -> String {
    let mut parts = vec![format!("sd {path}")];
    if let Some(input) = command.get("input") {
        if let Some(flags) = input.get("flags").and_then(Value::as_array) {
            for flag in flags {
                if let Some(formatted) = format_flag_spec(flag) {
                    parts.push(formatted);
                }
            }
        }
        if let Some(positionals) = input.get("positionals").and_then(Value::as_array) {
            for positional in positionals {
                if let Some(name) = positional.get("name").and_then(Value::as_str) {
                    let required = positional
                        .get("required")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if required {
                        parts.push(format!("<{name}>"));
                    } else {
                        parts.push(format!("[{name}]"));
                    }
                }
            }
        }
    }
    parts.join(" ")
}

fn format_flag_spec(flag: &Value) -> Option<String> {
    let name = flag.get("name")?.as_str()?;
    let flag_type = flag
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("boolean");
    if flag_type == "boolean" {
        return Some(format!("[{name}]"));
    }
    let value = flag
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or(if name == "-g" {
            "<key>=<value>"
        } else {
            "<value>"
        });
    Some(format!("[{name} {value}]"))
}

#[cfg(test)]
pub(crate) fn top_level_command_names() -> Result<Vec<String>, SchemaError> {
    let commands = required_field(catalog()?, "commands")?;
    let commands = commands.as_array().ok_or_else(|| {
        SchemaError::Invalid("schema catalog commands must be an array".to_owned())
    })?;
    let mut names = commands
        .iter()
        .filter_map(|command| {
            let path = command.get("path")?.as_array()?;
            (path.len() == 1)
                .then(|| path.first()?.as_str().map(str::to_owned))
                .flatten()
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    Ok(names)
}

fn filter_commands(catalog: &Value, prefix: &[String]) -> Result<Vec<Value>, SchemaError> {
    let commands = required_field(catalog, "commands")?
        .as_array()
        .cloned()
        .ok_or_else(|| {
            SchemaError::Invalid("schema catalog commands must be an array".to_owned())
        })?;
    Ok(commands
        .into_iter()
        .filter(|command| path_matches(command, prefix))
        .collect())
}

fn path_matches(command: &Value, prefix: &[String]) -> bool {
    let Some(path) = command.get("path").and_then(Value::as_array) else {
        return false;
    };
    prefix
        .iter()
        .enumerate()
        .all(|(index, part)| path.get(index).and_then(Value::as_str) == Some(part.as_str()))
}

fn command_paths(commands: &[Value]) -> Result<Value, SchemaError> {
    let mut paths = Vec::with_capacity(commands.len());
    for command in commands {
        let path = command.get("path").cloned().ok_or_else(|| {
            SchemaError::Invalid("schema catalog command is missing path".to_owned())
        })?;
        paths.push(path);
    }
    Ok(Value::Array(paths))
}

fn required_field(catalog: &Value, key: &str) -> Result<Value, SchemaError> {
    catalog
        .get(key)
        .cloned()
        .ok_or_else(|| SchemaError::Invalid(format!("schema catalog is missing '{key}'")))
}

fn ordered_object(fields: &[(&str, Value)]) -> String {
    // serde_json::Map sorts keys. Write the fields in contract order so timingMs stays last.
    let mut body = String::from("{");
    for (index, (key, value)) in fields.iter().enumerate() {
        if index > 0 {
            body.push(',');
        }
        body.push_str(&serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_owned()));
        body.push(':');
        body.push_str(&serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()));
    }
    body.push('}');
    body
}

#[cfg(test)]
pub(crate) mod tests {
    use super::run;
    use crate::test_support::Required;
    use serde_json::Value;

    #[test]
    fn schema_summary_lists_catalog_paths() {
        let stdout = run(&["-s".to_owned()], "0.1.0", 7).required("schema summary");
        assert!(stdout.ends_with("\n"));
        assert!(stdout.trim_end().ends_with("\"timingMs\":7}"));
        let value: Value = serde_json::from_str(&stdout).required("parse schema summary");
        assert_eq!(value["schemaVersion"], 2);
        assert_eq!(value["cliVersion"], "0.1.0");
        assert!(value["commandCount"].as_u64().unwrap_or(0) > 0);
        assert!(value["commandPaths"].as_array().is_some());
        assert!(value.get("commands").is_none());
    }

    #[test]
    fn schema_path_filter_returns_matching_commands() {
        let stdout = run(&["doctor".to_owned(), "--summary".to_owned()], "0.1.0", 1)
            .required("schema doctor summary");
        let value: Value = serde_json::from_str(&stdout).required("parse filtered schema");
        assert_eq!(value["commandCount"], 1);
        assert_eq!(value["commandPaths"][0][0], "doctor");
    }

    #[test]
    fn schema_unknown_flag_is_invalid() {
        let error = run(&["--nope".to_owned()], "0.1.0", 1).expect_err("unknown flag");
        let crate::schema::SchemaError::Invalid(message) = error;
        assert!(message.contains("unknown schema flag"));
    }
}
