use std::borrow::Cow;
use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

mod golden_guards;
mod platform_guard;
mod rust_style;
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
    serde_json_value_aliases: HashSet<String>,
    process_api_aliases: HashSet<String>,
    environment_module_aliases: HashSet<String>,
    environment_function_aliases: HashSet<String>,
    alias_scope_stack: Vec<AliasScopeSnapshot>,
    allow_process_spawn: bool,
    allow_configured_credential_helper: bool,
    allow_unsafe_code: bool,
    allow_platform_environment: bool,
    external_environment_keys: &'static [&'static str],
    allowed_legacy_long_cli_flags: &'static [&'static str],
    in_test: bool,
    in_input_type: bool,
    in_borrowed_type: bool,
    in_draw_tree_file: bool,
    in_tree_customdraw: bool,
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
        self.enter_module_scope(&node.items);
        visit::visit_file(self, node);
        self.pop_alias_scope();
        self.in_test = previous_in_test;
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        let previous_in_test = self.in_test;
        self.in_test = previous_in_test || test_sleep::test_attributes(&node.attrs);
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

    fn visit_block(&mut self, node: &'ast syn::Block) {
        self.enter_block_scope(node);
        visit::visit_block(self, node);
        self.pop_alias_scope();
    }

    fn visit_expr_unsafe(&mut self, node: &'ast syn::ExprUnsafe) {
        if !self.allow_unsafe_code {
            self.diagnostics.push(diagnostic(
                "no-unsafe-code",
                "use safe Rust instead of introducing an unsafe block",
                node.span(),
            ));
        }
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
    lint_source_with_policy(source, false, false, false, false, &[], Path::new(""))
}

fn lint_syntax_at_path(path: &Path, syntax: &syn::File) -> Vec<Diagnostic> {
    lint_syntax_at_path_with_test_context(path, syntax, false)
}

fn lint_syntax_at_path_with_test_context(
    path: &Path,
    syntax: &syn::File,
    inherited_test: bool,
) -> Vec<Diagnostic> {
    let update_process_path = Path::new("src")
        .join("maintenance")
        .join("update_process.rs");
    let owned_process_path = Path::new("src").join("core").join("owned_process.rs");
    let native_vdiff_worker_path = Path::new("src").join("review").join("review_vdiff.rs");
    let hook_protocol_path = Path::new("src").join("guard").join("hook_protocol.rs");
    let git_engine_remotes_path = Path::new("src")
        .join("git")
        .join("git_engine")
        .join("remotes.rs");
    let process_probe_fixture_path = Path::new("tests")
        .join("support")
        .join("process_probe_fixture.rs");
    let mut visitor = LintVisitor {
        allow_process_spawn: path.ends_with(update_process_path)
            || path.ends_with(&owned_process_path)
            || path.ends_with(native_vdiff_worker_path)
            || path.ends_with(&hook_protocol_path),
        allow_configured_credential_helper: path.ends_with(git_engine_remotes_path),
        allow_unsafe_code: path
            .to_string_lossy()
            .replace('\\', "/")
            .contains("windows/src/"),
        allow_platform_environment: false,
        external_environment_keys: if path.ends_with(&process_probe_fixture_path) {
            &["SODA_PROCESS_PROBE", "SODA_PROCESS_REMOVE"]
        } else if path.ends_with(&hook_protocol_path) {
            // WHY: Standard OS executable discovery contract for POSIX hook shell lookup.
            &["PATH"]
        } else if path.ends_with(&owned_process_path) {
            // WHY: Standard OS executable discovery contract for Windows direct-spawn resolution.
            &["PATH", "PATHEXT"]
        } else {
            &[]
        },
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
                    "no-environment-config"
                        | "no-native-tree-default-suppression"
                        | "no-selected-tree-accent-bar"
                )
            })
            .collect()
    } else if normalized.starts_with("tests/")
        || normalized.starts_with("windows/")
        || normalized.starts_with("xtask/")
    {
        diagnostics
            .into_iter()
            .filter(|diagnostic| diagnostic.rule == "no-environment-config")
            .collect()
    } else {
        Vec::new()
    }
}

