use std::collections::HashSet;
use std::path::Path;

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

fn src_relative(path: &Path) -> Option<String> {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let normalized = normalized.strip_prefix("./").unwrap_or(&normalized);
    if let Some(relative) = normalized.strip_prefix("src/") {
        return Some(relative.to_owned());
    }
    normalized
        .find("/src/")
        .map(|index| normalized[index + 5..].to_owned())
}

fn is_cfg_test_attribute(attributes: &[syn::Attribute]) -> bool {
    super::test_sleep::test_attributes(attributes)
}

fn push_unique(diagnostics: &mut Vec<super::Diagnostic>, diagnostic: super::Diagnostic) {
    if !diagnostics.iter().any(|existing| {
        existing.rule == diagnostic.rule
            && existing.line == diagnostic.line
            && existing.column == diagnostic.column
    }) {
        diagnostics.push(diagnostic);
    }
}

fn callee_name(call: &syn::ExprCall) -> Option<String> {
    match call.func.as_ref() {
        syn::Expr::Path(path) => path
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string()),
        _ => None,
    }
}

#[derive(Default)]
struct SuppressionVisitor {
    diagnostics: Vec<super::Diagnostic>,
}

impl<'ast> Visit<'ast> for SuppressionVisitor {
    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        if attribute.path().is_ident("allow") || attribute.path().is_ident("expect") {
            push_unique(
                &mut self.diagnostics,
                super::diagnostic(
                    "no-lint-suppression",
                    "Remove the suppression and resolve the underlying lint. Fix: remove #[allow] or #[expect] and repair the source instead.",
                    attribute.span(),
                ),
            );
        }
        visit::visit_attribute(self, attribute);
    }
}

#[derive(Default)]
struct IgnoreVisitor {
    diagnostics: Vec<super::Diagnostic>,
}

impl<'ast> Visit<'ast> for IgnoreVisitor {
    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        if attribute.path().is_ident("ignore") {
            push_unique(
                &mut self.diagnostics,
                super::diagnostic(
                    "no-ignored-tests",
                    "Ignored tests hide failures from normal CI. Fix: remove #[ignore] and keep the test enabled.",
                    attribute.span(),
                ),
            );
        }
        visit::visit_attribute(self, attribute);
    }
}

struct OwnerVisitor {
    path: String,
    in_test: bool,
    diagnostics: Vec<super::Diagnostic>,
}

impl OwnerVisitor {
    fn new(path: &Path) -> Self {
        Self {
            path: src_relative(path).unwrap_or_default(),
            in_test: false,
            diagnostics: Vec::new(),
        }
    }

    fn pending_owner(relative: &str) -> bool {
        relative.starts_with("core/sidecar")
            || relative.starts_with("state/sidecar/")
            || relative.starts_with("state/workspace_store/")
            || relative == "state/workspace_repair.rs"
            || relative == "inspect/diff.rs"
            || relative == "inspect/status.rs"
            || relative == "ops/recovery.rs"
            || relative == "ops/stream.rs"
    }

    fn streams_owner(relative: &str) -> bool {
        relative == "ops/stream.rs"
    }

    fn config_owner(relative: &str) -> bool {
        relative.starts_with("core/config/")
    }

    fn conflict_owner(relative: &str) -> bool {
        relative == "state/conflicts.rs" || relative.starts_with("core/sidecar")
    }

    fn check_owner_fn_def(&mut self, ident: &syn::Ident) {
        let name = ident.to_string();
        if name == "write_pending" && !Self::pending_owner(&self.path) {
            push_unique(
                &mut self.diagnostics,
                super::diagnostic(
                    "single-owner-pending-write",
                    "Pending-state writers must stay behind the canonical pending persistence owner. Fix: route pending persistence through src/core/sidecar.rs or src/state/workspace_store/.",
                    ident.span(),
                ),
            );
        }
        if matches!(
            name.as_str(),
            "write_config" | "save_repo_config" | "write_config_file"
        ) && !Self::config_owner(&self.path)
        {
            push_unique(
                &mut self.diagnostics,
                super::diagnostic(
                    "single-owner-config-write",
                    "Config-file writers must stay behind the canonical config owner. Fix: move config persistence to src/core/config/ and use write_config_file.",
                    ident.span(),
                ),
            );
        }
        if matches!(
            name.as_str(),
            "write_conflict" | "write_conflicts" | "write_conflict_store"
        ) && !Self::conflict_owner(&self.path)
        {
            push_unique(
                &mut self.diagnostics,
                super::diagnostic(
                    "single-owner-conflict-write",
                    "Conflict-file writers must stay behind the canonical conflict-store owner. Fix: call src/state/conflicts.rs::write_conflict_store instead of defining another conflict writer.",
                    ident.span(),
                ),
            );
        }
    }

