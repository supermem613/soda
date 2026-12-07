use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Barrier, Mutex, OnceLock};

use syn::parse::Parser;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use super::test_policy::{self, Role};
use super::{diagnostic, Diagnostic};

pub(super) fn lint(path: &Path, syntax: &syn::File) -> Vec<Diagnostic> {
    lint_with_context(path, syntax, false)
}

fn lint_with_context(path: &Path, syntax: &syn::File, inherited_test: bool) -> Vec<Diagnostic> {
    lint_with_rules(path, syntax, inherited_test, false)
}

fn lint_with_rules(
    path: &Path,
    syntax: &syn::File,
    inherited_test: bool,
    all_rules: bool,
) -> Vec<Diagnostic> {
    let loopback_struct_fields = if all_rules {
        Rc::new(collect_loopback_struct_fields(syntax))
    } else {
        Rc::new(HashSet::new())
    };
    let mut visitor = SleepVisitor {
        path,
        in_test: inherited_test || path.components().any(|part| part.as_os_str() == "tests"),
        scope: Scope {
            loopback_struct_fields,
            ..Scope::default()
        },
        symbols: Vec::new(),
        waiting: false,
        summarizing: false,
        all_rules,
        loops: Vec::new(),
        diagnostics: Vec::new(),
    };
    visitor.visit_file(syntax);
    visitor.diagnostics
}

fn impl_target_struct_name(self_ty: &syn::Type) -> Option<String> {
    match self_ty {
        syn::Type::Path(type_path) => type_path
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string()),
        syn::Type::Group(group) => impl_target_struct_name(&group.elem),
        syn::Type::Paren(paren) => impl_target_struct_name(&paren.elem),
        _ => None,
    }
}

fn collect_loopback_struct_fields(syntax: &syn::File) -> HashSet<(String, String)> {
    struct Collector {
        scope: Scope,
        candidates: HashMap<(String, String), bool>,
        structs_with_rest: HashSet<String>,
        invalidated_global_fields: HashSet<String>,
        invalidated_struct_fields: HashSet<(String, String)>,
    }

    impl Collector {
        fn enter_items(&mut self, items: &[&syn::Item]) {
            for item in items {
                let name = match item {
                    syn::Item::Fn(item) => Some(&item.sig.ident),
                    syn::Item::Mod(item) => Some(&item.ident),
                    syn::Item::Struct(item) => Some(&item.ident),
                    syn::Item::Enum(item) => Some(&item.ident),
                    syn::Item::Const(item) => Some(&item.ident),
                    syn::Item::Static(item) => Some(&item.ident),
                    _ => None,
                };
                if let Some(name) = name {
                    self.scope
                        .bindings
                        .insert(name.to_string(), Binding::Shadowed);
                }
            }
            for item in items {
                if let syn::Item::Use(item) = item {
                    self.scope.import(&item.tree, &mut Vec::new());
                }
            }
        }

        fn invalidate_field_expr(&mut self, expr: &syn::Expr) {
            let mut current = expr;
            while let syn::Expr::Paren(paren) = current {
                current = &paren.expr;
            }
            let syn::Expr::Field(field) = current else {
                return;
            };
            let syn::Member::Named(name) = &field.member else {
                return;
            };
            let field_name = name.to_string();
            if let (syn::Expr::Path(base), Some(struct_name)) =
                (field.base.as_ref(), &self.scope.current_impl_struct)
            {
                if base.path.is_ident("self") {
                    self.invalidated_struct_fields
                        .insert((struct_name.clone(), field_name));
                    return;
                }
            }
            self.invalidated_global_fields.insert(field_name);
        }
    }

    impl<'ast> Visit<'ast> for Collector {
        fn visit_file(&mut self, node: &'ast syn::File) {
            self.enter_items(&node.items.iter().collect::<Vec<_>>());
            visit::visit_file(self, node);
        }

        fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
            let Some((_, items)) = &node.content else {
                return;
            };
            let parent = self.scope.clone();
            self.scope = Scope {
                bindings: HashMap::new(),
                parent_module: Some(Box::new(parent.clone())),
                loopback_struct_fields: parent.loopback_struct_fields.clone(),
                current_impl_struct: None,
            };
            self.enter_items(&items.iter().collect::<Vec<_>>());
            visit::visit_item_mod(self, node);
            self.scope = parent;
        }

        fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
            let previous = self.scope.current_impl_struct.clone();
            self.scope.current_impl_struct = impl_target_struct_name(&node.self_ty);
            visit::visit_item_impl(self, node);
            self.scope.current_impl_struct = previous;
        }

        fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
            let scope = self.scope.clone();
            for argument in &node.sig.inputs {
                if let syn::FnArg::Typed(argument) = argument {
                    self.scope.shadow_pattern(&argument.pat);
                }
            }
            self.visit_block(&node.block);
            self.scope = scope;
        }

        fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
            let scope = self.scope.clone();
            for argument in &node.sig.inputs {
                if let syn::FnArg::Typed(argument) = argument {
                    self.scope.shadow_pattern(&argument.pat);
                }
            }
            self.visit_block(&node.block);
            self.scope = scope;
        }

        fn visit_block(&mut self, node: &'ast syn::Block) {
            let previous = self.scope.clone();
            let items: Vec<_> = node
                .stmts
                .iter()
                .filter_map(|statement| {
                    if let syn::Stmt::Item(item) = statement {
                        Some(item)
                    } else {
                        None
                    }
                })
                .collect();
            self.enter_items(&items);
            visit::visit_block(self, node);
            self.scope = previous;
        }

        fn visit_local(&mut self, node: &'ast syn::Local) {
            if let Some(initializer) = &node.init {
                self.scope
                    .invalidate_pattern_borrow(&node.pat, &initializer.expr);
            }
            let role = node
                .init
                .as_ref()
                .and_then(|initializer| test_policy::role(&initializer.expr, &self.scope));
            if let Some(initializer) = &node.init {
                self.visit_expr(&initializer.expr);
                if let Some((_, diverges)) = &initializer.diverge {
                    self.visit_expr(diverges);
                }
            }
            self.scope.shadow_pattern(&node.pat);
            if let Some(role) = role {
                self.scope.bind_role(&node.pat, role);
            }
        }

        fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
            let struct_name = node.path.segments.last().and_then(|segment| {
                let ident = segment.ident.to_string();
                if ident == "Self" {
                    self.scope.current_impl_struct.clone()
                } else {
                    Some(ident)
                }
            });
            if let Some(struct_name) = struct_name {
                if node.rest.is_some() {
                    self.structs_with_rest.insert(struct_name.clone());
                }
                for field in &node.fields {
                    if let syn::Member::Named(name) = &field.member {
                        let is_loopback = test_policy::loopback(&field.expr, &self.scope);
                        let key = (struct_name.clone(), name.to_string());
                        self.candidates
                            .entry(key)
                            .and_modify(|valid| *valid &= is_loopback)
                            .or_insert(is_loopback);
                    }
                }
            }
            visit::visit_expr_struct(self, node);
        }

        fn visit_expr_assign(&mut self, node: &'ast syn::ExprAssign) {
            visit::visit_expr_assign(self, node);
            self.invalidate_field_expr(&node.left);
            let role = test_policy::role(&node.right, &self.scope);
            self.scope.invalidate_role(&node.left);
            if let (syn::Expr::Path(path), Some(role)) = (node.left.as_ref(), role) {
                if path.path.segments.len() == 1 {
                    self.scope.bindings.insert(
                        path.path.segments[0].ident.to_string(),
                        Binding::Role(role, Rc::new(Cell::new(true))),
                    );
                }
            }
        }

        fn visit_expr_reference(&mut self, node: &'ast syn::ExprReference) {
            if node.mutability.is_some() {
                self.invalidate_field_expr(&node.expr);
                if test_policy::role(&node.expr, &self.scope) == Some(Role::Endpoint) {
                    self.scope.invalidate_role(&node.expr);
                }
            }
            visit::visit_expr_reference(self, node);
        }

        fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
            visit::visit_expr_method_call(self, node);
            if node.method == "set_ip" {
                self.invalidate_field_expr(&node.receiver);
                self.scope.invalidate_role(&node.receiver);
            }
        }
    }

    let mut collector = Collector {
        scope: Scope::default(),
        candidates: HashMap::new(),
        structs_with_rest: HashSet::new(),
        invalidated_global_fields: HashSet::new(),
        invalidated_struct_fields: HashSet::new(),
    };
    collector.visit_file(syntax);
    collector
        .candidates
        .into_iter()
        .filter(|((struct_name, field_name), valid)| {
            *valid
                && !collector.structs_with_rest.contains(struct_name)
                && !collector.invalidated_global_fields.contains(field_name)
                && !collector
                    .invalidated_struct_fields
                    .contains(&(struct_name.clone(), field_name.clone()))
        })
        .map(|(key, _)| key)
        .collect()
}