fn lint_source_at_path(path: &Path, source: &str) -> Result<Vec<Diagnostic>, String> {
    let syntax = syn::parse_file(source).map_err(|error| format!("parse error: {error}"))?;
    let mut diagnostics = lint_syntax_at_path(path, &syntax);
    diagnostics.extend(test_sleep::lint(path, &syntax));
    diagnostics.extend(golden_guards::lint(path, &syntax));
    Ok(diagnostics)
}

#[cfg(test)]
fn lint_source_with_policy(
    source: &str,
    allow_process_spawn: bool,
    allow_configured_credential_helper: bool,
    allow_platform_environment: bool,
    allow_unsafe_code: bool,
    external_environment_keys: &'static [&'static str],
    path: &Path,
) -> Result<Vec<Diagnostic>, String> {
    let syntax = syn::parse_file(source).map_err(|error| format!("parse error: {error}"))?;
    let mut visitor = LintVisitor {
        allow_process_spawn,
        allow_configured_credential_helper,
        allow_unsafe_code,
        allow_platform_environment,
        external_environment_keys,
        ..LintVisitor::default()
    };
    visitor.visit_file(&syntax);
    visitor.diagnostics.extend(test_sleep::lint(path, &syntax));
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
    } else if command == "check-env" {
        findings
            .into_iter()
            .filter(|finding| finding.diagnostic.rule == "no-environment-config")
            .collect()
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
    eprintln!("       soda-lints check-env <rust-source>...");
    eprintln!("       soda-lints check-tests <rust-source>...");
    eprintln!("       soda-lints check-policy [--max-prose-comments <n>] <source>...");
    eprintln!("       soda-lints check-structure <rust-source>...");
}