    fn check_owner_call_name(&mut self, name: &str, span: proc_macro2::Span, is_method_call: bool) {
        if name == "write_pending" && !Self::pending_owner(&self.path) {
            push_unique(
                &mut self.diagnostics,
                super::diagnostic(
                    "single-owner-pending-write",
                    "Pending-state writes must have one persistence owner. Fix: route pending persistence through src/core/sidecar.rs or src/state/workspace_store/.",
                    span,
                ),
            );
        }
        if matches!(
            name,
            "write_config" | "save_repo_config" | "write_config_file"
        ) && !Self::config_owner(&self.path)
        {
            push_unique(
                &mut self.diagnostics,
                super::diagnostic(
                    "single-owner-config-write",
                    "Config-file writes must stay behind the canonical config owner. Fix: move config persistence to src/core/config/ and use write_config_file.",
                    span,
                ),
            );
        }
        let forbidden_conflict_call = matches!(name, "write_conflict" | "write_conflicts")
            || (is_method_call && name == "write_conflict_store");
        if forbidden_conflict_call && !Self::conflict_owner(&self.path) {
            push_unique(
                &mut self.diagnostics,
                super::diagnostic(
                    "single-owner-conflict-write",
                    "Conflict-file writes must stay behind the canonical conflict-store owner. Fix: persist conflicts through src/state/conflicts.rs::write_conflict_store.",
                    span,
                ),
            );
        }
    }
}

fn expr_targets_config_path(expr: &syn::Expr) -> bool {
    struct ConfigPathFinder {
        matched: bool,
    }
    impl<'ast> Visit<'ast> for ConfigPathFinder {
        fn visit_ident(&mut self, ident: &'ast syn::Ident) {
            let text = ident.to_string();
            if matches!(
                text.as_str(),
                "config_path" | "profile_config_path" | "workspace_config_path"
            ) {
                self.matched = true;
            }
        }
        fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
            let value = lit.value();
            if value == "config.json"
                || value.ends_with("/config.json")
                || value.ends_with("\\config.json")
            {
                self.matched = true;
            }
        }
    }
    let mut finder = ConfigPathFinder { matched: false };
    finder.visit_expr(expr);
    finder.matched
}

fn is_direct_file_write_callee(name: &str) -> bool {
    matches!(
        name,
        "write"
            | "write_json_atomic"
            | "write_text_atomic"
            | "write_bytes_atomic"
            | "write_atomic"
            | "create"
    )
}

fn receiver_enables_write(expr: &syn::Expr) -> bool {
    struct WriteFlagFinder {
        matched: bool,
    }
    impl<'ast> Visit<'ast> for WriteFlagFinder {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            let name = call.method.to_string();
            if matches!(
                name.as_str(),
                "write" | "create" | "create_new" | "append" | "truncate"
            ) {
                self.matched = true;
            }
            visit::visit_expr_method_call(self, call);
        }
    }
    let mut finder = WriteFlagFinder { matched: false };
    finder.visit_expr(expr);
    finder.matched
}

