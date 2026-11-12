use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

#[derive(Debug, Clone, Eq, PartialEq)]
struct Diagnostic {
    rule: &'static str,
    message: &'static str,
    line: usize,
    column: usize,
}

#[derive(Debug, Clone, Eq, Ord, PartialEq, PartialOrd)]
struct BaselineKey {
    path: String,
    rule: String,
    anchor_hex: String,
}

#[derive(Debug)]
struct Finding {
    path: String,
    diagnostic: Diagnostic,
    baseline_key: BaselineKey,
}

#[derive(Default)]
struct LintVisitor {
    diagnostics: Vec<Diagnostic>,
    serde_json_value_aliases: HashSet<String>,
    process_api_aliases: HashSet<String>,
    environment_module_aliases: HashSet<String>,
    environment_function_aliases: HashSet<String>,
    alias_scope_stack: Vec<AliasScopeSnapshot>,
    allow_process_spawn: bool,
    allow_configured_credential_helper: bool,
    allow_platform_environment: bool,
    external_environment_keys: &'static [&'static str],
    in_input_type: bool,
    in_borrowed_type: bool,
}

#[derive(Debug)]
struct AliasScopeSnapshot {
    serde_json_value_aliases: HashSet<String>,
    process_api_aliases: HashSet<String>,
    environment_module_aliases: HashSet<String>,
    environment_function_aliases: HashSet<String>,
}

impl LintVisitor {
    fn push_alias_scope(&mut self) {
        self.alias_scope_stack.push(AliasScopeSnapshot {
            serde_json_value_aliases: self.serde_json_value_aliases.clone(),
            process_api_aliases: self.process_api_aliases.clone(),
            environment_module_aliases: self.environment_module_aliases.clone(),
            environment_function_aliases: self.environment_function_aliases.clone(),
        });
    }

    fn pop_alias_scope(&mut self) {
        let snapshot = self
            .alias_scope_stack
            .pop()
            .expect("alias scope stack must contain the active scope");
        self.serde_json_value_aliases = snapshot.serde_json_value_aliases;
        self.process_api_aliases = snapshot.process_api_aliases;
        self.environment_module_aliases = snapshot.environment_module_aliases;
        self.environment_function_aliases = snapshot.environment_function_aliases;
    }

    fn enter_module_scope(&mut self, items: &[syn::Item]) {
        self.push_alias_scope();
        self.serde_json_value_aliases.clear();
        self.process_api_aliases.clear();
        self.environment_module_aliases.clear();
        self.environment_function_aliases.clear();
        for item in items {
            if let syn::Item::Use(node) = item {
                self.collect_aliases_from_use(node);
            }
        }
    }

    fn enter_block_scope(&mut self, block: &syn::Block) {
        self.push_alias_scope();
        for statement in &block.stmts {
            if let syn::Stmt::Item(syn::Item::Use(node)) = statement {
                let mut bound_names = HashSet::new();
                collect_use_bound_names(&node.tree, &mut Vec::new(), &mut bound_names);
                for name in bound_names {
                    self.serde_json_value_aliases.remove(&name);
                    self.process_api_aliases.remove(&name);
                    self.environment_module_aliases.remove(&name);
                    self.environment_function_aliases.remove(&name);
                }
                self.collect_aliases_from_use(node);
            }
        }
    }

    fn collect_aliases_from_use(&mut self, node: &syn::ItemUse) {
        collect_serde_json_value_aliases(
            &node.tree,
            &mut Vec::new(),
            &mut self.serde_json_value_aliases,
        );
        collect_process_api_aliases(&node.tree, &mut Vec::new(), &mut self.process_api_aliases);
        collect_environment_module_aliases(
            &node.tree,
            &mut Vec::new(),
            &mut self.environment_module_aliases,
        );
        collect_environment_function_aliases(
            &node.tree,
            &mut Vec::new(),
            &mut self.environment_function_aliases,
        );
    }
}

fn diagnostic(rule: &'static str, message: &'static str, span: proc_macro2::Span) -> Diagnostic {
    let start = span.start();
    Diagnostic {
        rule,
        message,
        line: start.line,
        column: start.column + 1,
    }
}

impl<'ast> Visit<'ast> for LintVisitor {
    fn visit_file(&mut self, node: &'ast syn::File) {
        self.enter_module_scope(&node.items);
        visit::visit_file(self, node);
        self.pop_alias_scope();
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if let Some((_, items)) = &node.content {
            self.enter_module_scope(items);
            visit::visit_item_mod(self, node);
            self.pop_alias_scope();
        } else {
            self.push_alias_scope();
            self.serde_json_value_aliases.clear();
            self.process_api_aliases.clear();
            self.environment_module_aliases.clear();
            self.environment_function_aliases.clear();
            visit::visit_item_mod(self, node);
            self.pop_alias_scope();
        }
    }

    fn visit_block(&mut self, node: &'ast syn::Block) {
        self.enter_block_scope(node);
        visit::visit_block(self, node);
        self.pop_alias_scope();
    }

