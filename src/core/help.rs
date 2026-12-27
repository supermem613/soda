use serde_json::Value;

const TOP_LEVEL_DESCRIPTION: &str = "Agent-first version control for ordinary git repos";
const GROUPS: &[(&str, &str)] = &[
    ("worktree", "Workspace"),
    ("change", "Changelists"),
    ("repo", "Branches and sync"),
    ("history", "History and files"),
    ("artifacts", "Artifacts"),
    ("sidequest", "Sidequests"),
    ("meta", "Setup and help"),
    ("main", "Other"),
];

pub fn render_top_level() -> Result<String, String> {
    let catalog = crate::schema::catalog().map_err(schema_error)?;
    let commands = catalog
        .get("commands")
        .and_then(Value::as_array)
        .ok_or_else(|| "schema catalog commands must be an array".to_owned())?;
    let mut roots = commands
        .iter()
        .filter(|command| command_path(command).is_some_and(|path| path.len() == 1))
        .collect::<Vec<_>>();
    roots.sort_by(|left, right| command_name(left).cmp(command_name(right)));

    let mut lines = vec![
        "Usage:".to_owned(),
        "  sd [options] [command]".to_owned(),
        "  sd help [command]".to_owned(),
        String::new(),
        TOP_LEVEL_DESCRIPTION.to_owned(),
        String::new(),
        "Options:".to_owned(),
        "  -g <key>=<value>  override one config key for this command (repeatable)".to_owned(),
        "  -V                output the version number".to_owned(),
        "  -h                display help for command".to_owned(),
        String::new(),
        "Commands:".to_owned(),
    ];

    for (route, title) in GROUPS {
        let group = roots
            .iter()
            .filter(|command| command_route(command_name(command)) == *route)
            .copied()
            .collect::<Vec<_>>();
        if group.is_empty() {
            continue;
        }
        lines.push(String::new());
        lines.push(format!("  == {title} =="));
        for (index, command) in group.iter().enumerate() {
            lines.extend(command_card(command)?);
            if index + 1 < group.len() {
                lines.push(String::new());
            }
        }
    }

    lines.push(String::new());
    lines.push("Path selectors (for multi-file commands, resolved relative to cwd):".to_owned());
    lines.push(
        "  dir/...   recursive (matches all files under dir/ including subdirectories)".to_owned(),
    );
    lines.push("  dir/*     single directory (matches direct children of dir/ only)".to_owned());
    lines.push(
        "  . / ...   recursive under cwd; * matches one segment; ? matches one character"
            .to_owned(),
    );
    lines.push("  dir/      rejected by assign/diff/chunks/revert (use dir/... or dir/*); recursive in opened/files/print/filelog/remove/rewind".to_owned());
    lines.push(String::new());
    lines.push("Run 'sd help <command>' for details on a command.".to_owned());
    Ok(format!("{}\n", lines.join("\n")))
}

