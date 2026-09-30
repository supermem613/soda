use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

#[derive(Debug, Eq, PartialEq)]
struct Diagnostic {
    rule: &'static str,
    message: &'static str,
    line: usize,
    column: usize,
}

#[derive(Default)]
struct LintVisitor {
    diagnostics: Vec<Diagnostic>,
    serde_json_value_aliases: HashSet<String>,
    process_api_aliases: HashSet<String>,
    environment_module_aliases: HashSet<String>,
    environment_function_aliases: HashSet<String>,
    allow_process_spawn: bool,
    allow_configured_credential_helper: bool,
    in_input_type: bool,
    in_borrowed_type: bool,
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
        if let syn::Expr::Path(path) = node.func.as_ref() {
            if is_environment_function_path(
                &path.path,
                &self.environment_module_aliases,
                &self.environment_function_aliases,
            ) {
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
    let is_forbidden_function = matches!(
        name.as_str(),
        "var" | "var_os" | "vars" | "vars_os" | "set_var" | "remove_var"
    );
    if !is_forbidden_function {
        return false;
    }
    (segments.len() == 1 && function_aliases.contains(name))
        || (segments.len() == 2 && module_aliases.contains(&segments[0]))
        || (segments.len() == 3 && segments[0] == "std" && segments[1] == "env")
}

#[cfg(test)]
fn lint_source(source: &str) -> Result<Vec<Diagnostic>, String> {
    lint_source_with_policy(source, false, false)
}

fn lint_source_at_path(path: &Path, source: &str) -> Result<Vec<Diagnostic>, String> {
    let update_process_path = Path::new("rust").join("src").join("update_process.rs");
    let review_worker_process_path = Path::new("rust")
        .join("src")
        .join("review_worker_process.rs");
    let git_engine_path = Path::new("rust").join("src").join("git_engine.rs");
    lint_source_with_policy(
        source,
        path.ends_with(update_process_path) || path.ends_with(review_worker_process_path),
        path.ends_with(git_engine_path),
    )
}

fn lint_source_with_policy(
    source: &str,
    allow_process_spawn: bool,
    allow_configured_credential_helper: bool,
) -> Result<Vec<Diagnostic>, String> {
    let syntax = syn::parse_file(source).map_err(|error| format!("parse error: {error}"))?;
    let mut visitor = LintVisitor {
        allow_process_spawn,
        allow_configured_credential_helper,
        ..LintVisitor::default()
    };
    visitor.visit_file(&syntax);
    Ok(visitor.diagnostics)
}

fn print_usage() {
    eprintln!("usage: soda-lints check <rust-source>...");
}

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    if args.next().as_deref() != Some("check") {
        print_usage();
        return ExitCode::from(2);
    }

    let paths: Vec<_> = args.collect();
    if paths.is_empty() {
        print_usage();
        return ExitCode::from(2);
    }

    let mut found_diagnostics = false;
    for path in paths {
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("{path}: read error: {error}");
                return ExitCode::from(2);
            }
        };
        let diagnostics = match lint_source_at_path(Path::new(&path), &source) {
            Ok(diagnostics) => diagnostics,
            Err(error) => {
                eprintln!("{path}: {error}");
                return ExitCode::from(2);
            }
        };
        for diagnostic in diagnostics {
            found_diagnostics = true;
            println!(
                "{path}:{}:{}: {}: {}",
                diagnostic.line, diagnostic.column, diagnostic.rule, diagnostic.message
            );
        }
    }

    if found_diagnostics {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::{lint_source, lint_source_at_path};
    use std::path::Path;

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
    fn dedicated_review_worker_process_source_passes_the_process_exception() {
        let diagnostics = lint_source_at_path(
            Path::new("rust/src/review_worker_process.rs"),
            r#"
            use std::process::Command;
            fn launch() -> std::io::Result<()> {
                let child = Command::new(std::env::current_exe()?).spawn()?;
                drop(child);
                Ok(())
            }
            "#,
        )
        .expect("review worker process source parses");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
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
    fn diagnostics_include_source_locations() {
        let diagnostics =
            lint_source("fn bad(value: serde_json::Value) { println!(\"{value:?}\"); }")
                .expect("source parses");
        assert_eq!(diagnostics[0].line, 1);
        assert_eq!(diagnostics[0].column, 15);
        assert_eq!(diagnostics[1].line, 1);
        assert!(diagnostics[1].column > diagnostics[0].column);
    }
}
