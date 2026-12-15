use std::borrow::Cow;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

mod platform_guard;
mod structure;
mod test_policy;
mod test_sleep;

#[derive(Debug, Clone, Eq, PartialEq)]
struct Diagnostic {
    rule: &'static str,
    message: Cow<'static, str>,
    line: usize,
    column: usize,
}

#[derive(Debug, Clone)]
struct Finding {
    path: String,
    diagnostic: Diagnostic,
}

#[derive(Default)]
struct LintVisitor {
    diagnostics: Vec<Diagnostic>,
    allowed_legacy_long_cli_flags: &'static [&'static str],
    in_test: bool,
    in_draw_tree_file: bool,
    in_tree_customdraw: bool,
}

impl LintVisitor {
    fn check_long_cli_flag(&mut self, value: &str, span: proc_macro2::Span) {
        if self.in_test || !is_disallowed_cli_flag_literal(value) {
            return;
        }
        if self.allowed_legacy_long_cli_flags.contains(&value) {
            return;
        }
        self.diagnostics.push(diagnostic(
            "no-long-cli-flags",
            "public CLI switches must use single-letter -<letter> flags",
            span,
        ));
    }

    fn check_compared_cli_flag_expr(&mut self, expr: &syn::Expr) {
        match expr {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(lit),
                ..
            }) => self.check_long_cli_flag(&lit.value(), lit.span()),
            syn::Expr::Reference(reference) => self.check_compared_cli_flag_expr(&reference.expr),
            syn::Expr::Paren(paren) => self.check_compared_cli_flag_expr(&paren.expr),
            syn::Expr::Group(group) => self.check_compared_cli_flag_expr(&group.expr),
            syn::Expr::Array(array) => {
                for element in &array.elems {
                    self.check_compared_cli_flag_expr(element);
                }
            }
            _ => {}
        }
    }

    fn check_matches_macro_patterns(&mut self, tokens: proc_macro2::TokenStream) {
        let mut saw_comma = false;
        for token in tokens {
            if !saw_comma {
                if matches!(&token, proc_macro2::TokenTree::Punct(p) if p.as_char() == ',') {
                    saw_comma = true;
                }
                continue;
            }
            if matches!(&token, proc_macro2::TokenTree::Ident(ident) if ident == "if") {
                break;
            }
            self.check_pattern_token_tree(token);
        }
    }

    fn check_pattern_token_tree(&mut self, token: proc_macro2::TokenTree) {
        match token {
            proc_macro2::TokenTree::Literal(literal) => {
                if let Ok(lit_str) = syn::parse2::<syn::LitStr>(proc_macro2::TokenStream::from(
                    proc_macro2::TokenTree::Literal(literal),
                )) {
                    self.check_long_cli_flag(&lit_str.value(), lit_str.span());
                }
            }
            proc_macro2::TokenTree::Group(group) => {
                for nested in group.stream() {
                    self.check_pattern_token_tree(nested);
                }
            }
            _ => {}
        }
    }
}

fn is_disallowed_cli_flag_literal(value: &str) -> bool {
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    if let Some(rest) = value.strip_prefix("--") {
        // WHY: Internal worker flags use `--__*`, and diff headers use `---`; only `--<alpha>...` switches are checked here.
        return rest
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic());
    }
    let Some(rest) = value.strip_prefix('-') else {
        return false;
    };
    rest.len() > 1
        && rest
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
        && rest
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '='))
}