impl<'ast> Visit<'ast> for OwnerVisitor {
    fn visit_file(&mut self, node: &'ast syn::File) {
        let previous = self.in_test;
        self.in_test = previous || is_cfg_test_attribute(&node.attrs);
        visit::visit_file(self, node);
        self.in_test = previous;
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        let previous = self.in_test;
        visit::visit_item_mod(self, node);
        self.in_test = previous;
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        if !self.in_test {
            self.check_owner_fn_def(&node.sig.ident);
        }
        let previous = self.in_test;
        visit::visit_item_fn(self, node);
        self.in_test = previous;
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        if !self.in_test {
            self.check_owner_fn_def(&node.sig.ident);
        }
        let previous = self.in_test;
        visit::visit_impl_item_fn(self, node);
        self.in_test = previous;
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        let previous = self.in_test;
        visit::visit_item_impl(self, node);
        self.in_test = previous;
    }

    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        let previous = self.in_test;
        visit::visit_item_trait(self, node);
        self.in_test = previous;
    }

    fn visit_item_const(&mut self, node: &'ast syn::ItemConst) {
        if self.in_test || is_cfg_test_attribute(&node.attrs) {
            return;
        }
        if node.ident == "STREAMS_SCHEMA_VERSION" && !Self::streams_owner(&self.path) {
            push_unique(
                &mut self.diagnostics,
                super::diagnostic(
                    "single-owner-streams-schema",
                    "Multiple stream schema owners make upgrades ambiguous. Fix: define STREAMS_SCHEMA_VERSION only in src/ops/stream.rs.",
                    node.ident.span(),
                ),
            );
        }
        visit::visit_item_const(self, node);
    }

    fn visit_item_static(&mut self, node: &'ast syn::ItemStatic) {
        if self.in_test || is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_item_static(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if !self.in_test {
            if let Some(name) = callee_name(node) {
                self.check_owner_call_name(&name, node.span(), false);
                if is_direct_file_write_callee(&name)
                    && !Self::config_owner(&self.path)
                    && node.args.first().is_some_and(expr_targets_config_path)
                {
                    push_unique(
                        &mut self.diagnostics,
                        super::diagnostic(
                            "single-owner-config-write",
                            "Direct writes to a Soda config path bypass the canonical config owner. Fix: move config persistence to src/core/config/ and use write_config_file.",
                            node.span(),
                        ),
                    );
                }
            }
        }
        visit::visit_expr_call(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if !self.in_test {
            let name = node.method.to_string();
            self.check_owner_call_name(&name, node.span(), true);
            if name == "open"
                && !Self::config_owner(&self.path)
                && node.args.first().is_some_and(expr_targets_config_path)
                && receiver_enables_write(&node.receiver)
            {
                push_unique(
                    &mut self.diagnostics,
                    super::diagnostic(
                        "single-owner-config-write",
                        "Direct writes to a Soda config path bypass the canonical config owner. Fix: move config persistence to src/core/config/ and use write_config_file.",
                        node.span(),
                    ),
                );
            }
        }
        visit::visit_expr_method_call(self, node);
    }
}

const REQUIRED_GOLDEN_LINT_RULES: [&str; 6] = [
    "no-lint-suppression",
    "no-ignored-tests",
    "single-owner-pending-write",
    "single-owner-streams-schema",
    "single-owner-config-write",
    "single-owner-conflict-write",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum GuardFileRole {
    XtaskMain,
    LintsMain,
    LintsTestSleep,
    LintsGoldenGuards,
}

fn guard_file_role(path: &Path) -> Option<GuardFileRole> {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let normalized = normalized.strip_prefix("./").unwrap_or(&normalized);
    if normalized == "xtask/src/main.rs" || normalized.ends_with("/xtask/src/main.rs") {
        Some(GuardFileRole::XtaskMain)
    } else if normalized == "tools/soda-lints/src/main.rs"
        || normalized.ends_with("/tools/soda-lints/src/main.rs")
    {
        Some(GuardFileRole::LintsMain)
    } else if normalized == "tools/soda-lints/src/test_sleep.rs"
        || normalized.ends_with("/tools/soda-lints/src/test_sleep.rs")
    {
        Some(GuardFileRole::LintsTestSleep)
    } else if normalized == "tools/soda-lints/src/golden_guards.rs"
        || normalized.ends_with("/tools/soda-lints/src/golden_guards.rs")
    {
        Some(GuardFileRole::LintsGoldenGuards)
    } else {
        None
    }
}

fn call_path_ends_with(call: &syn::ExprCall, segments: &[&str]) -> bool {
    let syn::Expr::Path(expr_path) = call.func.as_ref() else {
        return false;
    };
    let actual: Vec<String> = expr_path
        .path
        .segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect();
    actual.len() >= segments.len()
        && actual[actual.len() - segments.len()..]
            .iter()
            .zip(segments.iter())
            .all(|(lhs, rhs)| lhs == rhs)
}

fn expr_is_deny_warnings_lit(expr: &syn::Expr) -> bool {
    match expr {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(lit),
            ..
        }) => matches!(lit.value().trim(), "-Dwarnings" | "-D warnings"),
        syn::Expr::Return(ret) => ret.expr.as_deref().is_some_and(expr_is_deny_warnings_lit),
        _ => false,
    }
}