    fn visit_expr_unsafe(&mut self, node: &'ast syn::ExprUnsafe) {
        self.diagnostics.push(diagnostic(
            "no-unsafe-code",
            "use safe Rust instead of introducing an unsafe block",
            node.span(),
        ));
        visit::visit_expr_unsafe(self, node);
    }

    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        if !self.allow_configured_credential_helper
            && use_tree_contains_name(&node.tree, "CredentialHelper")
        {
            self.diagnostics.push(diagnostic(
                "credential-helper-scope",
                "keep configured Git credential helper use in the HTTPS auth provider",
                node.span(),
            ));
        }
        visit::visit_item_use(self, node);
    }

    fn visit_fn_arg(&mut self, node: &'ast syn::FnArg) {
        if matches!(node, syn::FnArg::Typed(_)) {
            self.in_input_type = true;
            visit::visit_fn_arg(self, node);
            self.in_input_type = false;
        } else {
            visit::visit_fn_arg(self, node);
        }
    }

    fn visit_type_reference(&mut self, node: &'ast syn::TypeReference) {
        let previous = self.in_borrowed_type;
        self.in_borrowed_type = true;
        visit::visit_type_reference(self, node);
        self.in_borrowed_type = previous;
    }

    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        if !self.allow_configured_credential_helper
            && node
                .path
                .segments
                .iter()
                .any(|segment| segment.ident == "CredentialHelper")
        {
            self.diagnostics.push(diagnostic(
                "credential-helper-scope",
                "keep configured Git credential helper use in the HTTPS auth provider",
                node.span(),
            ));
        }
        let mut segments = node.path.segments.iter().rev();
        let value = segments.next().map(|segment| segment.ident.to_string());
        let module = segments.next().map(|segment| segment.ident.to_string());
        let is_serde_json_value =
            value.as_deref() == Some("Value") && module.as_deref() == Some("serde_json");
        let is_imported_value = node.path.segments.len() == 1
            && value
                .as_deref()
                .is_some_and(|name| self.serde_json_value_aliases.contains(name));
        if self.in_input_type
            && !self.in_borrowed_type
            && (is_serde_json_value || is_imported_value)
        {
            self.diagnostics.push(diagnostic(
                "no-unvalidated-payload",
                "deserialize into a typed payload instead of accepting serde_json::Value",
                node.span(),
            ));
        }
        if !self.allow_process_spawn && is_process_api_path(&node.path, &self.process_api_aliases) {
            self.diagnostics.push(diagnostic(
                "no-process-spawn",
                "keep child-process execution out of the Rust product boundary",
                node.span(),
            ));
        }
        visit::visit_type_path(self, node);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if !self.allow_configured_credential_helper
            && node
                .path
                .segments
                .iter()
                .any(|segment| segment.ident == "CredentialHelper")
        {
            self.diagnostics.push(diagnostic(
                "credential-helper-scope",
                "keep configured Git credential helper use in the HTTPS auth provider",
                node.span(),
            ));
        }
        if !self.allow_process_spawn && is_process_api_path(&node.path, &self.process_api_aliases) {
            self.diagnostics.push(diagnostic(
                "no-process-spawn",
                "keep child-process execution out of the Rust product boundary",
                node.span(),
            ));
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if self.allow_process_spawn && process_program_is_literal(node, &self.process_api_aliases) {
            self.diagnostics.push(diagnostic(
                "no-process-spawn",
                "use only the executable resolved by the approved process boundary",
                node.span(),
            ));
        }
        if let syn::Expr::Path(path) = node.func.as_ref() {
            if !self.allow_platform_environment
                && !is_external_environment_read(node, self.external_environment_keys)
                && is_environment_function_path(
                    &path.path,
                    &self.environment_module_aliases,
                    &self.environment_function_aliases,
                )
            {
                self.diagnostics.push(diagnostic(
                    "no-environment-config",
                    "read configuration through explicit inputs instead of process environment variables",
                    node.span(),
                ));
            }
        }
        visit::visit_expr_call(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if let Some(name) = node
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string())
        {
            if matches!(name.as_str(), "print" | "println" | "eprint" | "eprintln") {
                self.diagnostics.push(diagnostic(
                    "no-production-output",
                    "return structured output instead of writing directly to stdout or stderr",
                    node.span(),
                ));
            }
        }
        visit::visit_macro(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if !self.allow_configured_credential_helper && node.method == "credential_helper" {
            self.diagnostics.push(diagnostic(
                "credential-helper-scope",
                "keep configured Git credential helper use in the HTTPS auth provider",
                node.span(),
            ));
        }
        if matches!(node.method.to_string().as_str(), "unwrap" | "expect") {
            self.diagnostics.push(diagnostic(
                "no-unchecked-failure",
                "propagate or classify the failure instead of discarding its recovery path",
                node.span(),
            ));
        }
        visit::visit_expr_method_call(self, node);
    }
}

