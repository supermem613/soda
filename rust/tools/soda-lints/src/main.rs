use std::env;
use std::fs;
use std::process::ExitCode;

use syn::visit::{self, Visit};

#[derive(Debug, Eq, PartialEq)]
struct Diagnostic {
    rule: &'static str,
    message: &'static str,
}

#[derive(Default)]
struct LintVisitor {
    diagnostics: Vec<Diagnostic>,
}

impl<'ast> Visit<'ast> for LintVisitor {
    fn visit_expr_unsafe(&mut self, node: &'ast syn::ExprUnsafe) {
        self.diagnostics.push(Diagnostic {
            rule: "no-unsafe-code",
            message: "use safe Rust instead of introducing an unsafe block",
        });
        visit::visit_expr_unsafe(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if let Some(name) = node
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string())
        {
            if matches!(name.as_str(), "print" | "println" | "eprint" | "eprintln") {
                self.diagnostics.push(Diagnostic {
                    rule: "no-production-output",
                    message:
                        "return structured output instead of writing directly to stdout or stderr",
                });
            }
        }
        visit::visit_macro(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if matches!(node.method.to_string().as_str(), "unwrap" | "expect") {
            self.diagnostics.push(Diagnostic {
                rule: "no-unchecked-failure",
                message:
                    "propagate or classify the failure instead of discarding its recovery path",
            });
        }
        visit::visit_expr_method_call(self, node);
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
            println!("{path}: {}: {}", diagnostic.rule, diagnostic.message);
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
}