fn legacy_long_cli_flags_for_path(path: &Path) -> &'static [&'static str] {
    // INVARIANT: Closed set of pre-existing internal parser arms already blocked at the public boundary by `preprocess_public_args_inner`, plus non-CLI `.gitattributes` attribute negations. Remove legacy CLI entries as they are retired; do not add new CLI switch exceptions.
    let normalized = path.to_string_lossy().replace('\\', "/");
    if normalized.ends_with("src/git/parallel_checkout.rs") {
        // WHY: `.gitattributes` attribute negations, not CLI switches.
        &["-binary", "-crlf"]
    } else if normalized.ends_with("src/inspect/diff.rs") {
        &["--changelist", "--stream", "--from-dpk", "--from", "--to"]
    } else if normalized.ends_with("src/workflows/dpk_ops/mod.rs") {
        &[
            "--output",
            "--from-diff",
            "--inspect",
            "--verify",
            "--force",
            "--dry-run",
            "--changelist",
            "--description",
            "--record",
        ]
    } else if normalized.ends_with("src/ops/merge.rs") {
        &["--continue", "--abort", "--force"]
    } else if normalized.ends_with("src/workflows/remote_sync/transport.rs") {
        &["--fetch-only"]
    } else if normalized.ends_with("src/maintenance/repair.rs") {
        &["--preview", "--publish"]
    } else if normalized.ends_with("src/core/schema.rs") {
        &["--summary"]
    } else if normalized.ends_with("src/workflows/sidequest_start.rs") {
        &["--from-stream"]
    } else if normalized.ends_with("src/inspect/status.rs") {
        &["--summary"]
    } else if normalized.ends_with("src/ops/stream_ops/mod.rs") {
        &[
            "--dry-run",
            "--force",
            "--description",
            "--base",
            "--threshold",
            "--ignored",
        ]
    } else {
        &[]
    }
}

fn diagnostic(rule: &'static str, message: &'static str, span: proc_macro2::Span) -> Diagnostic {
    let start = span.start();
    Diagnostic {
        rule,
        message: Cow::Borrowed(message),
        line: start.line,
        column: start.column + 1,
    }
}

impl<'ast> Visit<'ast> for LintVisitor {
    fn visit_file(&mut self, node: &'ast syn::File) {
        let previous_in_test = self.in_test;
        self.in_test = previous_in_test || test_sleep::test_attributes(&node.attrs);
        visit::visit_file(self, node);
        self.in_test = previous_in_test;
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        let previous_in_test = self.in_test;
        self.in_test = previous_in_test || test_sleep::test_attributes(&node.attrs);
        visit::visit_item_mod(self, node);
        self.in_test = previous_in_test;
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        let previous_in_test = self.in_test;
        let previous = self.in_draw_tree_file;
        self.in_test = previous_in_test || test_sleep::test_attributes(&node.attrs);
        self.in_draw_tree_file = node.sig.ident == "draw_tree_file";
        visit::visit_item_fn(self, node);
        self.in_draw_tree_file = previous;
        self.in_test = previous_in_test;
    }

    fn visit_pat(&mut self, node: &'ast syn::Pat) {
        if !self.in_test {
            if let syn::Pat::Lit(pat_lit) = node {
                if let syn::Lit::Str(lit) = &pat_lit.lit {
                    self.check_long_cli_flag(&lit.value(), lit.span());
                }
            }
        }
        visit::visit_pat(self, node);
    }

    fn visit_expr_binary(&mut self, node: &'ast syn::ExprBinary) {
        if !self.in_test && matches!(node.op, syn::BinOp::Eq(_) | syn::BinOp::Ne(_)) {
            self.check_compared_cli_flag_expr(&node.left);
            self.check_compared_cli_flag_expr(&node.right);
        }
        visit::visit_expr_binary(self, node);
    }

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        let previous = self.in_tree_customdraw;
        if expr_is_positive_tree_equality(&node.cond) {
            self.in_tree_customdraw = true;
        }
        visit::visit_expr(&mut *self, &node.cond);
        self.visit_block(&node.then_branch);
        self.in_tree_customdraw = previous;
        if let Some((_, else_expr)) = &node.else_branch {
            visit::visit_expr(&mut *self, else_expr);
        }
        self.in_tree_customdraw = previous;
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if self.in_tree_customdraw
            && node
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "CDRF_SKIPDEFAULT")
        {
            self.diagnostics.push(diagnostic(
                "no-native-tree-default-suppression",
                "tree item prepaint must preserve native icon and label painting",
                node.span(),
            ));
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if let Some(name) = node
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string())
        {
            if !self.in_test && name == "matches" {
                self.check_matches_macro_patterns(node.tokens.clone());
            }
        }
        visit::visit_macro(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if !self.in_test {
            let method = node.method.to_string();
            if matches!(method.as_str(), "strip_prefix" | "starts_with") {
                if let Some(arg) = node.args.first() {
                    self.check_compared_cli_flag_expr(arg);
                }
            } else if method == "contains" {
                self.check_compared_cli_flag_expr(&node.receiver);
                if let Some(arg) = node.args.first() {
                    self.check_compared_cli_flag_expr(arg);
                }
            }
        }
        visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_field(&mut self, node: &'ast syn::ExprField) {
        if self.in_draw_tree_file
            && matches!(&node.member, syn::Member::Named(name) if name == "accent")
        {
            self.diagnostics.push(diagnostic(
                "no-selected-tree-accent-bar",
                "native file rows must not paint a selected-row accent bar",
                node.span(),
            ));
        }
        visit::visit_expr_field(self, node);
    }
}