fn collect_serde_json_value_aliases(
    tree: &syn::UseTree,
    prefix: &mut Vec<String>,
    aliases: &mut HashSet<String>,
) {
    match tree {
        syn::UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            collect_serde_json_value_aliases(&path.tree, prefix, aliases);
            prefix.pop();
        }
        syn::UseTree::Name(name) => {
            if prefix.len() == 1 && prefix[0] == "serde_json" && name.ident == "Value" {
                aliases.insert(name.ident.to_string());
            }
        }
        syn::UseTree::Rename(rename) => {
            if prefix.len() == 1 && prefix[0] == "serde_json" && rename.ident == "Value" {
                aliases.insert(rename.rename.to_string());
            }
        }
        syn::UseTree::Group(group) => {
            for item in &group.items {
                collect_serde_json_value_aliases(item, prefix, aliases);
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

fn use_tree_contains_name(tree: &syn::UseTree, name: &str) -> bool {
    match tree {
        syn::UseTree::Path(path) => use_tree_contains_name(&path.tree, name),
        syn::UseTree::Name(import) => import.ident == name,
        syn::UseTree::Rename(import) => import.ident == name,
        syn::UseTree::Group(group) => group
            .items
            .iter()
            .any(|item| use_tree_contains_name(item, name)),
        syn::UseTree::Glob(_) => false,
    }
}

fn collect_use_bound_names(
    tree: &syn::UseTree,
    prefix: &mut Vec<String>,
    names: &mut HashSet<String>,
) {
    match tree {
        syn::UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            collect_use_bound_names(&path.tree, prefix, names);
            prefix.pop();
        }
        syn::UseTree::Name(name) => {
            if name.ident == "self" {
                if let Some(imported_module) = prefix.last() {
                    names.insert(imported_module.clone());
                }
            } else {
                names.insert(name.ident.to_string());
            }
        }
        syn::UseTree::Rename(rename) => {
            names.insert(rename.rename.to_string());
        }
        syn::UseTree::Group(group) => {
            for item in &group.items {
                collect_use_bound_names(item, prefix, names);
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

fn collect_process_api_aliases(
    tree: &syn::UseTree,
    prefix: &mut Vec<String>,
    aliases: &mut HashSet<String>,
) {
    collect_named_aliases(
        tree,
        prefix,
        &["std", "process"],
        &[
            "Command",
            "Stdio",
            "Child",
            "ChildStdin",
            "ChildStdout",
            "ChildStderr",
        ],
        aliases,
    );
    collect_named_aliases(tree, prefix, &["windows_spawn"], &["Command"], aliases);
}

fn collect_environment_module_aliases(
    tree: &syn::UseTree,
    prefix: &mut Vec<String>,
    aliases: &mut HashSet<String>,
) {
    collect_named_aliases(tree, prefix, &["std"], &["env"], aliases);
}

fn collect_environment_function_aliases(
    tree: &syn::UseTree,
    prefix: &mut Vec<String>,
    aliases: &mut HashSet<String>,
) {
    collect_named_aliases(
        tree,
        prefix,
        &["std", "env"],
        &["var", "var_os", "vars", "vars_os", "set_var", "remove_var"],
        aliases,
    );
}

fn collect_named_aliases(
    tree: &syn::UseTree,
    prefix: &mut Vec<String>,
    expected_prefix: &[&str],
    expected_names: &[&str],
    aliases: &mut HashSet<String>,
) {
    match tree {
        syn::UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            collect_named_aliases(&path.tree, prefix, expected_prefix, expected_names, aliases);
            prefix.pop();
        }
        syn::UseTree::Name(name) => {
            if prefix == expected_prefix
                && expected_names
                    .iter()
                    .any(|expected| name.ident == *expected)
            {
                aliases.insert(name.ident.to_string());
            }
        }
        syn::UseTree::Rename(rename) => {
            if prefix == expected_prefix
                && expected_names
                    .iter()
                    .any(|expected| rename.ident == *expected)
            {
                aliases.insert(rename.rename.to_string());
            }
        }
        syn::UseTree::Group(group) => {
            for item in &group.items {
                collect_named_aliases(item, prefix, expected_prefix, expected_names, aliases);
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

fn is_process_api_path(path: &syn::Path, aliases: &HashSet<String>) -> bool {
    let segments: Vec<_> = path
        .segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect();
    let is_process_type = |name: &str| {
        matches!(
            name,
            "Command" | "Stdio" | "Child" | "ChildStdin" | "ChildStdout" | "ChildStderr"
        )
    };
    segments.iter().any(|segment| aliases.contains(segment))
        || segments.windows(3).any(|window| {
            window[0] == "std" && window[1] == "process" && is_process_type(&window[2])
        })
        || segments
            .windows(2)
            .any(|window| window[0] == "windows_spawn" && window[1] == "Command")
}

fn process_program_is_literal(call: &syn::ExprCall, aliases: &HashSet<String>) -> bool {
    let syn::Expr::Path(path) = call.func.as_ref() else {
        return false;
    };
    if path
        .path
        .segments
        .last()
        .is_none_or(|segment| segment.ident != "new")
    {
        return false;
    }
    let mut command_path = path.path.clone();
    command_path.segments.pop();
    if !is_process_api_path(&command_path, aliases) {
        return false;
    }
    matches!(
        call.args.first(),
        Some(syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(_),
            ..
        }))
    )
}

fn is_environment_function_path(
    path: &syn::Path,
    module_aliases: &HashSet<String>,
    function_aliases: &HashSet<String>,
) -> bool {
    let segments: Vec<_> = path
        .segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect();
    let Some(name) = segments.last() else {
        return false;
    };
    if segments.len() == 1 && function_aliases.contains(name) {
        return true;
    }
    let is_forbidden_function = matches!(
        name.as_str(),
        "var" | "var_os" | "vars" | "vars_os" | "set_var" | "remove_var"
    );
    if !is_forbidden_function {
        return false;
    }
    (segments.len() == 2 && module_aliases.contains(&segments[0]))
        || (segments.len() == 3 && segments[0] == "std" && segments[1] == "env")
}

fn is_external_environment_read(call: &syn::ExprCall, keys: &[&str]) -> bool {
    let syn::Expr::Path(function) = call.func.as_ref() else {
        return false;
    };
    let segments = &function.path.segments;
    if segments.len() != 3
        || segments[0].ident != "std"
        || segments[1].ident != "env"
        || (segments[2].ident != "var" && segments[2].ident != "var_os")
        || call.args.len() != 1
    {
        return false;
    }
    matches!(
        call.args.first(),
        Some(syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(key),
            ..
        })) if keys.contains(&key.value().as_str())
    )
}

#[cfg(test)]
fn lint_source(source: &str) -> Result<Vec<Diagnostic>, String> {
    lint_source_with_policy(source, false, false, false, &[])
}

fn lint_source_at_path(path: &Path, source: &str) -> Result<Vec<Diagnostic>, String> {
    let update_process_path = Path::new("rust").join("src").join("update_process.rs");
    let owned_process_path = Path::new("rust").join("src").join("owned_process.rs");
    let native_vdiff_worker_path = Path::new("rust").join("src").join("review_vdiff.rs");
    let git_engine_path = Path::new("rust").join("src").join("git_engine.rs");
    let config_path = Path::new("rust").join("src").join("config.rs");
    let external_environment_keys: &'static [&'static str] =
        if path.ends_with(Path::new("rust").join("src").join("sidequest_fold.rs")) {
            &["EMAIL"]
        } else if path.ends_with(Path::new("rust").join("src").join("ssh_transport.rs")) {
            &[
                "GIT_SSH",
                "GIT_SSH_COMMAND",
                "GIT_CONFIG_GLOBAL",
                "GIT_CONFIG_SYSTEM",
                "GIT_CONFIG_NOSYSTEM",
            ]
        } else {
            &[]
        };
    lint_source_with_policy(
        source,
        path.ends_with(update_process_path)
            || path.ends_with(owned_process_path)
            || path.ends_with(native_vdiff_worker_path),
        path.ends_with(git_engine_path),
        path.ends_with(config_path),
        external_environment_keys,
    )
}

fn lint_source_with_policy(
    source: &str,
    allow_process_spawn: bool,
    allow_configured_credential_helper: bool,
    allow_platform_environment: bool,
    external_environment_keys: &'static [&'static str],
) -> Result<Vec<Diagnostic>, String> {
    let syntax = syn::parse_file(source).map_err(|error| format!("parse error: {error}"))?;
    let mut visitor = LintVisitor {
        allow_process_spawn,
        allow_configured_credential_helper,
        allow_platform_environment,
        external_environment_keys,
        ..LintVisitor::default()
    };
    visitor.visit_file(&syntax);
    Ok(visitor.diagnostics)
}

fn normalized_path(path: &Path) -> String {
    let current = env::current_dir().ok();
    let relative = current
        .as_deref()
        .and_then(|current| path.strip_prefix(current).ok())
        .unwrap_or(path);
    relative.to_string_lossy().replace('\\', "/")
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(DIGITS[(byte >> 4) as usize] as char);
        encoded.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    encoded
}

fn baseline_key(path: &Path, source: &str, diagnostic: &Diagnostic) -> BaselineKey {
    let anchor = source
        .lines()
        .nth(diagnostic.line.saturating_sub(1))
        .unwrap_or_default()
        .trim();
    BaselineKey {
        path: normalized_path(path),
        rule: diagnostic.rule.to_owned(),
        anchor_hex: hex_encode(anchor.as_bytes()),
    }
}

fn collect_rust_sources(path: &Path, sources: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        if path.extension().is_some_and(|extension| extension == "rs") {
            sources.push(path.to_path_buf());
        }
        return Ok(());
    }
    if !path.is_dir() {
        return Err(format!("{}: path does not exist", path.display()));
    }
    let entries = fs::read_dir(path)
        .map_err(|error| format!("{}: read directory error: {error}", path.display()))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("{}: read directory error: {error}", path.display()))?;
        collect_rust_sources(&entry.path(), sources)?;
    }
    Ok(())
}

