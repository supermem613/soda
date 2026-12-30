use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::Result;

// Rebuilds this crate when another checkout reuses its target directory. See .cargo/config.toml.
const _: Option<&str> = option_env!("SODA_WORKSPACE_ROOT");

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
    flags: Vec<String>,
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
            let flags = parse_string_vec(entry, "flags")?;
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
                flags,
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
    let count = validate(&schema, &contracts)?;
    for rel in ["src/core/help.rs", "src/cli/mod.rs"] {
        let full = root.join(rel);
        let text = fs::read_to_string(&full)?;
        validate_rust_help_source(rel, &text)?;
    }
    let mut documents = vec![root.join("README.md"), root.join("AGENTS.md")];
    for directory in ["docs", ".claude/skills/sd"] {
        collect_files(&root.join(directory), "md", &mut documents)?;
    }
    // Runtime advice also names commands, so production string literals follow the same rule.
    collect_files(&source, "rs", &mut documents)?;
    let mut problems = Vec::new();
    for document in documents {
        let mut text = fs::read_to_string(&document)?;
        let mut label = document.display().to_string();
        if document
            .extension()
            .is_some_and(|extension| extension == "rs")
        {
            text = extract_rust_string_literals(&text);
            label.push_str(" string literal");
        }
        problems.extend(document_switch_problems(&label, &text, &schema));
    }
    if !problems.is_empty() {
        return Err(problems.join("\n").into());
    }
    Ok(count)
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
                if !is_single_letter_switch(token) && token != "--" {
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
            if !is_single_letter_switch(token) {
                return Err(format!(
                    "help for {command_name} declares disallowed switch `{token}`"
                )
                .into());
            }
        }
    }
    Ok(())
}

/// Switches that the options table of one help text declares.
fn declared_switches(help: &str) -> BTreeSet<String> {
    help.lines()
        .filter_map(|line| line.strip_prefix("  ").or_else(|| line.strip_prefix("- ")))
        .filter_map(|line| line.split([' ', ':']).next())
        .filter(|token| is_single_letter_switch(token) && *token != "-h")
        .map(str::to_owned)
        .collect()
}

/// The runtime refuses each switch that the contract does not list, so the contract, the schema,
/// and the help text must publish the same set.
fn validate_switch_parity(command: &SchemaCommand, contract: &Contract) -> Result<()> {
    let name = command.path.join(" ");
    let published: BTreeSet<_> = command.flags.iter().cloned().collect();
    let values: BTreeSet<_> = command.value_flags.iter().cloned().collect();
    let booleans: BTreeSet<_> = published.difference(&values).cloned().collect();
    let accepted: BTreeSet<_> = contract.flags.iter().cloned().collect();
    if accepted != booleans {
        return Err(format!(
            "flags mismatch for `{name}`: schema {booleans:?}, contract {accepted:?}"
        )
        .into());
    }
    let declared = declared_switches(&contract.help);
    if declared != published {
        return Err(
            format!("help mismatch for `{name}`: schema {published:?}, help {declared:?}").into(),
        );
    }
    Ok(())
}

fn collect_files(directory: &Path, wanted: &str, out: &mut Vec<std::path::PathBuf>) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_files(&path, wanted, out)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension == wanted)
        {
            out.push(path);
        }
    }
    Ok(())
}

/// Finds each `sd <command>` in a document that uses a switch the command does not publish.
fn document_switch_problems(label: &str, text: &str, schema: &Schema) -> Vec<String> {
    let mut problems = Vec::new();
    for (index, line) in text.lines().enumerate() {
        for (start, _) in line.match_indices("sd ") {
            if line[..start].ends_with(|ch: char| ch.is_alphanumeric() || "-_./".contains(ch)) {
                continue;
            }
            let mut invocation = &line[start + 3..];
            for end in ["`", "#", ";", "&&", " | ", " -- "] {
                invocation = invocation.split(end).next().unwrap_or(invocation);
            }
            let mut plain = String::new();
            let mut closing = None;
            for ch in invocation.chars() {
                match (closing, ch) {
                    (Some(end), _) if ch == end => closing = None,
                    (Some(_), _) => {}
                    (None, '<') => closing = Some('>'),
                    (None, '"' | '\'') => closing = Some(ch),
                    (None, _) => plain.push(ch),
                }
            }
            let tokens: Vec<_> = plain
                .split(|ch: char| ch.is_whitespace() || "[]()|/,\\".contains(ch))
                .filter(|token| !token.is_empty())
                .collect();
            let Some(command) = schema
                .commands
                .iter()
                .filter(|command| {
                    tokens.len() >= command.path.len()
                        && command.path.iter().zip(&tokens).all(|(a, b)| a == b)
                })
                .max_by_key(|command| command.path.len())
            else {
                continue;
            };
            for token in &tokens[command.path.len()..] {
                let token = token.trim_end_matches(['.', ':']);
                if is_single_letter_switch(token)
                    && !command.flags.iter().any(|flag| flag == token)
                    && !schema.global_flags.iter().any(|flag| flag == token)
                {
                    problems.push(format!(
                        "{label}:{}: `sd {}` has no switch `{token}`",
                        index + 1,
                        command.path.join(" ")
                    ));
                }
            }
        }
    }
    problems
}