fn expr_has_member(expr: &syn::Expr, name: &str) -> bool {
    match expr {
        syn::Expr::Field(field) => matches!(
            &field.member,
            syn::Member::Named(member) if member == name
        ),
        syn::Expr::Paren(paren) => expr_has_member(&paren.expr, name),
        syn::Expr::Group(group) => expr_has_member(&group.expr, name),
        _ => false,
    }
}

fn expr_is_positive_tree_equality(expr: &syn::Expr) -> bool {
    match expr {
        syn::Expr::Binary(binary) => match &binary.op {
            syn::BinOp::Eq(_) => {
                (expr_has_member(&binary.left, "hwndFrom")
                    && expr_has_member(&binary.right, "tree"))
                    || (expr_has_member(&binary.left, "tree")
                        && expr_has_member(&binary.right, "hwndFrom"))
            }
            syn::BinOp::And(_) => {
                expr_is_positive_tree_equality(&binary.left)
                    || expr_is_positive_tree_equality(&binary.right)
            }
            _ => false,
        },
        syn::Expr::Paren(paren) => expr_is_positive_tree_equality(&paren.expr),
        syn::Expr::Group(group) => expr_is_positive_tree_equality(&group.expr),
        _ => false,
    }
}

#[cfg(test)]
fn lint_source(source: &str) -> Result<Vec<Diagnostic>, String> {
    lint_source_at_path(Path::new(""), source)
}

fn lint_syntax_at_path(path: &Path, syntax: &syn::File) -> Vec<Diagnostic> {
    lint_syntax_at_path_with_test_context(path, syntax, false)
}

fn lint_syntax_at_path_with_test_context(
    path: &Path,
    syntax: &syn::File,
    inherited_test: bool,
) -> Vec<Diagnostic> {
    let mut visitor = LintVisitor {
        allowed_legacy_long_cli_flags: legacy_long_cli_flags_for_path(path),
        in_test: inherited_test || path.components().any(|part| part.as_os_str() == "tests"),
        ..LintVisitor::default()
    };
    visitor.visit_file(syntax);
    visitor.diagnostics
}

fn filter_ci_lint_diagnostics(normalized: &str, diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    if normalized.starts_with("src/") {
        diagnostics
    } else if normalized.starts_with("windows/src/") {
        diagnostics
            .into_iter()
            .filter(|diagnostic| {
                matches!(
                    diagnostic.rule,
                    "no-native-tree-default-suppression" | "no-selected-tree-accent-bar"
                )
            })
            .collect()
    } else {
        Vec::new()
    }
}

fn lint_source_at_path(path: &Path, source: &str) -> Result<Vec<Diagnostic>, String> {
    let syntax = syn::parse_file(source).map_err(|error| format!("parse error: {error}"))?;
    let mut diagnostics = lint_syntax_at_path(path, &syntax);
    diagnostics.extend(test_sleep::lint(path, &syntax));
    Ok(diagnostics)
}