fn block_returns_deny_warnings_lit(block: &syn::Block) -> bool {
    match block.stmts.as_slice() {
        [syn::Stmt::Expr(expr, None)] => expr_is_deny_warnings_lit(expr),
        [syn::Stmt::Expr(syn::Expr::Return(ret), _)] => {
            ret.expr.as_deref().is_some_and(expr_is_deny_warnings_lit)
        }
        _ => false,
    }
}

fn expr_is_lit_str(expr: &syn::Expr, expected: &str) -> bool {
    matches!(
        expr,
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(lit),
            ..
        }) if lit.value() == expected
    )
}

#[derive(Default)]
struct GuardIntegrityVisitor {
    has_check_static_guards_call: bool,
    has_run_soda_lints_call: bool,
    has_clippy_deny_warnings_wire: bool,
    has_ci_clippy_args_deny_warnings: bool,
    passes_ci_clippy_args_to_env: bool,
    has_mod_golden_guards: bool,
    has_golden_guards_lint_call: bool,
    active_diagnostic_rules: HashSet<String>,
}

impl<'ast> Visit<'ast> for GuardIntegrityVisitor {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        if node.ident == "golden_guards" {
            self.has_mod_golden_guards = true;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        if node.sig.ident == "ci_clippy_args" && block_returns_deny_warnings_lit(&node.block) {
            self.has_ci_clippy_args_deny_warnings = true;
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_impl_item_fn(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_item_impl(self, node);
    }

    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_item_trait(self, node);
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_trait_item_fn(self, node);
    }

    fn visit_item_const(&mut self, node: &'ast syn::ItemConst) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_item_const(self, node);
    }

    fn visit_item_static(&mut self, node: &'ast syn::ItemStatic) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_item_static(self, node);
    }

    fn visit_item_struct(&mut self, node: &'ast syn::ItemStruct) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_item_struct(self, node);
    }

    fn visit_item_enum(&mut self, node: &'ast syn::ItemEnum) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_item_enum(self, node);
    }

    fn visit_item_type(&mut self, node: &'ast syn::ItemType) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_item_type(self, node);
    }

    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_item_use(self, node);
    }

    fn visit_item_macro(&mut self, node: &'ast syn::ItemMacro) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_item_macro(self, node);
    }

    fn visit_expr_block(&mut self, node: &'ast syn::ExprBlock) {
        if is_cfg_test_attribute(&node.attrs) {
            return;
        }
        visit::visit_expr_block(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let method = node.method.to_string();
        if method == "env" && node.args.len() >= 2 && expr_is_lit_str(&node.args[0], "CLIPPY_ARGS")
        {
            if expr_is_deny_warnings_lit(&node.args[1]) {
                self.has_clippy_deny_warnings_wire = true;
            }
            if let syn::Expr::Call(call) = &node.args[1] {
                if call_path_ends_with(call, &["ci_clippy_args"]) {
                    self.passes_ci_clippy_args_to_env = true;
                }
            }
        } else if matches!(method.as_str(), "arg" | "args")
            && node.args.iter().any(expr_is_deny_warnings_lit)
        {
            self.has_clippy_deny_warnings_wire = true;
        }
        visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if call_path_ends_with(node, &["golden", "check_static_guards"]) {
            self.has_check_static_guards_call = true;
        }
        if call_path_ends_with(node, &["run_soda_lints"]) {
            self.has_run_soda_lints_call = true;
        }
        if call_path_ends_with(node, &["golden_guards", "lint"]) {
            self.has_golden_guards_lint_call = true;
        }
        if call_path_ends_with(node, &["super", "diagnostic"]) {
            if let Some(syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(rule_lit),
                ..
            })) = node.args.first()
            {
                self.active_diagnostic_rules.insert(rule_lit.value());
            }
        }
        visit::visit_expr_call(self, node);
    }
}