fn extract_rust_string_literals(source: &str) -> String {
    let production = source.split("\n#[cfg(test)]").next().unwrap_or(source);
    let bytes = production.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'r' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] == b'#' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'"' {
                let hashes = j - (i + 1);
                j += 1;
                let start = j;
                while j < bytes.len() {
                    if bytes[j] == b'"'
                        && j + 1 + hashes <= bytes.len()
                        && bytes[j + 1..j + 1 + hashes].iter().all(|b| *b == b'#')
                    {
                        out.push_str(&production[start..j]);
                        out.push('\n');
                        j += 1 + hashes;
                        break;
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        if bytes[i] == b'"' {
            i += 1;
            let mut literal = String::new();
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    match bytes[i + 1] {
                        b'n' => literal.push('\n'),
                        b'r' => literal.push('\r'),
                        b't' => literal.push('\t'),
                        b'\\' => literal.push('\\'),
                        b'"' => literal.push('"'),
                        other => literal.push(other as char),
                    }
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                let ch = production[i..].chars().next().unwrap_or('\0');
                literal.push(ch);
                i += ch.len_utf8();
            }
            out.push_str(&literal);
            out.push('\n');
            continue;
        }
        let ch = production[i..].chars().next().unwrap_or('\0');
        i += ch.len_utf8();
    }
    out
}