fn collect_findings(paths: &[String]) -> Result<Vec<Finding>, String> {
    let mut sources = Vec::new();
    for raw_path in paths {
        collect_rust_sources(Path::new(raw_path), &mut sources)?;
    }
    sources.sort();
    if sources.is_empty() {
        return Err("no Rust source files found".to_owned());
    }

    let mut findings = Vec::new();
    for path in sources {
        let display = path.display().to_string();
        let source =
            fs::read_to_string(&path).map_err(|error| format!("{display}: read error: {error}"))?;
        let diagnostics =
            lint_source_at_path(&path, &source).map_err(|error| format!("{display}: {error}"))?;
        let normalized = normalized_path(&path);
        for diagnostic in diagnostics {
            findings.push(Finding {
                path: normalized.clone(),
                baseline_key: baseline_key(&path, &source, &diagnostic),
                diagnostic,
            });
        }
    }
    Ok(findings)
}

fn baseline_counts(findings: &[Finding]) -> BTreeMap<BaselineKey, usize> {
    let mut counts = BTreeMap::new();
    for finding in findings {
        *counts.entry(finding.baseline_key.clone()).or_insert(0) += 1;
    }
    counts
}

fn render_baseline(findings: &[Finding]) -> String {
    let mut output = String::from("# soda-lints baseline v1\n");
    for (key, count) in baseline_counts(findings) {
        for _ in 0..count {
            output.push_str(&key.path);
            output.push('\t');
            output.push_str(&key.rule);
            output.push('\t');
            output.push_str(&key.anchor_hex);
            output.push('\n');
        }
    }
    output
}