fn check_guard_file_integrity(path: &Path, syntax: &syn::File) -> Vec<super::Diagnostic> {
    let Some(role) = guard_file_role(path) else {
        return Vec::new();
    };
    let mut visitor = GuardIntegrityVisitor::default();
    visitor.visit_file(syntax);
    let span = proc_macro2::Span::call_site();
    let mut diagnostics = Vec::new();
    match role {
        GuardFileRole::XtaskMain => {
            if !visitor.has_check_static_guards_call {
                diagnostics.push(super::diagnostic(
                    "guard-integrity",
                    "xtask/src/main.rs must call golden::check_static_guards(...) in non-test code. Fix: restore golden::check_static_guards(root)? in run_static_ci_gates.",
                    span,
                ));
            }
            if !visitor.has_run_soda_lints_call {
                diagnostics.push(super::diagnostic(
                    "guard-integrity",
                    "xtask/src/main.rs must call run_soda_lints(...) in non-test code. Fix: restore run_soda_lints in run_static_ci_gates.",
                    span,
                ));
            }
            let enforces_clippy_deny = visitor.has_clippy_deny_warnings_wire
                || (visitor.has_ci_clippy_args_deny_warnings
                    && visitor.passes_ci_clippy_args_to_env);
            if !enforces_clippy_deny {
                diagnostics.push(super::diagnostic(
                    "guard-integrity",
                    "xtask/src/main.rs must pass -Dwarnings to Clippy via CLIPPY_ARGS or arg(...) in non-test code. Fix: wire -Dwarnings to Clippy.",
                    span,
                ));
            }
        }
        GuardFileRole::LintsMain => {
            if !visitor.has_mod_golden_guards {
                diagnostics.push(super::diagnostic(
                    "guard-integrity",
                    "tools/soda-lints/src/main.rs must declare mod golden_guards; in non-test code. Fix: restore mod golden_guards;.",
                    span,
                ));
            }
            if !visitor.has_golden_guards_lint_call {
                diagnostics.push(super::diagnostic(
                    "guard-integrity",
                    "tools/soda-lints/src/main.rs must invoke golden_guards::lint(...) in non-test code. Fix: restore golden_guards::lint(path, &syntax).",
                    span,
                ));
            }
        }
        GuardFileRole::LintsTestSleep => {
            if !visitor.has_golden_guards_lint_call {
                diagnostics.push(super::diagnostic(
                    "guard-integrity",
                    "tools/soda-lints/src/test_sleep.rs must invoke golden_guards::lint(...) in non-test code. Fix: restore crate::golden_guards::lint(path, &syntax).",
                    span,
                ));
            }
        }
        GuardFileRole::LintsGoldenGuards => {
            for rule in REQUIRED_GOLDEN_LINT_RULES {
                if !visitor.active_diagnostic_rules.contains(rule) {
                    diagnostics.push(super::diagnostic(
                        "guard-integrity",
                        "tools/soda-lints/src/golden_guards.rs must actively emit every required golden lint rule via super::diagnostic(...). Fix: restore the missing golden lint rule diagnostic call.",
                        span,
                    ));
                    break;
                }
            }
        }
    }
    diagnostics
}

pub(super) fn lint(path: &Path, syntax: &syn::File) -> Vec<super::Diagnostic> {
    let src_relative = src_relative(path);
    let in_scanned_test_path = src_relative.as_deref().is_some_and(is_test_path_relative);
    let mut diagnostics = Vec::new();

    let mut suppression = SuppressionVisitor::default();
    suppression.visit_file(syntax);
    for attribute in &syntax.attrs {
        if attribute.path().is_ident("allow") || attribute.path().is_ident("expect") {
            push_unique(
                &mut diagnostics,
                super::diagnostic(
                    "no-lint-suppression",
                    "Remove the suppression and resolve the underlying lint. Fix: remove #[allow] or #[expect] and repair the source instead.",
                    attribute.span(),
                ),
            );
        }
    }
    for diagnostic in suppression.diagnostics {
        push_unique(&mut diagnostics, diagnostic);
    }

    let mut ignore = IgnoreVisitor::default();
    ignore.visit_file(syntax);
    diagnostics.extend(ignore.diagnostics);

    if let Some(relative) = src_relative {
        let in_src = !relative.is_empty();
        if in_src && !in_scanned_test_path && !is_test_file_relative(&relative) {
            let mut owner = OwnerVisitor::new(path);
            owner.visit_file(syntax);
            diagnostics.extend(owner.diagnostics);
        }
    }

    diagnostics.extend(check_guard_file_integrity(path, syntax));

    let mut seen = HashSet::new();
    diagnostics
        .retain(|diagnostic| seen.insert((diagnostic.rule, diagnostic.line, diagnostic.column)));
    diagnostics
}