fn validate_rust_help_source(label: &str, source: &str) -> Result<()> {
    let extracted = extract_rust_string_literals(source);
    validate_help_switches(label, &extracted)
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
    let schema_commands: std::collections::BTreeMap<_, _> = schema
        .commands
        .iter()
        .map(|command| (&command.path, command))
        .collect();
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
        if let Some(schema_command) = schema_commands.get(&command.path) {
            validate_switch_parity(schema_command, command)?;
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
    use std::fs;
    use std::path::PathBuf;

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
                flags: vec![],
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
                "valueFlags": [],
                "flags": []
            }]
        }))
        .expect("parse valid contracts");

        for bad_flag in ["--from", "-foo", "-", "-1"] {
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
            "Usage: sd update [options]\n\nOptions:\n  -!  invalid symbol switch\n  -h  display help for command\n",
            "Usage: sd update [--from <path>]\n\nOptions:\n  -h  display help for command\n",
            "Usage: sd update [options]\n\nOptions:\n  -h, --help  display help for command\n",
        ] {
            let bad_contracts = super::parse_contracts(&json!({
                "commands": [{
                    "path": ["update"],
                    "help": bad_help,
                    "arguments": [],
                    "valueFlags": [],
                "flags": []
                }]
            }))
            .expect("parse contracts with invalid help");
            assert!(
                super::validate(&schema_ok, &bad_contracts).is_err(),
                "expected contract help `{bad_help}` to be rejected"
            );
        }

        let drifted_vf_contracts = super::parse_contracts(&json!({
            "commands": [{
                "path": ["update"],
                "help": "Usage: sd update [options]\n\nOptions:\n  -h  display help for command\n",
                "arguments": [],
                "valueFlags": ["-x"],
                "flags": ["-n"]
            }]
        }))
        .expect("parse contracts with drifted valueFlags");
        assert!(
            super::validate(&schema_ok, &drifted_vf_contracts).is_err(),
            "contract valueFlags must match schema non-boolean flags"
        );
    }

    fn parity(flags: serde_json::Value, help: &str) -> crate::Result<usize> {
        let schema = super::parse_schema(&json!({
            "globalFlags": [{ "name": "-h", "type": "boolean" }],
            "commands": [{ "path": ["sample"], "input": { "flags": [
                { "name": "-n", "type": "boolean" },
                { "name": "-c", "type": "string" }
            ] } }]
        }))?;
        let contracts = super::parse_contracts(&json!({ "commands": [{
            "path": ["sample"],
            "help": help,
            "arguments": [],
            "valueFlags": ["-c"],
            "flags": flags
        }] }))?;
        super::validate(&schema, &contracts)
    }

    #[test]
    fn requires_the_schema_contract_and_help_to_publish_the_same_switches() {
        let help = "Usage: sd sample\n\nOptions:\n  -n       preview\n  -c <cl>  changelist\n  -h       help\n";
        assert_eq!(parity(json!(["-n"]), help).expect("equal switches"), 1);
        for flags in [json!([]), json!(["-n", "-x"])] {
            let error = parity(flags, help).expect_err("contract drift").to_string();
            assert!(error.contains("flags mismatch"), "{error}");
        }
        for help in [
            help.replace("  -n       preview\n", ""),
            help.replace("  -h ", "  -x       extra\n  -h "),
        ] {
            let error = parity(json!(["-n"]), &help)
                .expect_err("help drift")
                .to_string();
            assert!(error.contains("help mismatch"), "{error}");
        }
    }

    #[test]
    fn documents_use_only_published_switches() {
        let schema = super::parse_schema(&json!({
            "globalFlags": [{ "name": "-z", "type": "boolean" }],
            "commands": [
                { "path": ["shelf"], "input": { "flags": [] } },
                { "path": ["shelf", "restore"], "input": { "flags": [
                    { "name": "-p", "type": "boolean" },
                    { "name": "-c", "type": "string" }
                ] } }
            ]
        }))
        .expect("schema");
        for good in [
            "Run `sd shelf restore -p -c <-x> -z`, not `tool -k`.",
            "sd shelf restore [-p] -c \"-x\" | jq -r .data # -k",
            "sd shelf restore -- -k",
            "The word sd alone, -k",
        ] {
            let problems = super::document_switch_problems("sample.md", good, &schema);
            assert!(problems.is_empty(), "{problems:?}");
        }
        for bad in [
            "text\n`sd shelf restore <id> -k`",
            "\n| `sd shelf restore [-p/-k]` |",
        ] {
            let problems = super::document_switch_problems("sample.md", bad, &schema);
            assert_eq!(
                problems,
                ["sample.md:2: `sd shelf restore` has no switch `-k`"]
            );
        }
    }

    #[test]
    fn validates_top_level_help_switches() {
        let valid_top_level = concat!(
            "    let lines = vec![\n",
            "        \"Usage:\".to_owned(),\n",
            "        \"  sd [options] [command]\".to_owned(),\n",
            "        \"Options:\".to_owned(),\n",
            "        \"  -g <key>=<value>  override one config key\".to_owned(),\n",
            "        \"  -V                output the version number\".to_owned(),\n",
            "        \"  -h                display help for command\".to_owned(),\n",
            "    ];\n",
        );
        super::validate_rust_help_source("src/core/help.rs", valid_top_level)
            .expect("valid single-letter top-level help must pass");

        for bad_source in [
            "\"Options:\".to_owned(),\n\"  -V, --version  output version\".to_owned(),\n",
            "\"Options:\".to_owned(),\n\"  --home <dir>  override home\".to_owned(),\n",
            "\"Usage:\".to_owned(),\n\"  sd [-home <dir>] [command]\".to_owned(),\n",
            "const HELP: &str = \"Usage: sd <cmd>\\n\\nOptions:\\n  -h, --help  help\\n\";",
        ] {
            assert!(
                super::validate_rust_help_source("src/core/help.rs", bad_source).is_err(),
                "expected invalid Rust help source `{bad_source}` to be rejected"
            );
        }
    }

    /// Cargo does not rebuild for a new `CARGO_MANIFEST_DIR`, so every crate that compiles in its
    /// path must also name the variable that Cargo does track.
    #[test]
    fn crates_with_compiled_paths_rebuild_for_another_checkout() {
        fn rust_files(directory: &std::path::Path, found: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(directory).expect("read source directory") {
                let path = entry.expect("read source entry").path();
                if path.is_dir() {
                    rust_files(&path, found);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    found.push(path);
                }
            }
        }

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask has a repository parent");
        let mut files = vec![root.join("build.rs")];
        for directory in ["src", "tests", "tools", "ui-contract", "windows", "xtask"] {
            rust_files(&root.join(directory), &mut files);
        }
        // The first matching prefix owns the file.
        let owners: [(&str, &[&str]); 6] = [
            ("build.rs", &["build.rs"]),
            ("windows/tests/", &["windows/tests/integration.rs"]),
            ("windows/src/", &["windows/src/lib.rs"]),
            (
                "tests/",
                &["tests/integration.rs", "tests/support/filter_fixture.rs"],
            ),
            ("xtask/src/", &["xtask/src/catalogs.rs"]),
            ("src/", &["src/lib.rs"]),
        ];
        let mut checked = 0;
        for file in files {
            let source = fs::read_to_string(&file).expect("read Rust source");
            if !source.contains("env!(\"CARGO_MANIFEST_DIR\")") {
                continue;
            }
            let relative = file
                .strip_prefix(root)
                .expect("source is in the repository")
                .to_string_lossy()
                .replace('\\', "/");
            let (_, crate_roots) = owners
                .iter()
                .find(|(prefix, _)| relative.starts_with(prefix))
                .unwrap_or_else(|| panic!("no crate root is registered for {relative}"));
            for crate_root in *crate_roots {
                let text = fs::read_to_string(root.join(crate_root)).expect("read crate root");
                assert!(
                    text.contains("option_env!(\"SODA_WORKSPACE_ROOT\")"),
                    "{relative} compiles in its path, so {crate_root} must name SODA_WORKSPACE_ROOT"
                );
            }
            checked += 1;
        }
        assert!(checked > 0, "the scan must find compiled paths");
        let config =
            fs::read_to_string(root.join(".cargo").join("config.toml")).expect("read Cargo config");
        assert!(config.contains("SODA_WORKSPACE_ROOT = { value = \"\", relative = true"));
    }
}
