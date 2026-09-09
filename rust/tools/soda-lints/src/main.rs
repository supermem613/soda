use std::collections::HashSet;
use std::env;
use std::fs;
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
        collect_serde_json_value_aliases(
            &node.tree,
            &mut Vec::new(),
            &mut self.serde_json_value_aliases,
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
        visit::visit_type_path(self, node);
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

fn lint_source(source: &str) -> Result<Vec<Diagnostic>, String> {
    let syntax = syn::parse_file(source).map_err(|error| format!("parse error: {error}"))?;
    let mut visitor = LintVisitor::default();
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
        let diagnostics = match lint_source(&source) {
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
    use super::lint_source;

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