fn parse_policy_args(arguments: &[String]) -> Result<(Option<usize>, &[String]), String> {
    if let Some(first) = arguments.first() {
        if first == "--max-prose-comments" {
            let value = arguments
                .get(1)
                .ok_or_else(|| "--max-prose-comments requires a non-negative integer".to_owned())?;
            let max_prose = value
                .parse::<usize>()
                .map_err(|_| format!("invalid --max-prose-comments value: {value}"))?;
            return Ok((Some(max_prose), &arguments[2..]));
        }
    }
    Ok((None, arguments))
}

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let Some(command) = args.next() else {
        print_usage();
        return ExitCode::from(2);
    };
    let arguments = args.collect::<Vec<_>>();

    if command != "check"
        && command != "check-ci"
        && command != "check-env"
        && command != "check-tests"
        && command != "check-policy"
        && command != "check-structure"
    {
        print_usage();
        return ExitCode::from(2);
    }

    let (max_prose_comments, paths) = if command == "check-policy" {
        match parse_policy_args(&arguments) {
            Ok(parsed) => parsed,
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::from(2);
            }
        }
    } else {
        (None, arguments.as_slice())
    };
    if paths.is_empty() {
        print_usage();
        return ExitCode::from(2);
    }
    let findings = match if command == "check-ci" {
        test_sleep::collect_ci_findings(paths)
    } else if command == "check-policy" {
        test_sleep::collect_policy_findings(paths)
    } else if command == "check-structure" {
        structure::collect_findings(paths)
    } else if command == "check-tests" {
        test_sleep::collect_findings(paths)
    } else {
        collect_findings(paths)
    } {
        Ok(findings) => findings,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let findings = filter_findings_for_command(&command, findings);

    if let Some(max_prose) = max_prose_comments {
        let mut prose = Vec::new();
        let mut blocking = Vec::new();
        for finding in findings {
            if finding.diagnostic.rule == "no-prose-comments" {
                prose.push(finding);
            } else {
                blocking.push(finding);
            }
        }
        for finding in &blocking {
            println!(
                "{}:{}:{}: {}: {}",
                finding.path,
                finding.diagnostic.line,
                finding.diagnostic.column,
                finding.diagnostic.rule,
                finding.diagnostic.message
            );
        }
        let prose_exceeded = prose.len() > max_prose;
        if prose_exceeded {
            println!(
                "no-prose-comments ratchet exceeded: found {}, max allowed {}",
                prose.len(),
                max_prose
            );
            for finding in &prose {
                println!(
                    "{}:{}:{}: {}: {}",
                    finding.path,
                    finding.diagnostic.line,
                    finding.diagnostic.column,
                    finding.diagnostic.rule,
                    finding.diagnostic.message
                );
            }
        }
        return if blocking.is_empty() && !prose_exceeded {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        };
    }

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
    use super::{
        collect_rust_sources, filter_findings_for_command, lint_source, lint_source_at_path,
        Diagnostic, Finding,
    };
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

    fn read_repo_fixture(relative_path: &str) -> String {
        // WHY: Read fixture files at test runtime so changes outside `tools/soda-lints/` do not invalidate Cargo's fingerprint for `soda-lints`.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        fs::read_to_string(root.join(relative_path))
            .unwrap_or_else(|error| panic!("read repo fixture {relative_path}: {error}"))
    }

    #[test]
    fn production_output_bad_fixture_is_rejected() {
        let source = read_repo_fixture("fixtures/anti-slop/production-output/bad.rs");
        let diagnostics = lint_source(&source).expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.rule == "no-production-output" }));
    }

    #[test]
    fn production_output_good_fixture_is_accepted() {
        let source = read_repo_fixture("fixtures/anti-slop/production-output/good.rs");
        let diagnostics = lint_source(&source).expect("good fixture parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn unchecked_failure_bad_fixture_is_rejected() {
        let source = read_repo_fixture("fixtures/anti-slop/unchecked-failure/bad.rs");
        let diagnostics = lint_source(&source).expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.rule == "no-unchecked-failure" }));
    }

    #[test]
    fn unchecked_failure_good_fixture_is_accepted() {
        let source = read_repo_fixture("fixtures/anti-slop/unchecked-failure/good.rs");
        let diagnostics = lint_source(&source).expect("good fixture parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn invalid_source_fails_closed() {
        let error = lint_source("fn broken(").expect_err("invalid source must be rejected");
        assert!(error.starts_with("parse error:"));
    }

    #[test]
    fn unsafe_code_bad_fixture_is_rejected() {
        let source = read_repo_fixture("fixtures/anti-slop/unsafe-code/bad.rs");
        let diagnostics = lint_source(&source).expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-unsafe-code"));
    }

    #[test]
    fn unsafe_code_good_fixture_is_accepted() {
        let source = read_repo_fixture("fixtures/anti-slop/unsafe-code/good.rs");
        let diagnostics = lint_source(&source).expect("good fixture parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn process_spawn_bad_fixture_is_rejected() {
        let source = read_repo_fixture("fixtures/anti-slop/architecture/process-spawn/bad.rs");
        let diagnostics = lint_source(&source).expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-process-spawn"));
    }

    #[test]
    fn process_spawn_good_fixture_is_accepted() {
        let source = read_repo_fixture("fixtures/anti-slop/architecture/process-spawn/good.rs");
        let diagnostics = lint_source(&source).expect("good fixture parses");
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
            Path::new("src/git/git_engine/remotes.rs"),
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
        let source = read_repo_fixture("src/maintenance/update_process.rs");
        let diagnostics =
            lint_source_at_path(Path::new("src/maintenance/update_process.rs"), &source)
                .expect("update process source parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn literal_child_command_is_rejected_in_update_process_boundary() {
        let diagnostics = lint_source_at_path(
            Path::new("src/maintenance/update_process.rs"),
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
            Path::new("src/core/owned_process.rs"),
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
            Path::new("src/core/owned_process.rs"),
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
    fn owned_process_source_allows_os_executable_discovery_env_keys() {
        let allowed = lint_source_at_path(
            Path::new("src/core/owned_process.rs"),
            r#"
            fn resolve() -> (Option<std::ffi::OsString>, Option<std::ffi::OsString>) {
                (std::env::var_os("PATH"), std::env::var_os("PATHEXT"))
            }
            "#,
        )
        .expect("owned process env lookup source parses");
        assert!(allowed.is_empty(), "{allowed:?}");

        let rejected = lint_source_at_path(
            Path::new("src/core/owned_process.rs"),
            r#"
            fn read_config() -> Option<std::ffi::OsString> {
                std::env::var_os("SODA_CUSTOM_CONFIG")
            }
            "#,
        )
        .expect("owned process config env source parses");
        assert!(rejected
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-environment-config"));
    }

    #[test]
    fn literal_child_command_is_rejected_in_owned_process_boundary() {
        let diagnostics = lint_source_at_path(
            Path::new("src/core/owned_process.rs"),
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
        let source = read_repo_fixture("fixtures/anti-slop/architecture/environment-config/bad.rs");
        let diagnostics = lint_source(&source).expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-environment-config"));
    }

    #[test]
    fn environment_config_good_fixture_is_accepted() {
        let source =
            read_repo_fixture("fixtures/anti-slop/architecture/environment-config/good.rs");
        let diagnostics = lint_source(&source).expect("good fixture parses");
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn external_environment_contract_literal_reads_are_rejected() {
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
                    let diagnostics =
                        lint_source_at_path(&path, &source).expect("contract source parses");
                    assert_eq!(
                        diagnostics
                            .iter()
                            .map(|diagnostic| diagnostic.rule)
                            .collect::<Vec<_>>(),
                        ["no-environment-config"],
                        "{owner}: {function}({key})"
                    );
                }
            }
        }
    }

    #[test]
    fn hook_protocol_allows_only_path_environment_contract() {
        let hook_path = Path::new("src").join("guard").join("hook_protocol.rs");
        let allowed = lint_source_at_path(&hook_path, r#"fn read() { std::env::var_os("PATH"); }"#)
            .expect("parse allowed hook_protocol PATH lookup");
        assert!(
            allowed.is_empty(),
            "hook_protocol.rs must allow OS PATH lookup, got {allowed:?}"
        );

        let rejected = lint_source_at_path(
            &hook_path,
            r#"fn read() { std::env::var_os("SODA_HOOK_SHELL"); }"#,
        )
        .expect("parse disallowed hook_protocol env lookup");
        assert_eq!(
            rejected.iter().map(|d| d.rule).collect::<Vec<_>>(),
            vec!["no-environment-config"]
        );

        let other = lint_source_at_path(
            Path::new("src/other.rs"),
            r#"fn read() { std::env::var_os("PATH"); }"#,
        )
        .expect("parse disallowed PATH lookup in other.rs");
        assert_eq!(
            other.iter().map(|d| d.rule).collect::<Vec<_>>(),
            vec!["no-environment-config"]
        );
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
    fn platform_environment_owner_policy_is_rejected() {
        let path = Path::new("rust").join("src").join("config.rs");
        let diagnostics = lint_source_at_path(
            &path,
            r#"fn read() { std::env::var_os("HOME"); std::env::var_os("USERPROFILE"); }"#,
        )
        .expect("platform source parses");
        assert_eq!(
            diagnostics
                .iter()
                .map(|diagnostic| diagnostic.rule)
                .collect::<Vec<_>>(),
            ["no-environment-config", "no-environment-config"]
        );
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
            Path::new("src/review/review_vdiff.rs"),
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
        let source = read_repo_fixture("fixtures/anti-slop/dynamic-boundary/bad.rs");
        let diagnostics = lint_source(&source).expect("bad fixture parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-unvalidated-payload"));
    }

    #[test]
    fn dynamic_boundary_good_fixture_is_accepted() {
        let source = read_repo_fixture("fixtures/anti-slop/dynamic-boundary/good.rs");
        let diagnostics = lint_source(&source).expect("good fixture parses");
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
    fn conditional_block_imports_restore_alias_scope() {
        let diagnostics = lint_source(
            r#"
            use std::env as config;
            fn canonicalize(enabled: bool) {
                if enabled {
                    use std::process as config;
                    let _ = config::Command::new("git");
                } else {
                    let _ = config::var("SODA_TEST");
                }
            }
            "#,
        )
        .expect("conditional block source parses");
        assert!(
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.rule == "no-environment-config")
                .count()
                == 1,
            "conditional block aliases must not leak into sibling branches"
        );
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
    fn check_env_does_not_filter_ui_environment_diagnostics() {
        let diagnostics = lint_source_at_path(
            Path::new("windows/src/window.rs"),
            r#"
            fn ui_config() {
                let _ = std::env::var("SODA_TEST_CONFIG");
            }
            "#,
        )
        .expect("UI environment source parses");
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule == "no-environment-config"));
    }

    #[test]
    fn command_filter_separates_check_env_from_ui_check() {
        let environment = Finding {
            path: "windows/src/window.rs".to_owned(),
            diagnostic: Diagnostic {
                rule: "no-environment-config",
                message: Cow::Borrowed("environment config"),
                line: 1,
                column: 1,
            },
        };
        let native = Finding {
            path: "windows/src/window.rs".to_owned(),
            diagnostic: Diagnostic {
                rule: "no-native-tree-default-suppression",
                message: Cow::Borrowed("tree default suppression"),
                line: 1,
                column: 1,
            },
        };

        assert_eq!(
            filter_findings_for_command("check-env", vec![environment.clone(), native.clone()])
                .len(),
            1
        );
        assert_eq!(
            filter_findings_for_command("check", vec![environment, native]).len(),
            1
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
        fs::write(root.join("a_small.rs"), "fn a() { println!(\"a\"); }\n")
            .expect("write small fixture");
        fs::write(
            root.join("b_large.rs"),
            format!("{padding}fn b() {{ println!(\"b\"); }}\n"),
        )
        .expect("write large fixture");
        fs::write(root.join("c_mid.rs"), "fn c() { println!(\"c\"); }\n")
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
            lint_source("fn bad(value: serde_json::Value) { println!(\"{value:?}\"); }")
                .expect("source parses");
        assert_eq!(diagnostics[0].line, 1);
        assert_eq!(diagnostics[0].column, 15);
        assert_eq!(diagnostics[1].line, 1);
        assert!(diagnostics[1].column > diagnostics[0].column);
    }

    #[test]
    fn check_ci_filters_each_workspace_root_in_one_pass() {
        let env_diag = Diagnostic {
            rule: "no-environment-config",
            message: Cow::Borrowed("env"),
            line: 1,
            column: 1,
        };
        let output_diag = Diagnostic {
            rule: "no-production-output",
            message: Cow::Borrowed("out"),
            line: 2,
            column: 1,
        };
        let tree_diag = Diagnostic {
            rule: "no-selected-tree-accent-bar",
            message: Cow::Borrowed("tree"),
            line: 3,
            column: 1,
        };
        let sample = vec![env_diag.clone(), output_diag.clone(), tree_diag.clone()];

        let src_rules: Vec<&str> = super::filter_ci_lint_diagnostics("src/lib.rs", sample.clone())
            .into_iter()
            .map(|diag| diag.rule)
            .collect();
        assert_eq!(
            src_rules,
            vec![
                "no-environment-config",
                "no-production-output",
                "no-selected-tree-accent-bar",
            ]
        );

        let ui_src_rules: Vec<&str> =
            super::filter_ci_lint_diagnostics("windows/src/window.rs", sample.clone())
                .into_iter()
                .map(|diag| diag.rule)
                .collect();
        assert_eq!(
            ui_src_rules,
            vec!["no-environment-config", "no-selected-tree-accent-bar"]
        );

        for path in [
            "tests/integration.rs",
            "windows/tests/integration.rs",
            "xtask/src/main.rs",
        ] {
            let rules: Vec<&str> = super::filter_ci_lint_diagnostics(path, sample.clone())
                .into_iter()
                .map(|diag| diag.rule)
                .collect();
            assert_eq!(rules, vec!["no-environment-config"], "root {path}");
        }

        assert!(super::filter_ci_lint_diagnostics("ui-contract/src/lib.rs", sample).is_empty());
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