#[derive(Clone)]
enum Binding {
    Import(Vec<String>),
    Shadowed,
    SleepWrapper,
    // INVARIANT: Restoring a lexical scope must not restore invalidated address evidence.
    Role(Role, Rc<Cell<bool>>),
}

#[derive(Clone, Default)]
pub(super) struct Scope {
    bindings: HashMap<String, Binding>,
    parent_module: Option<Box<Scope>>,
    loopback_struct_fields: Rc<HashSet<(String, String)>>,
    current_impl_struct: Option<String>,
}

impl Scope {
    pub(super) fn is_loopback_self_field(&self, field: &str) -> bool {
        self.current_impl_struct
            .as_ref()
            .is_some_and(|struct_name| {
                self.loopback_struct_fields
                    .contains(&(struct_name.clone(), field.to_owned()))
            })
    }
    pub(super) fn import_use(&mut self, tree: &syn::UseTree) {
        self.import(tree, &mut Vec::new());
    }

    pub(super) fn resolve(&self, path: &syn::Path) -> Option<Vec<String>> {
        let parts: Vec<_> = path
            .segments
            .iter()
            .map(|part| part.ident.to_string())
            .collect();
        if path.leading_colon.is_some() {
            return Some(parts);
        }
        self.resolve_parts(&parts, &mut HashSet::new())
    }

    fn resolve_parts(&self, parts: &[String], seen: &mut HashSet<String>) -> Option<Vec<String>> {
        let (first, rest) = parts.split_first()?;
        if first == "self" {
            return self.resolve_parts(rest, seen);
        }
        if first == "super" {
            return self
                .parent_module
                .as_ref()?
                .resolve_parts(rest, &mut HashSet::new());
        }
        match self.bindings.get(first) {
            Some(Binding::Shadowed | Binding::Role(..)) => None,
            Some(Binding::SleepWrapper) if rest.is_empty() => Some(vec!["#sleep".to_owned()]),
            Some(Binding::SleepWrapper) => None,
            Some(Binding::Import(target)) => {
                if !seen.insert(first.clone()) {
                    return None;
                }
                let mut resolved = self.resolve_parts(target, seen)?;
                resolved.extend_from_slice(rest);
                Some(resolved)
            }
            None => Some(parts.to_vec()),
        }
    }

    fn import(&mut self, tree: &syn::UseTree, prefix: &mut Vec<String>) {
        match tree {
            syn::UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.import(&path.tree, prefix);
                prefix.pop();
            }
            syn::UseTree::Name(name) => {
                let mut target = prefix.clone();
                let binding = if name.ident == "self" {
                    let Some(last) = target.last() else { return };
                    last.clone()
                } else {
                    target.push(name.ident.to_string());
                    name.ident.to_string()
                };
                self.bindings.insert(binding, Binding::Import(target));
            }
            syn::UseTree::Rename(name) => {
                let mut target = prefix.clone();
                if name.ident != "self" {
                    target.push(name.ident.to_string());
                }
                self.bindings
                    .insert(name.rename.to_string(), Binding::Import(target));
            }
            syn::UseTree::Group(group) => {
                for item in &group.items {
                    self.import(item, prefix);
                }
            }
            syn::UseTree::Glob(_) if prefix == &["super"] => {
                if let Some(parent) = &self.parent_module {
                    for name in parent.bindings.keys() {
                        let binding = match parent
                            .resolve_parts(std::slice::from_ref(name), &mut HashSet::new())
                        {
                            Some(target) if target == ["#sleep"] => Binding::SleepWrapper,
                            Some(target) => Binding::Import(target),
                            None => Binding::Shadowed,
                        };
                        self.bindings.entry(name.clone()).or_insert(binding);
                    }
                }
            }
            syn::UseTree::Glob(_) => {}
        }
    }

    fn shadow_pattern(&mut self, pattern: &syn::Pat) {
        struct Names<'a>(&'a mut HashMap<String, Binding>);
        impl<'ast> Visit<'ast> for Names<'_> {
            fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
                self.0.insert(node.ident.to_string(), Binding::Shadowed);
                visit::visit_pat_ident(self, node);
            }
        }
        Names(&mut self.bindings).visit_pat(pattern);
    }

    pub(super) fn role(&self, path: &syn::Path) -> Option<Role> {
        if path.leading_colon.is_some() || path.segments.len() != 1 {
            return None;
        }
        match self.bindings.get(&path.segments[0].ident.to_string()) {
            Some(Binding::Role(role, valid)) if valid.get() => Some(*role),
            _ => None,
        }
    }

    fn bind_role(&mut self, pattern: &syn::Pat, role: Role) {
        struct Names<'a>(&'a mut HashMap<String, Binding>, Role);
        impl<'ast> Visit<'ast> for Names<'_> {
            fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
                self.0.insert(
                    node.ident.to_string(),
                    Binding::Role(self.1, Rc::new(Cell::new(true))),
                );
                visit::visit_pat_ident(self, node);
            }
        }
        Names(&mut self.bindings, role).visit_pat(pattern);
    }

    fn invalidate_pattern_borrow(&mut self, pattern: &syn::Pat, expression: &syn::Expr) {
        if test_policy::role(expression, self) != Some(Role::Endpoint) {
            return;
        }
        struct MutableBorrow(bool);
        impl<'ast> Visit<'ast> for MutableBorrow {
            fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
                self.0 |= node.by_ref.is_some() && node.mutability.is_some();
                visit::visit_pat_ident(self, node);
            }
        }
        let mut borrowed = MutableBorrow(false);
        borrowed.visit_pat(pattern);
        if borrowed.0 {
            self.invalidate_role(expression);
        }
    }

    fn invalidate_role(&mut self, expression: &syn::Expr) {
        if let syn::Expr::Paren(expression) = expression {
            self.invalidate_role(&expression.expr);
            return;
        }
        if let syn::Expr::Path(path) = expression {
            if path.path.leading_colon.is_none() && path.path.segments.len() == 1 {
                if let Some(Binding::Role(_, valid)) =
                    self.bindings.get(&path.path.segments[0].ident.to_string())
                {
                    valid.set(false);
                }
                self.bindings
                    .insert(path.path.segments[0].ident.to_string(), Binding::Shadowed);
            }
        }
    }
}