pub fn render_command(command_name: &str) -> Result<String, String> {
    let catalog = crate::schema::catalog().map_err(schema_error)?;
    let commands = catalog
        .get("commands")
        .and_then(Value::as_array)
        .ok_or_else(|| "schema catalog commands must be an array".to_owned())?;
    let spec = commands.iter().find(|command| {
        command_path(command).is_some_and(|path| {
            path.len() == 1 && path.first().and_then(Value::as_str) == Some(command_name)
        })
    });
    let Some(spec) = spec else {
        return Err(format!("unknown topic: {command_name}"));
    };

    let arguments = spec
        .get("arguments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let positionals = spec
        .pointer("/input/positionals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let usage_arguments = arguments
        .iter()
        .enumerate()
        .filter_map(|(index, argument)| {
            let name = argument.get("name")?.as_str()?;
            let required = positionals
                .get(index)
                .and_then(|positional| positional.get("required"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Some(if required {
                format!("<{name}>")
            } else {
                format!("[{name}]")
            })
        })
        .collect::<Vec<_>>();
    let usage = spec
        .get("usage")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            std::iter::once(command_name.to_owned())
                .chain(usage_arguments)
                .collect::<Vec<_>>()
                .join(" ")
        });

    let mut lines = vec!["Usage:".to_owned(), format!("  sd {usage}")];
    if let Some(description) = spec
        .get("description")
        .or_else(|| spec.get("summary"))
        .and_then(Value::as_str)
    {
        lines.push(String::new());
        lines.push("Description".to_owned());
        lines.push(description.to_owned());
    }

    lines.push(String::new());
    lines.push("Arguments".to_owned());
    if arguments.is_empty() {
        lines.push("None.".to_owned());
    } else {
        for argument in &arguments {
            let name = string_field(argument, "name")?;
            let summary = string_field(argument, "summary")?;
            lines.push(format!("- {name}: {summary}"));
        }
    }

    lines.push(String::new());
    lines.push("Flags".to_owned());
    let flags = spec
        .pointer("/input/flags")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if flags.is_empty() {
        lines.push("None.".to_owned());
    } else {
        for flag in &flags {
            lines.push(format_flag(flag)?);
        }
    }

    let children = commands
        .iter()
        .filter(|command| {
            command_path(command).is_some_and(|path| {
                path.len() > 1 && path.first().and_then(Value::as_str) == Some(command_name)
            })
        })
        .collect::<Vec<_>>();
    if !children.is_empty() {
        lines.push(String::new());
        lines.push("Subcommands".to_owned());
        for child in children {
            lines.extend(format_subcommand(child)?);
        }
    }

    let labeled_examples = array_field(spec, "labeledExamples");
    let labeled_commands = labeled_examples
        .iter()
        .filter_map(|example| example.get("command").and_then(Value::as_str))
        .collect::<Vec<_>>();
    let mut examples = labeled_examples;
    examples.extend(array_field(spec, "examples").into_iter().filter(|example| {
        example
            .as_str()
            .is_none_or(|command| !labeled_commands.contains(&command))
    }));
    append_section(&mut lines, "Examples", examples.iter().map(format_example))?;
    append_string_section(
        &mut lines,
        "Critical cases",
        array_field(spec, "criticalCases"),
    )?;
    append_string_section(&mut lines, "Pitfalls", array_field(spec, "pitfalls"))?;
    append_section(
        &mut lines,
        "See also",
        array_field(spec, "seeAlso").iter().map(format_see_also),
    )?;
    append_section(
        &mut lines,
        "Exit codes",
        array_field(spec, "exitCodes").iter().map(format_exit_code),
    )?;

    Ok(format!("{}\n", lines.join("\n")))
}

pub fn render_command_usage(command_name: &str) -> Result<String, String> {
    let catalog = crate::schema::catalog().map_err(schema_error)?;
    let commands = catalog
        .get("commands")
        .and_then(Value::as_array)
        .ok_or_else(|| "schema catalog commands must be an array".to_owned())?;
    let spec = commands
        .iter()
        .find(|command| {
            command_path(command).is_some_and(|path| {
                path.len() == 1 && path.first().and_then(Value::as_str) == Some(command_name)
            })
        })
        .ok_or_else(|| format!("unknown command '{command_name}'"))?;
    let usage = top_level_usage(command_name)
        .ok_or_else(|| format!("missing top-level help usage for '{command_name}'"))?;
    let description = spec
        .get("description")
        .or_else(|| spec.get("summary"))
        .and_then(Value::as_str)
        .ok_or_else(|| format!("command '{command_name}' is missing a description"))?;
    let mut lines = vec![format!("Usage: sd {usage}"), String::new()];
    lines.extend(wrap_words(description, 80));
    lines.push(String::new());
    lines.push("Options:".to_owned());

    let mut options = spec
        .pointer("/input/flags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|flag| {
            let name = string_field(flag, "name")?;
            let value = flag.get("value").and_then(Value::as_str);
            let usage = value.map_or_else(|| name.to_owned(), |value| format!("{name} {value}"));
            let summary = string_field(flag, "summary")?.trim_end_matches('.');
            Ok((usage, summary.to_owned()))
        })
        .collect::<Result<Vec<_>, String>>()?;
    options.push(("-h".to_owned(), "display help for command".to_owned()));
    let option_width = options
        .iter()
        .map(|(usage, _)| usage.len())
        .max()
        .unwrap_or(2);
    let summary_width = 80usize.saturating_sub(option_width + 4).max(1);
    for (usage, summary) in options {
        let wrapped = wrap_words(&summary, summary_width);
        lines.push(format!(
            "  {usage:<option_width$}  {}",
            wrapped.first().map(String::as_str).unwrap_or("")
        ));
        lines.extend(
            wrapped
                .into_iter()
                .skip(1)
                .map(|line| format!("  {:option_width$}  {line}", "")),
        );
    }
    Ok(format!("{}\n", lines.join("\n")))
}

fn command_card(command: &Value) -> Result<Vec<String>, String> {
    let name = command_name(command);
    let usage = top_level_usage(name)
        .ok_or_else(|| format!("missing top-level help usage for '{name}'"))?;
    let summary = command
        .get("description")
        .or_else(|| command.get("summary"))
        .and_then(Value::as_str)
        .ok_or_else(|| format!("command '{name}' is missing a summary"))?;
    let usage_lines = wrap_words(usage, 96);
    let summary_lines = wrap_words(summary, 94);
    let mut lines = vec![format!("  - {}", usage_lines[0])];
    lines.extend(
        usage_lines
            .into_iter()
            .skip(1)
            .map(|line| format!("    {line}")),
    );
    lines.extend(summary_lines.into_iter().map(|line| format!("    {line}")));
    Ok(lines)
}

fn format_subcommand(spec: &Value) -> Result<Vec<String>, String> {
    let path = command_path(spec).ok_or_else(|| "command is missing path".to_owned())?;
    let name = path
        .iter()
        .skip(1)
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    let arguments = array_field(spec, "arguments");
    let positionals = spec
        .pointer("/input/positionals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let usage_arguments = arguments
        .iter()
        .enumerate()
        .map(|(index, argument)| {
            let argument_name = string_field(argument, "name")?;
            let required = positionals
                .get(index)
                .and_then(|positional| positional.get("required"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(if required {
                format!("<{argument_name}>")
            } else {
                format!("[{argument_name}]")
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let summary = string_field(spec, "summary")?;
    let usage = std::iter::once(name)
        .chain(usage_arguments)
        .collect::<Vec<_>>()
        .join(" ");
    let mut lines = vec![format!("- {usage}: {summary}")];
    for flag in spec
        .pointer("/input/flags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        lines.push(format!("  {}", format_flag(flag)?));
    }
    Ok(lines)
}

fn format_flag(flag: &Value) -> Result<String, String> {
    let name = string_field(flag, "name")?;
    let summary = string_field(flag, "summary")?;
    let usage = flag
        .get("value")
        .and_then(Value::as_str)
        .map_or_else(|| name.to_owned(), |value| format!("{name} {value}"));
    Ok(format!("- {usage}: {summary}"))
}

fn format_example(example: &&Value) -> Result<String, String> {
    if let Some(command) = example.as_str() {
        return Ok(format!("- sd {command}"));
    }
    Ok(format!(
        "- {}: sd {}",
        string_field(example, "label")?,
        string_field(example, "command")?
    ))
}

fn format_see_also(link: &&Value) -> Result<String, String> {
    if let Some(command) = link.as_str() {
        return Ok(format!("- {command}"));
    }
    Ok(format!(
        "- {}: {}",
        string_field(link, "label")?,
        string_field(link, "command")?
    ))
}

fn format_exit_code(exit_code: &&Value) -> Result<String, String> {
    let code = exit_code
        .get("code")
        .and_then(Value::as_i64)
        .ok_or_else(|| "exit code is missing code".to_owned())?;
    Ok(format!("- {code}: {}", string_field(exit_code, "summary")?))
}

fn append_string_section(
    lines: &mut Vec<String>,
    title: &str,
    values: Vec<&Value>,
) -> Result<(), String> {
    append_section(
        lines,
        title,
        values.iter().map(|value| {
            value
                .as_str()
                .map(|text| format!("- {text}"))
                .ok_or_else(|| format!("{title} entry must be a string"))
        }),
    )
}

fn append_section(
    lines: &mut Vec<String>,
    title: &str,
    values: impl Iterator<Item = Result<String, String>>,
) -> Result<(), String> {
    let values = values.collect::<Result<Vec<_>, _>>()?;
    if !values.is_empty() {
        lines.push(String::new());
        lines.push(title.to_owned());
        lines.extend(values);
    }
    Ok(())
}

fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            current.push_str(word);
        } else if current.len() + 1 + word.len() <= width {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(current);
            current = word.to_owned();
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn array_field<'a>(value: &'a Value, field: &str) -> Vec<&'a Value> {
    value
        .get(field)
        .and_then(Value::as_array)
        .map(|values| values.iter().collect())
        .unwrap_or_default()
}

fn string_field<'a>(value: &'a Value, field: &str) -> Result<&'a str, String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("schema field '{field}' must be a string"))
}

fn command_path(command: &Value) -> Option<&Vec<Value>> {
    command.get("path")?.as_array()
}

fn command_name(command: &Value) -> &str {
    command_path(command)
        .and_then(|path| path.first())
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn schema_error(error: crate::schema::SchemaError) -> String {
    match error {
        crate::schema::SchemaError::Invalid(message) => message,
    }
}

fn command_route(command: &str) -> &'static str {
    match command {
        "opened" | "status" | "diff" | "chunks" | "conflicts" => "worktree",
        "change" | "abort" | "chunk" | "continue" | "assign" | "move" | "remove" | "resolve"
        | "revert" | "shelf" | "submit" | "unsubmit" => "change",
        "reword" | "describe" | "annotate" | "filelog" | "history" | "files" | "label"
        | "labels" | "print" | "redo" | "undo" => "history",
        "apply" | "materialize" | "pack" | "tdiff" | "vdiff" => "artifacts",
        "sidequest" => "sidequest",
        "config" | "doctor" | "repair" | "journal" | "report" | "recovery" | "schema"
        | "update" | "help" => "meta",
        "clone" | "connect" | "init" | "uninit" | "merge" | "pull" | "push" | "clean"
        | "rewind" | "stream" | "sync" => "repo",
        _ => "main",
    }
}

fn top_level_usage(command: &str) -> Option<&'static str> {
    Some(match command {
        "abort" => "abort [options]",
        "annotate" => "annotate [options] <path>",
        "apply" => "apply [options] <file>",
        "assign" => "assign [options] <files...>",
        "change" => "change [options] [cl]",
        "chunk" => "chunk [options] <spec>",
        "chunks" => "chunks [options] [file]",
        "clean" => "clean [options]",
        "clone" => "clone [options] <remote> [path]",
        "config" => "config [options] [op] [args...]",
        "conflicts" => "conflicts [options]",
        "connect" => "connect [options] <remote> [path]",
        "continue" => "continue [options]",
        "describe" => "describe [options] <cls...>",
        "dev" => "dev [options] [command]",
        "diff" => "diff [options] [files...]",
        "doctor" => "doctor [options]",
        "filelog" => "filelog [options] <files...>",
        "files" => "files [options] <pattern...>",
        "help" => "help [options] [topic]",
        "history" => "history [options] [paths...]",
        "hooks" => "hooks [options] [command]",
        "init" => "init [options] [path]",
        "journal" => "journal [options] [op]",
        "label" => "label [options] [name]",
        "labels" => "labels [options] [pattern]",
        "materialize" => "materialize [options] <path>",
        "merge" => "merge [options] [stream]",
        "move" => "move [options] <source...> <destination>",
        "opened" => "opened [options] [path]",
        "pack" => "pack [options] [change]",
        "print" => "print [options] <files...>",
        "pull" => "pull [options] [branch]",
        "push" => "push [options] [branch]",
        "recovery" => "recovery [options] [op] [event-id]",
        "redo" => "redo [options] <eventId>",
        "remove" => "remove [-u] [-n] [-c <cl>] <path...>",
        "repair" => "repair [options]",
        "report" => "report [options] [op] [zip]",
        "resolve" => "resolve [options] <file>",
        "revert" => "revert [options] [files...]",
        "rewind" => "rewind [options] <path@rev>",
        "reword" => "reword [options] [commit-ish]",
        "schema" => "schema [options] [path...]",
        "shelf" => "shelf [options] [command]",
        "sidequest" => "sidequest [options] [op] [name]",
        "status" => "status [options]",
        "stream" => "stream [options]",
        "submit" => "submit [options] [files...]",
        "sync" => "sync [options]",
        "tdiff" => "tdiff [options] [target]",
        "undo" => "undo [options] <eventId>",
        "uninit" => "uninit [options]",
        "unsubmit" => "unsubmit [options]",
        "update" => "update [options]",
        "vdiff" => "vdiff [options] [target]",
        _ => return None,
    })
}