fn is_test_path_relative(relative: &str) -> bool {
    relative.split('/').any(|part| part == "tests")
}

fn is_test_file_relative(relative: &str) -> bool {
    let file = relative.rsplit('/').next().unwrap_or(relative);
    file == "tests.rs" || file.ends_with("_tests.rs")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(path: &str, source: &str) -> Vec<(&'static str, String)> {
        let syntax = syn::parse_file(source).expect("source parses");
        lint(Path::new(path), &syntax)
            .into_iter()
            .map(|diagnostic| (diagnostic.rule, diagnostic.message.to_string()))
            .collect()
    }

    fn find_rule(rules: &[(&'static str, String)], rule: &str) -> bool {
        rules
            .iter()
            .any(|(name, message)| *name == rule && message.contains("Fix:"))
    }

    #[test]
    fn no_lint_suppression_rejects_allow_and_expect() {
        let red = rules(
            "src/lib.rs",
            "#[allow(dead_code)]\n#[expect(unused_variables)]\nfn hidden() {}",
        );
        assert!(find_rule(&red, "no-lint-suppression"));
        assert!(rules("src/lib.rs", "fn visible() {}").is_empty());
    }

    #[test]
    fn no_ignored_tests_rejects_ignored_items() {
        let red = rules("tests/ignored.rs", "#[ignore = \"flaky\"]\nfn ignored() {}");
        assert!(find_rule(&red, "no-ignored-tests"));
        assert!(rules("tests/visible.rs", "#[test]\nfn visible() {}").is_empty());
    }

    #[test]
    fn pending_writes_reject_outside_canonical_owner() {
        let red = rules(
            "src/lib.rs",
            "fn save(value: Pending) { write_pending(value); }",
        );
        assert!(find_rule(&red, "single-owner-pending-write"));
        let allowed = rules(
            "src/state/workspace_store/pending_ops.rs",
            "fn save(value: Pending) { sidecar::write_pending(value); }",
        );
        assert!(allowed.is_empty());
    }

    #[test]
    fn streams_schema_rejects_duplicate_outside_owner() {
        let red = rules("src/lib.rs", "const STREAMS_SCHEMA_VERSION: u32 = 5;");
        assert!(find_rule(&red, "single-owner-streams-schema"));
        let red_shadow = rules(
            "src/state/stream/mod.rs",
            "const STREAMS_SCHEMA_VERSION: u32 = 5;",
        );
        assert!(find_rule(&red_shadow, "single-owner-streams-schema"));
        let allowed = rules(
            "src/ops/stream.rs",
            "const STREAMS_SCHEMA_VERSION: u32 = 4;",
        );
        assert!(allowed.is_empty());
    }

    #[test]
    fn config_writes_reject_outside_canonical_owner() {
        let red = rules(
            "src/lib.rs",
            "fn save(path: &Path) { write_config_file(path, &ConfigFile); }",
        );
        assert!(find_rule(&red, "single-owner-config-write"));
        let red_direct = rules(
            "src/lib.rs",
            "fn save(root: &Path) { fs::write(workspace_config_path(root), b\"{}\"); }",
        );
        assert!(find_rule(&red_direct, "single-owner-config-write"));
        let red_open = rules(
            "src/lib.rs",
            "fn save(root: &Path) { OpenOptions::new().write(true).open(root.join(\"config.json\")); }",
        );
        assert!(find_rule(&red_open, "single-owner-config-write"));
        let red_method = rules(
            "src/lib.rs",
            "fn save(store: &Store, p: &Path) { store.write_config_file(p); }",
        );
        assert!(find_rule(&red_method, "single-owner-config-write"));
        let red_method_def = rules(
            "src/lib.rs",
            "impl Store { fn write_config_file(&self) {} }",
        );
        assert!(find_rule(&red_method_def, "single-owner-config-write"));
        let red_pending_def = rules("src/lib.rs", "impl Store { fn write_pending(&self) {} }");
        assert!(find_rule(&red_pending_def, "single-owner-pending-write"));
        let allowed = rules(
            "src/core/config/mod.rs",
            "fn save(path: &Path) { write_config_file(path, &ConfigFile); }",
        );
        assert!(allowed.is_empty());
    }

    #[test]
    fn conflict_writes_reject_outside_canonical_owner() {
        let red_call = rules(
            "src/lib.rs",
            "fn save(path: &Path) { write_conflicts(path, vec![]); }",
        );
        assert!(find_rule(&red_call, "single-owner-conflict-write"));
        let red_def = rules("src/lib.rs", "fn write_conflict_store(path: &Path) {}");
        assert!(find_rule(&red_def, "single-owner-conflict-write"));
        let red_method_def = rules(
            "src/lib.rs",
            "impl Store { fn write_conflict_store(&self) {} }",
        );
        assert!(find_rule(&red_method_def, "single-owner-conflict-write"));
        let red_method_call = rules(
            "src/lib.rs",
            "fn save(store: &Store) { store.write_conflicts(); }",
        );
        assert!(find_rule(&red_method_call, "single-owner-conflict-write"));
        let red_store_method_call = rules(
            "src/lib.rs",
            "fn save(store: &Store) { store.write_conflict_store(); }",
        );
        assert!(find_rule(
            &red_store_method_call,
            "single-owner-conflict-write"
        ));
        let canonical_call = rules(
            "src/ops/merge.rs",
            "fn save(path: &Path) { conflicts::write_conflict_store(path, vec![]); }",
        );
        assert!(canonical_call.is_empty());
        let allowed = rules(
            "src/state/conflicts.rs",
            "fn write_conflict_store(path: &Path) { write_conflicts(path, vec![]); }",
        );
        assert!(allowed.is_empty());
    }

    #[test]
    fn guard_file_integrity_uses_syn_ast_for_active_calls_and_rules() {
        let red_raw_string = rules(
            "tools/soda-lints/src/golden_guards.rs",
            "fn lint() { let _ = r#\"super::diagnostic(\"no-lint-suppression\", \"raw\", s)\"#; }",
        );
        assert!(find_rule(&red_raw_string, "guard-integrity"));

        let red_cfg_test_only = rules(
            "xtask/src/main.rs",
            "trait T { #[cfg(test)] fn t<I: Iterator<Item = u8>>(_: [u8; { 1 }]) { golden::check_static_guards(); run_soda_lints(); cmd.env(\"CLIPPY_ARGS\", \"-Dwarnings\"); } }",
        );
        assert!(find_rule(&red_cfg_test_only, "guard-integrity"));

        let red_unused_clippy_lit = rules(
            "xtask/src/main.rs",
            "fn run() { golden::check_static_guards(); run_soda_lints(); let _ = \"-Dwarnings\"; }",
        );
        assert!(find_rule(&red_unused_clippy_lit, "guard-integrity"));

        let red_spoofed_helper = rules(
            "xtask/src/main.rs",
            "fn ci_clippy_args() -> &'static str { let _ = \"-Dwarnings\"; \"\" }\nfn run(cmd: &mut Cmd) { golden::check_static_guards(); run_soda_lints(); cmd.env(\"CLIPPY_ARGS\", ci_clippy_args()); }",
        );
        assert!(find_rule(&red_spoofed_helper, "guard-integrity"));

        let red_substring_flag = rules(
            "xtask/src/main.rs",
            "fn ci_clippy_args() -> &'static str { \"not-a-flag-Dwarnings\" }\nfn run(cmd: &mut Cmd) { golden::check_static_guards(); run_soda_lints(); cmd.env(\"CLIPPY_ARGS\", ci_clippy_args()); }",
        );
        assert!(find_rule(&red_substring_flag, "guard-integrity"));

        let green_xtask = rules(
            "xtask/src/main.rs",
            "#[cfg(test)] fn t<I: Iterator<Item = u8>>(_: [u8; { 1 }]) {}\nfn ci_clippy_args() -> &'static str { \"-Dwarnings\" }\nfn run(cmd: &mut Cmd) { golden::check_static_guards(); run_soda_lints(); cmd.env(\"CLIPPY_ARGS\", ci_clippy_args()); }",
        );
        assert!(green_xtask.is_empty());
    }
}