fn normalized_path(path: &Path) -> String {
    let current = env::current_dir().ok();
    let relative = current
        .as_deref()
        .and_then(|current| path.strip_prefix(current).ok())
        .unwrap_or(path);
    relative.to_string_lossy().replace('\\', "/")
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

pub(crate) fn lint_worker_count(source_count: usize) -> usize {
    if source_count <= 1 {
        return 1;
    }
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(source_count)
}

pub(crate) fn work_order_largest_first(sources: &[PathBuf]) -> Vec<usize> {
    let mut order: Vec<(usize, u64)> = sources
        .iter()
        .enumerate()
        .map(|(index, path)| (index, fs::metadata(path).map_or(0, |meta| meta.len())))
        .collect();
    // WHY: Schedule the largest files first so outliers such as window.rs start at t=0 instead of serializing the tail of parallel linting.
    order.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    order.into_iter().map(|(index, _)| index).collect()
}

fn collect_findings_for_file(path: &Path) -> Result<Vec<Finding>, String> {
    let display = path.display().to_string();
    let source =
        fs::read_to_string(path).map_err(|error| format!("{display}: read error: {error}"))?;
    let diagnostics =
        lint_source_at_path(path, &source).map_err(|error| format!("{display}: {error}"))?;
    let normalized = normalized_path(path);
    Ok(diagnostics
        .into_iter()
        .map(|diagnostic| Finding {
            path: normalized.clone(),
            diagnostic,
        })
        .collect())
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

    let workers = lint_worker_count(sources.len());
    if workers <= 1 {
        let mut findings = Vec::new();
        for path in &sources {
            findings.extend(collect_findings_for_file(path)?);
        }
        return Ok(findings);
    }

    let work_order = work_order_largest_first(&sources);
    let next_job = AtomicUsize::new(0);
    let per_file = Mutex::new(Vec::<(usize, Vec<Finding>)>::with_capacity(sources.len()));
    let errors = Mutex::new(Vec::<(usize, String)>::new());

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let job = next_job.fetch_add(1, Ordering::Relaxed);
                let Some(&source_index) = work_order.get(job) else {
                    break;
                };
                match collect_findings_for_file(&sources[source_index]) {
                    Ok(file_findings) => {
                        if !file_findings.is_empty() {
                            per_file
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .push((source_index, file_findings));
                        }
                    }
                    Err(error) => {
                        errors
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .push((source_index, error));
                    }
                }
            });
        }
    });

    let mut errors = errors
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !errors.is_empty() {
        errors.sort_by_key(|(index, _)| *index);
        return Err(errors.remove(0).1);
    }

    let mut per_file = per_file
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    per_file.sort_by_key(|(index, _)| *index);
    let mut findings = Vec::new();
    for (_, file_findings) in per_file {
        findings.extend(file_findings);
    }
    Ok(findings)
}

fn filter_findings_for_command(command: &str, findings: Vec<Finding>) -> Vec<Finding> {
    if command == "check-ci" || command == "check-policy" || command == "check-structure" {
        findings
    } else {
        findings
            .into_iter()
            .filter(|finding| {
                if finding.path.starts_with("windows/src/") {
                    matches!(
                        finding.diagnostic.rule,
                        "no-native-tree-default-suppression"
                            | "no-selected-tree-accent-bar"
                            | "no-direct-test-sleep"
                    )
                } else {
                    true
                }
            })
            .collect()
    }
}