struct LoopState {
    span: proc_macro2::Span,
    recorder: bool,
    body_recorder: bool,
    paced: bool,
    paced_by_sleep: bool,
    stop_flag_header: bool,
    body_work: bool,
    in_while_cond: bool,
    retry: bool,
}

struct SleepVisitor<'a> {
    path: &'a Path,
    in_test: bool,
    scope: Scope,
    symbols: Vec<String>,
    waiting: bool,
    summarizing: bool,
    all_rules: bool,
    loops: Vec<LoopState>,
    diagnostics: Vec<Diagnostic>,
}

impl SleepVisitor<'_> {
    fn visit_callable(
        &mut self,
        attributes: &[syn::Attribute],
        signature: &syn::Signature,
        body: Option<&syn::Block>,
        method: bool,
    ) {
        let previous = self.in_test;
        let scope = self.scope.clone();
        let waiting = self.waiting;
        let loops = std::mem::take(&mut self.loops);
        self.in_test |= test_attributes(attributes);
        self.waiting = false;
        for attribute in attributes {
            self.visit_attribute(attribute);
        }
        self.symbols.push(if method {
            format!("<method {}>", signature.ident)
        } else {
            signature.ident.to_string()
        });
        for argument in &signature.inputs {
            if let syn::FnArg::Typed(argument) = argument {
                self.scope.shadow_pattern(&argument.pat);
            }
        }
        if let Some(body) = body {
            if self.all_rules && self.in_test && !self.summarizing {
                self.diagnostics
                    .extend(test_policy::colliding_temp_dirs(body, &self.scope));
            }
            self.visit_block(body);
        }
        self.symbols.pop();
        self.scope = scope;
        self.waiting = waiting;
        self.loops = loops;
        self.in_test = previous;
    }

    fn enter_loop(&mut self, span: proc_macro2::Span) {
        self.loops.push(LoopState {
            span,
            recorder: false,
            body_recorder: false,
            paced: false,
            paced_by_sleep: false,
            stop_flag_header: false,
            body_work: false,
            in_while_cond: false,
            retry: false,
        });
    }

    fn leave_loop(&mut self) {
        let Some(state) = self.loops.pop() else {
            return;
        };
        if !self.all_rules || !self.in_test || self.summarizing {
            return;
        }
        // WHY: A `while !stop_flag.load(...) { do_work(); yield_now(); }` loop is a concurrent stress worker exercising a subject until cancelled, not a busy-poll waiting on recorder state; pure spin-waits and sleep loops stay flagged.
        let is_stop_flag_stress_loop = state.stop_flag_header
            && !state.body_recorder
            && !state.paced_by_sleep
            && state.body_work;
        if state.recorder && state.paced && !is_stop_flag_stress_loop {
            self.diagnostics.push(diagnostic("no-recorder-busy-poll", "await a producer-owned completion signal instead of polling test-owned recorder state", state.span));
        }
        if state.retry {
            self.diagnostics.push(diagnostic(
                "no-flake-masking",
                "fix the test instead of repeating an assertion body until it succeeds",
                state.span,
            ));
        }
    }

    fn enter_items(&mut self, items: &[&syn::Item]) {
        for item in items {
            let name = match item {
                syn::Item::Fn(item) => Some(&item.sig.ident),
                syn::Item::Mod(item) => Some(&item.ident),
                syn::Item::Struct(item) => Some(&item.ident),
                syn::Item::Enum(item) => Some(&item.ident),
                syn::Item::Const(item) => Some(&item.ident),
                syn::Item::Static(item) => Some(&item.ident),
                _ => None,
            };
            if let Some(name) = name {
                self.scope
                    .bindings
                    .insert(name.to_string(), Binding::Shadowed);
            }
        }
        for item in items {
            if let syn::Item::Use(item) = item {
                self.scope.import(&item.tree, &mut Vec::new());
            }
        }
        if self.in_test || self.summarizing {
            return;
        }
        loop {
            let mut changed = false;
            for item in items {
                let syn::Item::Fn(function) = item else {
                    continue;
                };
                if matches!(
                    self.scope.bindings.get(&function.sig.ident.to_string()),
                    Some(Binding::SleepWrapper)
                ) {
                    continue;
                }
                let mut probe = SleepVisitor {
                    path: self.path,
                    in_test: true,
                    scope: self.scope.clone(),
                    symbols: self.symbols.clone(),
                    waiting: false,
                    summarizing: true,
                    all_rules: false,
                    loops: Vec::new(),
                    diagnostics: Vec::new(),
                };
                probe.visit_item_fn(function);
                if !probe.diagnostics.is_empty() {
                    self.scope
                        .bindings
                        .insert(function.sig.ident.to_string(), Binding::SleepWrapper);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn reviewed_wait_boundary(&self) -> bool {
        let symbol = self.symbols.join("::");
        [
            (
                "src/guard",
                "hook_protocol.rs",
                "tests::timeout_kills_hook_descendants",
            ),
            ("windows/tests", "native_row_layout.rs", "until"),
            ("windows/tests", "native_row_layout.rs", "launch_capture"),
            ("windows/tests", "native_usability_shell.rs", "wait_for"),
            (
                "windows/tests",
                "native_diff_renderer.rs",
                "capture_renderer_matrix_from_receipt_owned_executable",
            ),
            (
                "windows/tests",
                "native_visual_shell.rs",
                "native_shell_command_dispatch_obeys_loading_and_restores_source_actions",
            ),
            (
                "windows/tests",
                "native_visual_shell.rs",
                "native_shell_refresh_and_source_controls_keep_filtered_identity",
            ),
        ]
        .iter()
        .any(|(directory, file, name)| {
            let suffix: std::path::PathBuf =
                directory.split('/').chain(std::iter::once(*file)).collect();
            self.path.ends_with(suffix) && symbol == *name
        })
    }

    fn deadline_guard(&self, condition: Option<&syn::Expr>, body: &syn::Block) -> bool {
        struct Guard<'a> {
            scope: &'a Scope,
            found: bool,
        }
        impl<'ast> Visit<'ast> for Guard<'_> {
            fn visit_expr_binary(&mut self, node: &'ast syn::ExprBinary) {
                if matches!(
                    node.op,
                    syn::BinOp::Lt(_) | syn::BinOp::Le(_) | syn::BinOp::Gt(_) | syn::BinOp::Ge(_)
                ) {
                    for side in [&node.left, &node.right] {
                        if let syn::Expr::Call(call) = side.as_ref() {
                            if let syn::Expr::Path(path) = call.func.as_ref() {
                                self.found |= self.scope.resolve(&path.path).is_some_and(|parts| {
                                    parts == ["std", "time", "Instant", "now"]
                                });
                            }
                        }
                    }
                }
                visit::visit_expr_binary(self, node);
            }

            fn visit_macro(&mut self, node: &'ast syn::Macro) {
                if node.path.is_ident("assert") {
                    let parser =
                        syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
                    if let Ok(arguments) = parser.parse2(node.tokens.clone()) {
                        if let Some(condition) = arguments.first() {
                            self.visit_expr(condition);
                        }
                    }
                }
            }

            fn visit_expr_closure(&mut self, _node: &'ast syn::ExprClosure) {}
            fn visit_item_fn(&mut self, _node: &'ast syn::ItemFn) {}
        }
        let mut guard = Guard {
            scope: &self.scope,
            found: false,
        };
        if let Some(condition) = condition {
            guard.visit_expr(condition);
        }
        guard.visit_block(body);
        guard.found
    }
}

impl<'ast> Visit<'ast> for SleepVisitor<'_> {
    fn visit_file(&mut self, node: &'ast syn::File) {
        self.in_test |= test_attributes(&node.attrs);
        self.enter_items(&node.items.iter().collect::<Vec<_>>());
        visit::visit_file(self, node);
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        let Some((_, items)) = &node.content else {
            return;
        };
        let parent = self.scope.clone();
        let previous = self.in_test;
        self.in_test |= test_attributes(&node.attrs);
        self.scope = Scope {
            bindings: HashMap::new(),
            parent_module: Some(Box::new(parent.clone())),
            loopback_struct_fields: parent.loopback_struct_fields.clone(),
            current_impl_struct: None,
        };
        self.symbols.push(node.ident.to_string());
        self.enter_items(&items.iter().collect::<Vec<_>>());
        visit::visit_item_mod(self, node);
        self.symbols.pop();
        self.scope = parent;
        self.in_test = previous;
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.visit_callable(&node.attrs, &node.sig, Some(&node.block), false);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.visit_callable(&node.attrs, &node.sig, Some(&node.block), true);
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        self.visit_callable(&node.attrs, &node.sig, node.default.as_ref(), true);
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        let previous = self.in_test;
        let previous_impl = self.scope.current_impl_struct.clone();
        self.in_test |= test_attributes(&node.attrs);
        self.scope.current_impl_struct = impl_target_struct_name(&node.self_ty);
        visit::visit_item_impl(self, node);
        self.scope.current_impl_struct = previous_impl;
        self.in_test = previous;
    }

    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        let previous = self.in_test;
        self.in_test |= test_attributes(&node.attrs);
        visit::visit_item_trait(self, node);
        self.in_test = previous;
    }

    fn visit_block(&mut self, node: &'ast syn::Block) {
        let previous = self.scope.clone();
        let items: Vec<_> = node
            .stmts
            .iter()
            .filter_map(|statement| {
                if let syn::Stmt::Item(item) = statement {
                    Some(item)
                } else {
                    None
                }
            })
            .collect();
        self.enter_items(&items);
        visit::visit_block(self, node);
        self.scope = previous;
    }

    fn visit_local(&mut self, node: &'ast syn::Local) {
        if self.all_rules {
            if let Some(initializer) = &node.init {
                self.scope
                    .invalidate_pattern_borrow(&node.pat, &initializer.expr);
            }
        }
        let role = if self.all_rules {
            node.init
                .as_ref()
                .and_then(|initializer| test_policy::role(&initializer.expr, &self.scope))
        } else {
            None
        };
        if let Some(initializer) = &node.init {
            self.visit_expr(&initializer.expr);
            if let Some((_, diverges)) = &initializer.diverge {
                self.visit_expr(diverges);
            }
        }
        self.scope.shadow_pattern(&node.pat);
        if let Some(role) = role {
            self.scope.bind_role(&node.pat, role);
        }
    }

    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        let scope = self.scope.clone();
        let waiting = self.waiting;
        let loops = std::mem::take(&mut self.loops);
        self.waiting = false;
        for input in &node.inputs {
            self.scope.shadow_pattern(input);
        }
        self.visit_expr(&node.body);
        self.scope = scope;
        self.waiting = waiting;
        self.loops = loops;
    }

    fn visit_expr_while(&mut self, node: &'ast syn::ExprWhile) {
        self.enter_loop(node.span());
        if let Some(state) = self.loops.last_mut() {
            state.stop_flag_header =
                self.all_rules && test_policy::is_negated_atomic_load(&node.cond, &self.scope);
            state.in_while_cond = true;
        }
        let previous = self.waiting;
        let scope = self.scope.clone();
        self.waiting =
            self.reviewed_wait_boundary() && self.deadline_guard(Some(&node.cond), &node.body);
        self.visit_expr(&node.cond);
        if let Some(state) = self.loops.last_mut() {
            state.in_while_cond = false;
        }
        self.visit_block(&node.body);
        self.scope = scope;
        self.waiting = previous;
        self.leave_loop();
    }

    fn visit_expr_let(&mut self, node: &'ast syn::ExprLet) {
        self.visit_expr(&node.expr);
        if self.all_rules {
            self.scope.invalidate_pattern_borrow(&node.pat, &node.expr);
        }
        self.scope.shadow_pattern(&node.pat);
    }

    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        if self.all_rules {
            for arm in &node.arms {
                self.scope.invalidate_pattern_borrow(&arm.pat, &node.expr);
            }
        }
        visit::visit_expr_match(self, node);
    }

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        if self.all_rules
            && self.in_test
            && !self.summarizing
            && test_policy::assertion_retry(node, &self.scope)
        {
            if let Some(state) = self.loops.last_mut() {
                state.retry = true;
            }
        }
        let scope = self.scope.clone();
        self.visit_expr(&node.cond);
        self.visit_block(&node.then_branch);
        self.scope = scope.clone();
        if let Some((_, branch)) = &node.else_branch {
            self.visit_expr(branch);
        }
        self.scope = scope;
    }

    fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
        self.enter_loop(node.span());
        let scope = self.scope.clone();
        self.visit_expr(&node.expr);
        if self.all_rules {
            self.scope.invalidate_pattern_borrow(&node.pat, &node.expr);
        }
        self.scope.shadow_pattern(&node.pat);
        self.visit_block(&node.body);
        self.scope = scope;
        self.leave_loop();
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        let scope = self.scope.clone();
        self.scope.shadow_pattern(&node.pat);
        visit::visit_arm(self, node);
        self.scope = scope;
    }

    fn visit_expr_loop(&mut self, node: &'ast syn::ExprLoop) {
        self.enter_loop(node.span());
        let previous = self.waiting;
        self.waiting = self.reviewed_wait_boundary() && self.deadline_guard(None, &node.body);
        visit::visit_expr_loop(self, node);
        self.waiting = previous;
        self.leave_loop();
    }

    fn visit_attribute(&mut self, node: &'ast syn::Attribute) {
        if self.all_rules && !self.summarizing {
            if let Some(finding) = test_policy::attribute(node, &self.scope, self.in_test) {
                self.diagnostics.push(finding);
            }
        }
        visit::visit_attribute(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if self.all_rules && self.in_test && !self.summarizing {
            if let Some(finding) = test_policy::macro_call(node, &self.scope) {
                self.diagnostics.push(finding);
            }
        }
        visit::visit_macro(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if self.all_rules && self.in_test && !self.summarizing {
            if let Some(finding) = test_policy::method_call(node, &self.scope) {
                self.diagnostics.push(finding);
            }
        }
        if self.all_rules && self.in_test && !self.summarizing {
            if test_policy::polls(node, &self.scope) {
                if let Some(state) = self.loops.last_mut() {
                    state.recorder = true;
                    if !state.in_while_cond {
                        state.body_recorder = true;
                    }
                }
            } else if let Some(state) = self.loops.last_mut() {
                if !state.in_while_cond {
                    state.body_work = true;
                }
            }
        }
        visit::visit_expr_method_call(self, node);
        if self.all_rules && node.method == "set_ip" {
            self.scope.invalidate_role(&node.receiver);
        }
    }

    fn visit_expr_assign(&mut self, node: &'ast syn::ExprAssign) {
        visit::visit_expr_assign(self, node);
        if self.all_rules {
            let role = test_policy::role(&node.right, &self.scope);
            self.scope.invalidate_role(&node.left);
            if let (syn::Expr::Path(path), Some(role)) = (node.left.as_ref(), role) {
                if path.path.segments.len() == 1 {
                    self.scope.bindings.insert(
                        path.path.segments[0].ident.to_string(),
                        Binding::Role(role, Rc::new(Cell::new(true))),
                    );
                }
            }
        }
    }

    fn visit_expr_reference(&mut self, node: &'ast syn::ExprReference) {
        if self.all_rules
            && node.mutability.is_some()
            && test_policy::role(&node.expr, &self.scope) == Some(Role::Endpoint)
        {
            self.scope.invalidate_role(&node.expr);
        }
        visit::visit_expr_reference(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if self.all_rules && self.in_test && !self.summarizing {
            if let Some(finding) = test_policy::call(node, &self.scope) {
                self.diagnostics.push(finding);
            }
            if test_policy::sleep_or_yield(node, &self.scope) {
                if let Some(state) = self.loops.last_mut() {
                    state.paced = true;
                    if test_policy::is_sleep(node, &self.scope) {
                        state.paced_by_sleep = true;
                    }
                }
            } else if !test_policy::is_instant_now(node, &self.scope) {
                if let Some(state) = self.loops.last_mut() {
                    if !state.in_while_cond {
                        state.body_work = true;
                    }
                }
            }
        }
        if self.in_test && !self.waiting {
            if let syn::Expr::Path(path) = node.func.as_ref() {
                if self.scope.resolve(&path.path).is_some_and(|parts| {
                    matches!(
                        parts
                            .iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .as_slice(),
                        ["std", "thread", "sleep" | "sleep_until"]
                            | ["tokio", "time", "sleep" | "sleep_until"]
                            | ["async_std", "task", "sleep"]
                            | ["#sleep"]
                    )
                }) {
                    self.diagnostics.push(diagnostic(
                        "no-direct-test-sleep",
                        "wait for an operation or completion signal instead of a real-time test sleep",
                        node.span(),
                    ));
                }
            }
        }
        visit::visit_expr_call(self, node);
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum CollectMode {
    Tests,
    Policy,
    Ci,
}

pub(super) fn collect_findings(paths: &[String]) -> Result<Vec<super::Finding>, String> {
    collect_findings_with_mode(paths, CollectMode::Tests)
}

pub(super) fn collect_policy_findings(paths: &[String]) -> Result<Vec<super::Finding>, String> {
    collect_findings_with_mode(paths, CollectMode::Policy)
}

pub(super) fn collect_ci_findings(paths: &[String]) -> Result<Vec<super::Finding>, String> {
    collect_findings_with_mode(paths, CollectMode::Ci)
}

struct ModuleGraphNode {
    canonical: PathBuf,
    is_test: bool,
    own_platform: crate::platform_guard::PlatformContext,
    own_cfg: crate::platform_guard::CfgMatrix,
    edges: Vec<(
        PathBuf,
        bool,
        crate::platform_guard::PlatformContext,
        crate::platform_guard::CfgMatrix,
    )>,
}

struct ParsedSourceFile {
    source_index: usize,
    path: PathBuf,
    canonical: PathBuf,
    syntax: syn::File,
    text: String,
}

fn compute_test_files(graph: &[ModuleGraphNode]) -> HashSet<PathBuf> {
    let mut test_files: HashSet<PathBuf> = graph
        .iter()
        .filter(|node| node.is_test)
        .map(|node| node.canonical.clone())
        .collect();
    for node in graph {
        for (child, unconditional_test, _, _) in &node.edges {
            if *unconditional_test {
                test_files.insert(child.clone());
            }
        }
    }
    loop {
        let before = test_files.len();
        for node in graph {
            if test_files.contains(&node.canonical) {
                for (child, _, _, _) in &node.edges {
                    test_files.insert(child.clone());
                }
            }
        }
        if test_files.len() == before {
            break;
        }
    }
    test_files
}

fn compute_platform_contexts(
    graph: &[ModuleGraphNode],
) -> HashMap<PathBuf, crate::platform_guard::PlatformContext> {
    let nodes: Vec<crate::platform_guard::PlatformGraphNode> = graph
        .iter()
        .map(|node| crate::platform_guard::PlatformGraphNode {
            canonical: node.canonical.clone(),
            own_platform: node.own_platform,
            edges: node
                .edges
                .iter()
                .map(|(child, _, platform, _)| (child.clone(), *platform))
                .collect(),
        })
        .collect();
    crate::platform_guard::compute_inherited_platforms(&nodes)
}

fn compute_cfg_matrices(
    graph: &[ModuleGraphNode],
) -> HashMap<PathBuf, crate::platform_guard::CfgMatrix> {
    let nodes: Vec<crate::platform_guard::CfgGraphNode> = graph
        .iter()
        .map(|node| crate::platform_guard::CfgGraphNode {
            canonical: node.canonical.clone(),
            own_cfg: node.own_cfg,
            edges: node
                .edges
                .iter()
                .map(|(child, _, _, cfg)| (child.clone(), *cfg))
                .collect(),
        })
        .collect();
    crate::platform_guard::compute_inherited_cfg_matrices(&nodes)
}

fn collect_external_module_edges_for_file(
    path: &Path,
    syntax: &syn::File,
) -> Vec<(
    PathBuf,
    bool,
    crate::platform_guard::PlatformContext,
    crate::platform_guard::CfgMatrix,
)> {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let root_file = matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some("lib.rs" | "main.rs" | "mod.rs")
    ) || parent.file_name().is_some_and(|name| name == "tests");
    let directory = if root_file {
        parent.to_path_buf()
    } else {
        parent.join(path.file_stem().unwrap_or_default())
    };
    let mut edges = Vec::new();
    collect_external_module_edges(
        &syntax.items,
        false,
        crate::platform_guard::PlatformContext::default(),
        crate::platform_guard::CfgMatrix::ALL,
        &directory,
        parent,
        &mut edges,
    );
    edges
}

fn collect_findings_with_mode(
    paths: &[String],
    mode: CollectMode,
) -> Result<Vec<super::Finding>, String> {
    let all_rules = mode == CollectMode::Policy;
    let mut sources = Vec::new();
    for path in paths {
        collect_sources(Path::new(path), &mut sources, all_rules)?;
    }
    sources.sort();
    sources.dedup();
    if sources.is_empty() {
        return Err("no Rust source files found".to_owned());
    }

    let workers = super::lint_worker_count(sources.len());
    let work_order = super::work_order_largest_first(&sources);
    let next_job = AtomicUsize::new(0);
    let graph = Mutex::new(Vec::<ModuleGraphNode>::with_capacity(sources.len()));
    let per_file = Mutex::new(Vec::<(usize, Vec<super::Finding>)>::new());
    let platform_usage = Mutex::new(
        Vec::<crate::platform_guard::PlatformUsageSummary>::with_capacity(sources.len()),
    );
    let errors = Mutex::new(Vec::<(usize, String)>::new());
    let resolved_test_files = OnceLock::<HashSet<PathBuf>>::new();
    let resolved_platforms =
        OnceLock::<HashMap<PathBuf, crate::platform_guard::PlatformContext>>::new();
    let resolved_cfgs = OnceLock::<HashMap<PathBuf, crate::platform_guard::CfgMatrix>>::new();
    let barrier = Barrier::new(workers);

    // WHY: Keep syn::File (!Send because of proc_macro2::Span) thread-local across both phases so phase 1 parses and records sendable edges, the barrier leader computes inherited test membership, and phase 2 lints parsed ASTs.
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let mut local_parsed = Vec::<ParsedSourceFile>::new();
                loop {
                    let job = next_job.fetch_add(1, Ordering::Relaxed);
                    let Some(&source_index) = work_order.get(job) else {
                        break;
                    };
                    let path = &sources[source_index];
                    let text = match std::fs::read_to_string(path) {
                        Ok(text) => text,
                        Err(error) => {
                            errors
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .push((
                                    source_index,
                                    format!("{}: read error: {error}", path.display()),
                                ));
                            continue;
                        }
                    };
                    if all_rules && path.file_name().is_some_and(|name| name == "nextest.toml") {
                        let normalized = super::normalized_path(path);
                        match test_policy::config(&text) {
                            Ok(diagnostics) => {
                                if !diagnostics.is_empty() {
                                    let file_findings = diagnostics
                                        .into_iter()
                                        .map(|diagnostic| super::Finding {
                                            path: normalized.clone(),
                                            diagnostic,
                                        })
                                        .collect();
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
                                    .push((source_index, format!("{}: {error}", path.display())));
                            }
                        }
                        continue;
                    }
                    let syntax = match syn::parse_file(&text) {
                        Ok(syntax) => syntax,
                        Err(error) => {
                            errors
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .push((
                                    source_index,
                                    format!("{}: parse error: {error}", path.display()),
                                ));
                            continue;
                        }
                    };
                    let canonical = match std::fs::canonicalize(path) {
                        Ok(canonical) => canonical,
                        Err(error) => {
                            errors
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .push((source_index, format!("{}: {error}", path.display())));
                            continue;
                        }
                    };
                    let in_tests_dir = path.components().any(|part| part.as_os_str() == "tests");
                    let is_test = in_tests_dir || test_attributes(&syntax.attrs);
                    let own_platform = crate::platform_guard::platform_from_attrs(&syntax.attrs);
                    let own_cfg = if in_tests_dir {
                        crate::platform_guard::CfgMatrix::TEST_ONLY
                            .and(crate::platform_guard::cfg_matrix_from_attrs(&syntax.attrs))
                    } else {
                        crate::platform_guard::cfg_matrix_from_attrs(&syntax.attrs)
                    };
                    let edges = collect_external_module_edges_for_file(path, &syntax);
                    graph
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(ModuleGraphNode {
                            canonical: canonical.clone(),
                            is_test,
                            own_platform,
                            own_cfg,
                            edges,
                        });
                    local_parsed.push(ParsedSourceFile {
                        source_index,
                        path: path.clone(),
                        canonical,
                        syntax,
                        text,
                    });
                }

                // INVARIANT: Every worker must reach both barriers so parse/read errors never deadlock.
                if barrier.wait().is_leader() {
                    let has_errors = !errors
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .is_empty();
                    if !has_errors {
                        let nodes = graph
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        let _ = resolved_test_files.set(compute_test_files(&nodes));
                        let _ = resolved_platforms.set(compute_platform_contexts(&nodes));
                        let _ = resolved_cfgs.set(compute_cfg_matrices(&nodes));
                    }
                }
                barrier.wait();

                let Some(test_files) = resolved_test_files.get() else {
                    return;
                };
                let platform_contexts = resolved_platforms.get();
                let cfg_matrices = resolved_cfgs.get();
                for parsed in local_parsed {
                    let normalized = super::normalized_path(&parsed.path);
                    let inherited_test = test_files.contains(&parsed.canonical);
                    let mut diagnostics =
                        lint_with_rules(&parsed.path, &parsed.syntax, inherited_test, all_rules);
                    if mode == CollectMode::Ci {
                        diagnostics
                            .extend(crate::golden_guards::lint(&parsed.path, &parsed.syntax));
                        diagnostics.extend(super::filter_ci_lint_diagnostics(
                            &normalized,
                            super::lint_syntax_at_path_with_test_context(
                                &parsed.path,
                                &parsed.syntax,
                                inherited_test,
                            ),
                        ));
                    } else if all_rules {
                        diagnostics
                            .extend(crate::golden_guards::lint(&parsed.path, &parsed.syntax));
                        diagnostics.extend(crate::rust_style::lint(
                            &parsed.path,
                            &parsed.text,
                            &parsed.syntax,
                            inherited_test,
                        ));
                        let inherited_platform = platform_contexts
                            .and_then(|contexts| contexts.get(&parsed.canonical).copied())
                            .unwrap_or_default();
                        diagnostics.extend(crate::platform_guard::lint(
                            &normalized,
                            &parsed.syntax,
                            inherited_platform,
                        ));
                        let inherited_cfg = cfg_matrices
                            .and_then(|matrices| matrices.get(&parsed.canonical).copied())
                            .unwrap_or(crate::platform_guard::CfgMatrix::ALL);
                        let summary = crate::platform_guard::collect_usage_summary(
                            parsed.canonical.clone(),
                            normalized.clone(),
                            &parsed.syntax,
                            inherited_cfg,
                        );
                        platform_usage
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .push(summary);
                    }
                    if !diagnostics.is_empty() {
                        let file_findings = diagnostics
                            .into_iter()
                            .map(|diagnostic| super::Finding {
                                path: normalized.clone(),
                                diagnostic,
                            })
                            .collect();
                        per_file
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .push((parsed.source_index, file_findings));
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
    if all_rules {
        let graph_nodes = graph
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cfg_nodes: Vec<crate::platform_guard::CfgGraphNode> = graph_nodes
            .into_iter()
            .map(|node| crate::platform_guard::CfgGraphNode {
                canonical: node.canonical,
                own_cfg: node.own_cfg,
                edges: node
                    .edges
                    .into_iter()
                    .map(|(child, _, _, cfg)| (child, cfg))
                    .collect(),
            })
            .collect();
        let summaries = platform_usage
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        findings.extend(crate::platform_guard::lint_cross_platform_dead_code(
            &cfg_nodes, &summaries,
        ));
    }
    if all_rules {
        findings.sort_by(|left, right| {
            (
                &left.path,
                left.diagnostic.line,
                left.diagnostic.column,
                left.diagnostic.rule,
            )
                .cmp(&(
                    &right.path,
                    right.diagnostic.line,
                    right.diagnostic.column,
                    right.diagnostic.rule,
                ))
        });
    }
    Ok(findings)
}

fn collect_sources(
    path: &Path,
    sources: &mut Vec<std::path::PathBuf>,
    configs: bool,
) -> Result<(), String> {
    if path.is_file() {
        if path.extension().is_some_and(|extension| extension == "rs")
            || (configs && path.file_name().is_some_and(|name| name == "nextest.toml"))
        {
            sources.push(path.to_path_buf());
        }
        return Ok(());
    }
    if !path.is_dir() {
        return Err(format!("{}: path does not exist", path.display()));
    }
    for entry in std::fs::read_dir(path).map_err(|error| format!("{}: {error}", path.display()))? {
        let entry = entry.map_err(|error| format!("{}: {error}", path.display()))?;
        if entry
            .file_type()
            .map_err(|error| format!("{}: {error}", entry.path().display()))?
            .is_dir()
            && matches!(
                entry.file_name().to_str(),
                Some("fixtures" | "vendor" | "target" | ".git" | ".sd")
            )
        {
            continue;
        }
        collect_sources(&entry.path(), sources, configs)?;
    }
    Ok(())
}

fn collect_external_module_edges(
    items: &[syn::Item],
    in_test: bool,
    platform: crate::platform_guard::PlatformContext,
    cfg: crate::platform_guard::CfgMatrix,
    directory: &Path,
    attribute_directory: &Path,
    edges: &mut Vec<(
        PathBuf,
        bool,
        crate::platform_guard::PlatformContext,
        crate::platform_guard::CfgMatrix,
    )>,
) {
    for item in items {
        let syn::Item::Mod(module) = item else {
            continue;
        };
        let in_test = in_test || test_attributes(&module.attrs);
        let platform = platform.union(crate::platform_guard::platform_from_attrs(&module.attrs));
        let cfg = cfg.and(crate::platform_guard::cfg_matrix_from_attrs(&module.attrs));
        let nested = directory.join(module.ident.to_string());
        if let Some((_, items)) = &module.content {
            collect_external_module_edges(items, in_test, platform, cfg, &nested, &nested, edges);
        } else {
            let override_path = module.attrs.iter().find_map(|attribute| {
                if !attribute.path().is_ident("path") {
                    return None;
                }
                let syn::Meta::NameValue(value) = &attribute.meta else {
                    return None;
                };
                let syn::Expr::Lit(value) = &value.value else {
                    return None;
                };
                let syn::Lit::Str(value) = &value.lit else {
                    return None;
                };
                Some(attribute_directory.join(value.value()))
            });
            let candidates = override_path.map_or_else(
                || vec![nested.with_extension("rs"), nested.join("mod.rs")],
                |path| vec![path],
            );
            for candidate in candidates {
                let mut normalized = std::path::PathBuf::new();
                for part in candidate.components() {
                    match part {
                        std::path::Component::ParentDir => {
                            normalized.pop();
                        }
                        std::path::Component::CurDir => {}
                        part => normalized.push(part.as_os_str()),
                    }
                }
                if let Ok(canonical) = std::fs::canonicalize(normalized) {
                    edges.push((canonical, in_test, platform, cfg));
                }
            }
        }
    }
}

pub(super) fn test_attributes(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        let name: Vec<_> = attribute
            .path()
            .segments
            .iter()
            .map(|part| part.ident.to_string())
            .collect();
        matches!(
            name.iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice(),
            ["test"] | ["tokio" | "async_std", "test"]
        ) || (attribute.path().is_ident("cfg")
            && attribute
                .parse_args::<syn::Meta>()
                .is_ok_and(|meta| test_only_cfg(&meta)))
    })
}

pub(super) fn test_only_cfg(meta: &syn::Meta) -> bool {
    match meta {
        syn::Meta::Path(path) => path.is_ident("test"),
        syn::Meta::List(list) => {
            let Ok(items) = list.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return false;
            };
            if list.path.is_ident("all") {
                items.iter().any(test_only_cfg)
            } else if list.path.is_ident("any") {
                !items.is_empty() && items.iter().all(test_only_cfg)
            } else {
                false
            }
        }
        syn::Meta::NameValue(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::lint;
    use std::path::Path;

    fn rules(path: &str, source: &str) -> Vec<&'static str> {
        lint(
            Path::new(path),
            &syn::parse_file(source).expect("source parses"),
        )
        .into_iter()
        .map(|finding| finding.rule)
        .collect()
    }

    #[test]
    fn aliases_and_nested_callbacks_keep_module_scope() {
        let source = r#"
                use std::thread as worker;
                #[cfg(all(test, windows))]
                mod tests {
                    use super::worker;
                    fn helper() { let callback = || worker::sleep(1); callback(); }
                }
                mod other { fn helper() { worker::sleep(1); } }
            "#;
        assert_eq!(rules("src/example.rs", source), ["no-direct-test-sleep"]);
    }

    #[test]
    fn block_imports_and_function_and_value_shadowing_are_scoped() {
        let source = r#"
                use std::thread::sleep as pause;
                #[test]
                fn completes() {
                    { fn pause(_: ()) {} pause(()); }
                    { let pause = || (); pause(); }
                    { use other::pause; pause(); }
                    let callback = || { use std::thread::sleep as delay; delay(1); };
                    callback();
                    pause(1);
                }
            "#;
        assert_eq!(rules("src/example.rs", source), ["no-direct-test-sleep"; 2]);
    }

    #[test]
    fn local_wrappers_are_reported_only_when_used_by_tests() {
        let source = r#"
                use std::thread;
                fn delay() { thread::sleep(1); }
                fn indirectly() { delay(); }
                fn product_backoff() { indirectly(); }
                #[test]
                fn completes() { let callback = || indirectly(); callback(); }
            "#;
        assert_eq!(rules("src/example.rs", source), ["no-direct-test-sleep"]);
    }

    #[test]
    fn integration_helpers_and_inline_test_modules_are_test_code() {
        let source = "fn helper() { std::thread::sleep(1); }";
        let integration = rules("tests/integration.rs", source);
        let production = rules("src/locks.rs", source);
        let mixed_cfg = rules(
            "src/example.rs",
            "#[cfg(any(test, windows))] fn production() { std::thread::sleep(1); } \
                 #[cfg(not(test))] fn other() { std::thread::sleep(1); } \
                 #[cfg(test)] mod checks { fn helper() { std::thread::sleep(1); } }",
        );
        assert_eq!(
            [integration, production, mixed_cfg],
            [
                vec!["no-direct-test-sleep"],
                vec![],
                vec!["no-direct-test-sleep"]
            ]
        );
    }

    #[test]
    fn async_timers_are_recognized_without_a_file_wide_clock_exemption() {
        let source = r#"
                use tokio::time::{self as clock, sleep as pause};
                #[tokio::test]
                async fn completes() {
                    tokio::time::pause();
                    clock::sleep(1).await;
                    pause(1).await;
                    async_std::task::sleep(1).await;
                }
            "#;
        assert_eq!(rules("src/example.rs", source), ["no-direct-test-sleep"; 3]);
    }

    #[test]
    fn qualified_roots_and_parameters_obey_shadowing() {
        let source = r#"
                mod std { pub mod thread { pub fn sleep() {} } }
                #[test]
                fn completes() {
                    std::thread::sleep();
                    ::std::thread::sleep(1);
                }
                #[cfg(test)]
                mod checks {
                    use std::thread::sleep;
                    fn helper(sleep: impl Fn()) { sleep(); }
                    fn real_delay() { sleep(1); }
                }
            "#;
        let diagnostics = lint(
            Path::new("src/example.rs"),
            &syn::parse_file(source).unwrap(),
        );
        assert_eq!(
            diagnostics
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [6, 12]
        );
    }

    #[test]
    fn parent_globs_preserve_shadowed_roots() {
        let source = r#"
mod std { pub mod thread { pub fn sleep(_: ()) {} } }
#[cfg(test)]
mod checks {
    use super::*;
    #[test] fn run() {
        std::thread::sleep(());
        ::std::thread::sleep(1);
    }
}
"#;
        let diagnostics = lint(
            Path::new("src/example.rs"),
            &syn::parse_file(source).unwrap(),
        );
        assert_eq!(
            diagnostics
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [8]
        );
    }

    #[test]
    fn pattern_bindings_shadow_only_their_lexical_body() {
        let source = r#"
use std::thread::sleep;
#[test]
fn run() {
    for sleep in callbacks { sleep(); }
    if let Some(sleep) = callback { sleep(); }
    while let Some(sleep) = next() { sleep(); }
    match callback { Some(sleep) => sleep(), None => () }
    sleep(1);
}
"#;
        let diagnostics = lint(
            Path::new("src/example.rs"),
            &syn::parse_file(source).unwrap(),
        );
        assert_eq!(
            diagnostics
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [9]
        );
    }

    #[test]
    fn reviewed_wait_boundary_does_not_exempt_other_sleeps() {
        let source = r#"
                use std::time::Instant;
                fn until(probe: impl Fn() -> bool) {
                    loop {
                        if probe() { break; }
                        if Instant::now() >= deadline { break; }
                        std::thread::sleep(1);
                    }
                    std::thread::sleep(1);
                }
                fn bad() {
                    receiver.recv_timeout(budget);
                    std::thread::sleep(1);
                }
                fn launch_capture() {
                    loop {
                        if Instant::now() >= deadline { break; }
                        std::thread::sleep(1);
                    }
                }
            "#;
        assert_eq!(
            rules("windows/tests/native_row_layout.rs", source),
            ["no-direct-test-sleep"; 2]
        );
    }
}