fn parse_baseline(source: &str) -> Result<BTreeMap<BaselineKey, usize>, String> {
    let mut counts = BTreeMap::new();
    for (index, line) in source.lines().enumerate() {
        if index == 0 {
            if line != "# soda-lints baseline v1" {
                return Err("unsupported soda-lints baseline header".to_owned());
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split('\t');
        let path = fields.next().unwrap_or_default();
        let rule = fields.next().unwrap_or_default();
        let anchor_hex = fields.next().unwrap_or_default();
        if path.is_empty()
            || rule.is_empty()
            || anchor_hex.is_empty()
            || fields.next().is_some()
            || !anchor_hex.len().is_multiple_of(2)
            || !anchor_hex.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(format!("invalid baseline entry at line {}", index + 1));
        }
        *counts
            .entry(BaselineKey {
                path: path.to_owned(),
                rule: rule.to_owned(),
                anchor_hex: anchor_hex.to_owned(),
            })
            .or_insert(0) += 1;
    }
    Ok(counts)
}

fn compare_baseline(
    findings: &[Finding],
    mut baseline: BTreeMap<BaselineKey, usize>,
) -> (Vec<usize>, BTreeMap<BaselineKey, usize>) {
    let mut new_findings = Vec::new();
    for (index, finding) in findings.iter().enumerate() {
        let Some(count) = baseline.get_mut(&finding.baseline_key) else {
            new_findings.push(index);
            continue;
        };
        *count -= 1;
        if *count == 0 {
            baseline.remove(&finding.baseline_key);
        }
    }
    (new_findings, baseline)
}

fn print_usage() {
    eprintln!(
        "usage: soda-lints check [--baseline <file>] <rust-source>...\n       soda-lints baseline <output> <rust-source>..."
    );
}

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let Some(command) = args.next() else {
        print_usage();
        return ExitCode::from(2);
    };
    let arguments = args.collect::<Vec<_>>();

    if command == "baseline" {
        let Some((output, paths)) = arguments.split_first() else {
            print_usage();
            return ExitCode::from(2);
        };
        if paths.is_empty() {
            print_usage();
            return ExitCode::from(2);
        }
        let findings = match collect_findings(paths) {
            Ok(findings) => findings,
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::from(2);
            }
        };
        if let Err(error) = fs::write(output, render_baseline(&findings)) {
            eprintln!("{output}: write error: {error}");
            return ExitCode::from(2);
        }
        return ExitCode::SUCCESS;
    }

    if command != "check" {
        print_usage();
        return ExitCode::from(2);
    }

    let (baseline_path, paths) = if arguments.first().is_some_and(|arg| arg == "--baseline") {
        if arguments.len() < 3 {
            print_usage();
            return ExitCode::from(2);
        }
        (Some(arguments[1].as_str()), &arguments[2..])
    } else {
        (None, arguments.as_slice())
    };
    if paths.is_empty() {
        print_usage();
        return ExitCode::from(2);
    }
    let findings = match collect_findings(paths) {
        Ok(findings) => findings,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };

    let (new_findings, stale_baseline) = if let Some(path) = baseline_path {
        let source = match fs::read_to_string(path) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("{path}: read error: {error}");
                return ExitCode::from(2);
            }
        };
        let baseline = match parse_baseline(&source) {
            Ok(baseline) => baseline,
            Err(error) => {
                eprintln!("{path}: {error}");
                return ExitCode::from(2);
            }
        };
        compare_baseline(&findings, baseline)
    } else {
        ((0..findings.len()).collect(), BTreeMap::new())
    };

    for index in &new_findings {
        let finding = &findings[*index];
        println!(
            "{}:{}:{}: {}: {}",
            finding.path,
            finding.diagnostic.line,
            finding.diagnostic.column,
            finding.diagnostic.rule,
            finding.diagnostic.message
        );
    }
    if !stale_baseline.is_empty() {
        let stale_count: usize = stale_baseline.values().sum();
        eprintln!(
            "soda-lints baseline has {stale_count} resolved diagnostic(s); refresh it with `soda-lints baseline`"
        );
    }

    if new_findings.is_empty() && stale_baseline.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        baseline_key, collect_rust_sources, compare_baseline, lint_source, lint_source_at_path,
        parse_baseline, render_baseline, Diagnostic, Finding,
    };
    use std::fs;
    use std::path::Path;

    fn findings(path: &Path, source: &str) -> Vec<Finding> {
        lint_source_at_path(path, source)
            .expect("baseline fixture parses")
            .into_iter()
            .map(|diagnostic| Finding {
                path: path.to_string_lossy().replace('\\', "/"),
                baseline_key: baseline_key(path, source, &diagnostic),
                diagnostic,
            })
            .collect()
    }

    #[test]
    fn source_collection_expands_directories_and_ignores_non_rust_files() {
        let root = std::env::temp_dir().join(format!(
            "soda-lints-source-collection-{}",
            std::process::id()
        ));
        let nested = root.join("nested");
        if root.exists() {
            fs::remove_dir_all(&root).expect("remove stale source fixture");
        }
        fs::create_dir_all(&nested).expect("create source fixture");
        fs::write(root.join("one.rs"), "fn one() {}\n").expect("write root Rust source");
        fs::write(nested.join("two.rs"), "fn two() {}\n").expect("write nested Rust source");
        fs::write(nested.join("ignored.txt"), "not Rust\n").expect("write non-Rust fixture");

        let mut sources = Vec::new();
        collect_rust_sources(&root, &mut sources).expect("collect Rust sources");
        sources.sort();

        let mut expected = vec![root.join("one.rs"), nested.join("two.rs")];
        expected.sort();
        assert_eq!(sources, expected);
        fs::remove_dir_all(root).expect("remove source fixture");
    }

    #[test]
    fn production_output_bad_fixture_is_rejected() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/production-output/bad.rs"
        ))
        .expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.rule == "no-production-output" }));
    }

    #[test]
    fn production_output_good_fixture_is_accepted() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/production-output/good.rs"
        ))
        .expect("good fixture parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn unchecked_failure_bad_fixture_is_rejected() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/unchecked-failure/bad.rs"
        ))
        .expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.rule == "no-unchecked-failure" }));
    }

    #[test]
    fn unchecked_failure_good_fixture_is_accepted() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/unchecked-failure/good.rs"
        ))
        .expect("good fixture parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn invalid_source_fails_closed() {
        let error = lint_source("fn broken(").expect_err("invalid source must be rejected");
        assert!(error.starts_with("parse error:"));
    }

    #[test]
    fn unsafe_code_bad_fixture_is_rejected() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/unsafe-code/bad.rs"
        ))
        .expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-unsafe-code"));
    }

    #[test]
    fn unsafe_code_good_fixture_is_accepted() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/unsafe-code/good.rs"
        ))
        .expect("good fixture parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn process_spawn_bad_fixture_is_rejected() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/architecture/process-spawn/bad.rs"
        ))
        .expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-process-spawn"));
    }

    #[test]
    fn process_spawn_good_fixture_is_accepted() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/architecture/process-spawn/good.rs"
        ))
        .expect("good fixture parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn configured_credential_helper_is_rejected_outside_git_engine() {
        let diagnostics = lint_source(
            r#"
            use git2::CredentialHelper as Helper;
            fn credentials() {
                let _ = Helper::new("https://example.invalid/repo.git");
            }
            "#,
        )
        .expect("credential helper source parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "credential-helper-scope"));
    }

    #[test]
    fn configured_credential_helper_is_allowed_in_git_engine() {
        let diagnostics = lint_source_at_path(
            Path::new("rust/src/git_engine.rs"),
            r#"
            fn credentials() {
                let _ = git2::CredentialHelper::new("https://example.invalid/repo.git");
            }
            "#,
        )
        .expect("credential helper source parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn dedicated_update_process_source_passes_the_process_exception() {
        let diagnostics = lint_source_at_path(
            Path::new("rust/src/update_process.rs"),
            include_str!("../../../src/update_process.rs"),
        )
        .expect("update process source parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn literal_child_command_is_rejected_in_update_process_boundary() {
        let diagnostics = lint_source_at_path(
            Path::new("rust/src/update_process.rs"),
            r#"
            use std::process::Command;
            fn launch() {
                let _ = Command::new("git").status();
            }
            "#,
        )
        .expect("update process source parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-process-spawn"));
    }

    #[test]
    fn dedicated_owned_process_source_passes_the_process_exception() {
        let diagnostics = lint_source_at_path(
            Path::new("rust/src/owned_process.rs"),
            r#"
            use std::process::Command;
            fn launch(program: &std::ffi::OsStr) -> std::io::Result<()> {
                let mut command = Command::new(program);
                command.spawn()?.wait()?;
                Ok(())
            }
            "#,
        )
        .expect("owned process source parses");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn owned_process_source_allows_a_configured_command() {
        let diagnostics = lint_source_at_path(
            Path::new("rust/src/owned_process.rs"),
            r#"
            use std::process::Command;
            fn launch(program: &std::ffi::OsStr, key: &std::ffi::OsStr, value: &std::ffi::OsStr) -> std::io::Result<()> {
                let mut command = Command::new(program);
                command.env(key, value);
                command.spawn()?.wait()?;
                Ok(())
            }
            "#,
        )
        .expect("configured owned command source parses");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn literal_child_command_is_rejected_in_owned_process_boundary() {
        let diagnostics = lint_source_at_path(
            Path::new("rust/src/owned_process.rs"),
            r#"
            use std::process::Command;
            fn launch() {
                let _ = Command::new("git").status();
            }
            "#,
        )
        .expect("owned process source parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-process-spawn"
                && diagnostic.message
                    == "use only the executable resolved by the approved process boundary"));
    }

    #[test]
    fn environment_config_bad_fixture_is_rejected() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/architecture/environment-config/bad.rs"
        ))
        .expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-environment-config"));
    }

    #[test]
    fn environment_config_good_fixture_is_accepted() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/architecture/environment-config/good.rs"
        ))
        .expect("good fixture parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn external_environment_contract_literal_reads_are_accepted() {
        for (owner, keys) in [
            ("sidequest_fold.rs", &["EMAIL"][..]),
            (
                "ssh_transport.rs",
                &[
                    "GIT_SSH",
                    "GIT_SSH_COMMAND",
                    "GIT_CONFIG_GLOBAL",
                    "GIT_CONFIG_SYSTEM",
                    "GIT_CONFIG_NOSYSTEM",
                ][..],
            ),
        ] {
            for key in keys {
                for function in ["var", "var_os"] {
                    let source =
                        format!("fn read() {{ let _ = std::env::{function}(\"{key}\"); }}");
                    let path = Path::new("rust").join("src").join(owner);
                    assert_eq!(
                        lint_source_at_path(&path, &source).expect("contract source parses"),
                        Vec::<Diagnostic>::new(),
                        "{owner}: {function}({key})"
                    );
                }
            }
        }
    }

    #[test]
    fn external_environment_contract_invalid_uses_emit_diagnostics() {
        for (owner, source) in [
            (
                "sidequest_fold.rs",
                r#"fn read() { std::env::var("GIT_SSH"); }"#,
            ),
            (
                "ssh_transport.rs",
                r#"fn read() { std::env::var("EMAIL"); }"#,
            ),
            ("other.rs", r#"fn read() { std::env::var("EMAIL"); }"#),
            ("other.rs", r#"fn read() { std::env::var_os("GIT_SSH"); }"#),
            (
                "sidequest_fold.rs",
                r#"fn read() { std::env::var("EMAIL_BACKUP"); }"#,
            ),
            (
                "ssh_transport.rs",
                r#"fn read() { std::env::var("GIT_CONFIG_COUNT"); }"#,
            ),
            (
                "ssh_transport.rs",
                r#"fn read() { std::env::var_os("GIT_SSH_VARIANT"); }"#,
            ),
            (
                "sidequest_fold.rs",
                r#"fn read() { std::env::var("SODA_EMAIL"); }"#,
            ),
            (
                "ssh_transport.rs",
                r#"fn read() { std::env::var("SODA_SSH"); }"#,
            ),
            (
                "sidequest_fold.rs",
                r#"fn read(key: &str) { std::env::var(key); }"#,
            ),
            (
                "ssh_transport.rs",
                r#"fn read(key: &str) { std::env::var_os(key); }"#,
            ),
            (
                "sidequest_fold.rs",
                r#"fn read() { std::env::set_var("EMAIL", "x"); }"#,
            ),
            (
                "ssh_transport.rs",
                r#"fn read() { std::env::remove_var("GIT_SSH"); }"#,
            ),
            ("sidequest_fold.rs", "fn read() { std::env::vars(); }"),
            ("ssh_transport.rs", "fn read() { std::env::vars_os(); }"),
            (
                "sidequest_fold.rs",
                r#"use std::env as config; fn read() { config::var("EMAIL"); }"#,
            ),
            (
                "ssh_transport.rs",
                r#"use std::env::var_os; fn read() { var_os("GIT_SSH"); }"#,
            ),
            (
                "sidequest_fold.rs",
                r#"use std::env::set_var as var; fn read() { var("EMAIL", "x"); }"#,
            ),
            (
                "ssh_transport.rs",
                r#"use std::env::remove_var as var_os; fn read() { var_os("GIT_SSH"); }"#,
            ),
            (
                "sidequest_fold.rs",
                r#"use std::env::var as read_env; fn read() { read_env("EMAIL"); }"#,
            ),
            (
                "ssh_transport.rs",
                r#"use std::env::set_var as write_env; fn read() { write_env("GIT_SSH", "x"); }"#,
            ),
        ] {
            let path = Path::new("rust").join("src").join(owner);
            let diagnostics =
                lint_source_at_path(&path, source).expect("invalid use source parses");
            assert_eq!(
                diagnostics
                    .iter()
                    .map(|diagnostic| diagnostic.rule)
                    .collect::<Vec<_>>(),
                ["no-environment-config"],
                "{owner}: {source}"
            );
            assert_eq!(diagnostics[0].line, 1);
            assert_eq!(
                diagnostics[0].message,
                "read configuration through explicit inputs instead of process environment variables"
            );
        }
    }

    #[test]
    fn platform_environment_owner_policy_is_preserved() {
        let path = Path::new("rust").join("src").join("config.rs");
        let diagnostics = lint_source_at_path(
            &path,
            r#"fn read() { std::env::var_os("HOME"); std::env::var_os("USERPROFILE"); }"#,
        )
        .expect("platform source parses");
        assert_eq!(diagnostics, Vec::<Diagnostic>::new());
    }

    #[test]
    fn aliased_process_spawn_is_rejected() {
        let diagnostics = lint_source(
            r#"
            use std::process::Command as GitCommand;
            fn run() {
                let _ = GitCommand::new("git").status();
            }
            "#,
        )
        .expect("aliased process source parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-process-spawn"));
    }

    #[test]
    fn windows_spawn_command_is_rejected_outside_native_worker_boundaries() {
        let diagnostics = lint_source(
            r#"
            use windows_spawn::Command;
            fn run() {
                let _ = Command::new("git");
            }
            "#,
        )
        .expect("windows process source parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-process-spawn"));
    }

    #[test]
    fn native_vdiff_worker_allows_resolved_executable_spawn() {
        let diagnostics = lint_source_at_path(
            Path::new("rust/src/review_vdiff.rs"),
            r#"
            fn spawn(executable: &std::path::Path) {
                let _ = std::process::Command::new(executable);
            }
            "#,
        )
        .expect("native vdiff worker source parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn aliased_environment_config_is_rejected() {
        let diagnostics = lint_source(
            r#"
            use std::env as config;
            fn read() -> Result<String, std::env::VarError> {
                config::var("SODA_MODE")
            }
            "#,
        )
        .expect("aliased environment source parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-environment-config"));
    }

    #[test]
    fn dynamic_boundary_bad_fixture_is_rejected() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/dynamic-boundary/bad.rs"
        ))
        .expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-unvalidated-payload"));
    }

    #[test]
    fn dynamic_boundary_good_fixture_is_accepted() {
        let diagnostics = lint_source(include_str!(
            "../../../fixtures/anti-slop/dynamic-boundary/good.rs"
        ))
        .expect("good fixture parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn borrowed_dynamic_value_is_accepted() {
        let diagnostics = lint_source(
            r#"
            use serde_json::Value;
            fn canonicalize(value: &Value) {
                let _ = value;
            }
            "#,
        )
        .expect("borrowed value source parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn aliased_dynamic_value_import_after_function_is_rejected() {
        let diagnostics = lint_source(
            r#"
            fn canonicalize(value: Payload) {
                let _ = value;
            }
            use serde_json::Value as Payload;
            "#,
        )
        .expect("source with trailing alias parses");
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.rule == "no-unvalidated-payload"),
            "lexical module imports must apply before source traversal"
        );
    }

    #[test]
    fn aliased_dynamic_value_import_does_not_leak_across_modules() {
        let diagnostics = lint_source(
            r#"
            mod inner {
                use serde_json::Value as Payload;
                fn canonicalize(value: Payload) {
                    let _ = value;
                }
            }
            fn canonicalize(value: Payload) {
                let _ = value;
            }
            "#,
        )
        .expect("scoped alias source parses");
        assert!(
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.rule == "no-unvalidated-payload")
                .count()
                == 1,
            "only the inner module's owned alias should be recognized"
        );
    }

    #[test]
    fn block_local_import_shadows_inherited_dynamic_value_alias() {
        let diagnostics = lint_source(
            r#"
            use serde_json::Value as Payload;
            fn canonicalize() {
                use std::string::String as Payload;
                fn inner(value: Payload) {
                    let _ = value;
                }
                let _ = inner;
            }
            "#,
        )
        .expect("shadowed alias source parses");
        assert!(
            !diagnostics
                .iter()
                .any(|diagnostic| diagnostic.rule == "no-unvalidated-payload"),
            "a block-local unrelated import must shadow the inherited Payload alias"
        );
    }

    #[test]
    fn block_local_self_import_shadows_inherited_alias() {
        let diagnostics = lint_source(
            r#"
            use std::env as config;
            mod other {
                pub mod config {
                    pub fn var(_: &str) {}
                }
            }
            fn canonicalize() {
                use self::other::config::{self};
                config::var("X");
            }
            "#,
        )
        .expect("self import source parses");
        assert!(
            !diagnostics
                .iter()
                .any(|diagnostic| diagnostic.rule == "no-environment-config"),
            "a block-local self import must shadow the inherited environment alias"
        );
    }

    #[test]
    fn diagnostics_include_source_locations() {
        let diagnostics =
            lint_source("fn bad(value: serde_json::Value) { println!(\"{value:?}\"); }")
                .expect("source parses");
        assert_eq!(diagnostics[0].line, 1);
        assert_eq!(diagnostics[0].column, 15);
        assert_eq!(diagnostics[1].line, 1);
        assert!(diagnostics[1].column > diagnostics[0].column);
    }

    #[test]
    fn baseline_accepts_the_exact_diagnostic_multiset_after_line_shifts() {
        let path = Path::new("rust/src/example.rs");
        let original = "fn example() {\n    operation().expect(\"classified\");\n}\n";
        let shifted = "\n\nfn example() {\n    operation().expect(\"classified\");\n}\n";
        let baseline =
            parse_baseline(&render_baseline(&findings(path, original))).expect("baseline parses");

        let (new_findings, stale_baseline) = compare_baseline(&findings(path, shifted), baseline);

        assert!(new_findings.is_empty());
        assert!(stale_baseline.is_empty());
    }

    #[test]
    fn baseline_reports_new_and_resolved_diagnostics() {
        let path = Path::new("rust/src/example.rs");
        let original = "fn example() {\n    first().expect(\"first\");\n}\n";
        let baseline =
            parse_baseline(&render_baseline(&findings(path, original))).expect("baseline parses");
        let expanded =
            "fn example() {\n    first().expect(\"first\");\n    second().expect(\"second\");\n}\n";

        let (new_findings, stale_baseline) =
            compare_baseline(&findings(path, expanded), baseline.clone());
        assert_eq!(new_findings.len(), 1);
        assert!(stale_baseline.is_empty());

        let (new_findings, stale_baseline) =
            compare_baseline(&findings(path, "fn example() {}\n"), baseline);
        assert!(new_findings.is_empty());
        assert_eq!(stale_baseline.values().sum::<usize>(), 1);
    }
}