fn print_usage() {
    eprintln!("usage: soda-lints check <rust-source>...");
    eprintln!("       soda-lints check-ci <rust-source>...");
    eprintln!("       soda-lints check-tests <rust-source>...");
    eprintln!("       soda-lints check-policy <source>...");
    eprintln!("       soda-lints check-structure <rust-source>...");
}

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let Some(command) = args.next() else {
        print_usage();
        return ExitCode::from(2);
    };
    let paths = args.collect::<Vec<_>>();

    if command != "check"
        && command != "check-ci"
        && command != "check-tests"
        && command != "check-policy"
        && command != "check-structure"
    {
        print_usage();
        return ExitCode::from(2);
    }

    if paths.is_empty() {
        print_usage();
        return ExitCode::from(2);
    }
    let findings = match if command == "check-ci" {
        test_sleep::collect_ci_findings(&paths)
    } else if command == "check-policy" {
        test_sleep::collect_policy_findings(&paths)
    } else if command == "check-structure" {
        structure::collect_findings(&paths)
    } else if command == "check-tests" {
        test_sleep::collect_findings(&paths)
    } else {
        collect_findings(&paths)
    } {
        Ok(findings) => findings,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let findings = filter_findings_for_command(&command, findings);

    for finding in &findings {
        println!(
            "{}:{}:{}: {}: {}",
            finding.path,
            finding.diagnostic.line,
            finding.diagnostic.column,
            finding.diagnostic.rule,
            finding.diagnostic.message
        );
    }
    if findings.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests {
    use super::{collect_rust_sources, lint_source, lint_source_at_path, Diagnostic};
    use std::borrow::Cow;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_DIR_ID: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn source_collection_expands_directories_and_ignores_non_rust_files() {
        let sequence = NEXT_TEST_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "soda-lints-source-collection-{}-{sequence}",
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
    fn invalid_source_fails_closed() {
        let error = lint_source("fn broken(").expect_err("invalid source must be rejected");
        assert!(error.starts_with("parse error:"));
    }

    #[test]
    fn native_tree_prepaint_may_not_skip_native_default() {
        let diagnostics = lint_source_at_path(
            Path::new("windows/src/window.rs"),
            r#"
            fn tree_paint() {
                if header.hwndFrom == state.tree {
                    let _ =
                        CDRF_SKIPDEFAULT
                            | CDRF_NOTIFYPOSTPAINT;
                }
            }
            "#,
        )
        .expect("native tree source parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-native-tree-default-suppression"));
    }

    #[test]
    fn unrelated_toolbar_skipdefault_is_accepted() {
        let diagnostics = lint_source_at_path(
            Path::new("windows/src/window.rs"),
            r#"
            fn toolbar_paint() {
                if header.hwndFrom == state.toolbar {
                    let _ = CDRF_SKIPDEFAULT;
                } else {
                    let _ = CDRF_SKIPDEFAULT;
                }
            }
            "#,
        )
        .expect("toolbar source parses");
        assert!(
            !diagnostics
                .iter()
                .any(|diagnostic| diagnostic.rule == "no-native-tree-default-suppression"),
            "toolbar custom draw remains independent of tree item painting"
        );
    }

    #[test]
    fn tree_else_branch_is_not_treated_as_tree_customdraw() {
        let diagnostics = lint_source_at_path(
            Path::new("windows/src/window.rs"),
            r#"
            fn tree_else() {
                if header.hwndFrom == state.tree {
                    let _ = CDRF_NOTIFYPOSTPAINT;
                } else {
                    let _ = CDRF_SKIPDEFAULT;
                }
            }
            "#,
        )
        .expect("tree else source parses");
        assert!(
            !diagnostics
                .iter()
                .any(|diagnostic| diagnostic.rule == "no-native-tree-default-suppression"),
            "else branches must leave tree custom-draw context"
        );
    }

    #[test]
    fn inequality_with_tree_is_not_treated_as_tree_customdraw() {
        let diagnostics = lint_source_at_path(
            Path::new("windows/src/window.rs"),
            r#"
            fn not_tree_paint() {
                if header.hwndFrom != state.tree {
                    let _ = CDRF_SKIPDEFAULT;
                }
            }
            "#,
        )
        .expect("inequality source parses");
        assert!(
            !diagnostics
                .iter()
                .any(|diagnostic| diagnostic.rule == "no-native-tree-default-suppression"),
            "negative tree equality must not enter tree custom-draw context"
        );
    }

    #[test]
    fn native_file_postpaint_may_not_draw_a_selected_accent_bar() {
        let diagnostics = lint_source_at_path(
            Path::new("windows/src/window.rs"),
            r#"
            fn draw_tree_file() {
                let _ = palette.accent;
            }
            "#,
        )
        .expect("native file postpaint source parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-selected-tree-accent-bar"));
    }

    #[test]
    fn parallel_collection_preserves_sorted_source_order() {
        let sequence = NEXT_TEST_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "soda-lints-parallel-order-{}-{sequence}",
            std::process::id()
        ));
        if root.exists() {
            fs::remove_dir_all(&root).expect("remove stale parallel fixture");
        }
        fs::create_dir_all(&root).expect("create parallel fixture");
        let padding = "fn filler() {}\n".repeat(400);
        fs::write(
            root.join("a_small.rs"),
            "fn a(flag: &str) { if flag == \"--alpha\" {} }\n",
        )
        .expect("write small fixture");
        fs::write(
            root.join("b_large.rs"),
            format!("{padding}fn b(flag: &str) {{ if flag == \"--beta\" {{}} }}\n"),
        )
        .expect("write large fixture");
        fs::write(
            root.join("c_mid.rs"),
            "fn c(flag: &str) { if flag == \"--gamma\" {} }\n",
        )
        .expect("write mid fixture");

        let findings = super::collect_findings(&[root.display().to_string()])
            .expect("parallel collection succeeds");
        let names: Vec<&str> = findings
            .iter()
            .map(|finding| {
                Path::new(&finding.path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .expect("finding filename")
            })
            .collect();
        assert_eq!(names, vec!["a_small.rs", "b_large.rs", "c_mid.rs"]);
        fs::remove_dir_all(root).expect("remove parallel fixture");
    }

    #[test]
    fn diagnostics_include_source_locations() {
        let diagnostics =
            lint_source("fn bad(f: &str) { if f == \"--alpha\" || f == \"--beta\" {} }")
                .expect("source parses");
        assert_eq!(diagnostics[0].line, 1);
        assert_eq!(diagnostics[0].column, 27);
        assert_eq!(diagnostics[1].line, 1);
        assert!(diagnostics[1].column > diagnostics[0].column);
    }

    #[test]
    fn check_ci_filters_each_workspace_root_in_one_pass() {
        let flag_diag = Diagnostic {
            rule: "no-long-cli-flags",
            message: Cow::Borrowed("flag"),
            line: 1,
            column: 1,
        };
        let tree_diag = Diagnostic {
            rule: "no-selected-tree-accent-bar",
            message: Cow::Borrowed("tree"),
            line: 3,
            column: 1,
        };
        let sample = vec![flag_diag.clone(), tree_diag.clone()];

        let src_rules: Vec<&str> = super::filter_ci_lint_diagnostics("src/lib.rs", sample.clone())
            .into_iter()
            .map(|diag| diag.rule)
            .collect();
        assert_eq!(
            src_rules,
            vec!["no-long-cli-flags", "no-selected-tree-accent-bar"]
        );

        let ui_src_rules: Vec<&str> =
            super::filter_ci_lint_diagnostics("windows/src/window.rs", sample.clone())
                .into_iter()
                .map(|diag| diag.rule)
                .collect();
        assert_eq!(ui_src_rules, vec!["no-selected-tree-accent-bar"]);

        for path in [
            "tests/integration.rs",
            "windows/tests/integration.rs",
            "xtask/src/main.rs",
            "ui-contract/src/lib.rs",
        ] {
            assert!(
                super::filter_ci_lint_diagnostics(path, sample.clone()).is_empty(),
                "root {path}"
            );
        }
    }

    #[test]
    fn test_sleep_reports_a_real_delay_at_its_source_location() {
        let diagnostics = lint_source_at_path(
            Path::new("src/example.rs"),
            "#[test]\nfn completes() {\n    std::thread::sleep(std::time::Duration::from_secs(1));\n}",
        )
        .expect("test source parses");
        assert_eq!(
            diagnostics,
            vec![Diagnostic {
                rule: "no-direct-test-sleep",
                message: Cow::Borrowed(
                    "wait for an operation or completion signal instead of a real-time test sleep"
                ),
                line: 3,
                column: 5,
            }]
        );
    }
}
