use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use proc_macro2::Span;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use crate::{diagnostic, Diagnostic};

const WINDOWS_ONLY_CRATES_OUTSIDE_WINDOWS: &[&str] = &[
    "soda_windows",
    "soda_native_test_support",
    "self_replace",
    "windows_spawn",
];

const WINDOWS_ONLY_CRATES_EVERYWHERE: &[&str] = &["windows_sys"];

const UNIX_ONLY_CRATES: &[&str] = &["rustix", "signal_hook"];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PlatformContext {
    pub(crate) windows: bool,
    pub(crate) unix: bool,
}

impl PlatformContext {
    pub(crate) fn union(self, other: Self) -> Self {
        Self {
            windows: self.windows || other.windows,
            unix: self.unix || other.unix,
        }
    }
}

pub(crate) fn platform_from_attrs(attrs: &[syn::Attribute]) -> PlatformContext {
    let mut ctx = PlatformContext::default();
    for attr in attrs {
        if !attr.path().is_ident("cfg") {
            continue;
        }
        let Ok(meta) = attr.parse_args::<syn::Meta>() else {
            continue;
        };
        if cfg_implies_windows(&meta) {
            ctx.windows = true;
        }
        if cfg_implies_unix(&meta) {
            ctx.unix = true;
        }
    }
    ctx
}

fn cfg_implies_windows(meta: &syn::Meta) -> bool {
    match meta {
        syn::Meta::Path(path) => path.is_ident("windows"),
        syn::Meta::NameValue(nv) => {
            (nv.path.is_ident("target_os") || nv.path.is_ident("target_family"))
                && meta_str_value(&nv.value).is_some_and(|value| value == "windows")
        }
        syn::Meta::List(list) => {
            let Ok(items) = list.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return false;
            };
            if list.path.is_ident("all") {
                items.iter().any(cfg_implies_windows)
            } else if list.path.is_ident("any") {
                !items.is_empty() && items.iter().all(cfg_implies_windows)
            } else {
                false
            }
        }
    }
}

fn cfg_implies_unix(meta: &syn::Meta) -> bool {
    match meta {
        syn::Meta::Path(path) => path.is_ident("unix"),
        syn::Meta::NameValue(nv) => {
            if nv.path.is_ident("target_family") {
                meta_str_value(&nv.value).is_some_and(|value| value == "unix")
            } else if nv.path.is_ident("target_os") {
                meta_str_value(&nv.value).is_some_and(|value| {
                    matches!(
                        value.as_str(),
                        "linux"
                            | "macos"
                            | "freebsd"
                            | "openbsd"
                            | "netbsd"
                            | "dragonfly"
                            | "ios"
                            | "android"
                    )
                })
            } else {
                false
            }
        }
        syn::Meta::List(list) => {
            let Ok(items) = list.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return false;
            };
            if list.path.is_ident("all") {
                items.iter().any(cfg_implies_unix)
            } else if list.path.is_ident("any") {
                !items.is_empty() && items.iter().all(cfg_implies_unix)
            } else {
                false
            }
        }
    }
}

fn meta_str_value(expr: &syn::Expr) -> Option<String> {
    let syn::Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Str(lit),
        ..
    }) = expr
    else {
        return None;
    };
    Some(lit.value())
}

pub(crate) struct PlatformGraphNode {
    pub(crate) canonical: PathBuf,
    pub(crate) own_platform: PlatformContext,
    pub(crate) edges: Vec<(PathBuf, PlatformContext)>,
}

pub(crate) fn compute_inherited_platforms(
    graph: &[PlatformGraphNode],
) -> HashMap<PathBuf, PlatformContext> {
    let mut node_index = HashMap::with_capacity(graph.len());
    let mut has_incoming = HashSet::new();
    for (index, node) in graph.iter().enumerate() {
        node_index.insert(node.canonical.clone(), index);
        for (child, _) in &node.edges {
            has_incoming.insert(child.clone());
        }
    }

    let mut non_windows_reachable = HashSet::new();
    let mut non_unix_reachable = HashSet::new();
    let mut non_windows_queue = Vec::new();
    let mut non_unix_queue = Vec::new();

    for node in graph {
        if has_incoming.contains(&node.canonical) {
            continue;
        }
        if !node.own_platform.windows && non_windows_reachable.insert(node.canonical.clone()) {
            non_windows_queue.push(node.canonical.clone());
        }
        if !node.own_platform.unix && non_unix_reachable.insert(node.canonical.clone()) {
            non_unix_queue.push(node.canonical.clone());
        }
    }

    while let Some(current) = non_windows_queue.pop() {
        let Some(&index) = node_index.get(&current) else {
            continue;
        };
        for (child, edge_platform) in &graph[index].edges {
            if edge_platform.windows {
                continue;
            }
            if let Some(&child_index) = node_index.get(child) {
                if graph[child_index].own_platform.windows {
                    continue;
                }
            }
            if non_windows_reachable.insert(child.clone()) {
                non_windows_queue.push(child.clone());
            }
        }
    }

    while let Some(current) = non_unix_queue.pop() {
        let Some(&index) = node_index.get(&current) else {
            continue;
        };
        for (child, edge_platform) in &graph[index].edges {
            if edge_platform.unix {
                continue;
            }
            if let Some(&child_index) = node_index.get(child) {
                if graph[child_index].own_platform.unix {
                    continue;
                }
            }
            if non_unix_reachable.insert(child.clone()) {
                non_unix_queue.push(child.clone());
            }
        }
    }

    let mut resolved = HashMap::with_capacity(graph.len());
    for node in graph {
        let windows = node.own_platform.windows || !non_windows_reachable.contains(&node.canonical);
        let unix = node.own_platform.unix || !non_unix_reachable.contains(&node.canonical);
        resolved.insert(node.canonical.clone(), PlatformContext { windows, unix });
    }
    resolved
}

pub(crate) fn lint(
    normalized_path: &str,
    syntax: &syn::File,
    inherited: PlatformContext,
) -> Vec<Diagnostic> {
    let in_windows_crate = normalized_path.starts_with("windows/") || normalized_path == "windows";
    let initial = inherited.union(platform_from_attrs(&syntax.attrs));
    let mut visitor = PlatformGuardVisitor {
        in_windows_crate,
        ctx: initial,
        diagnostics: Vec::new(),
    };
    visitor.visit_file(syntax);
    visitor.diagnostics
}

struct PlatformGuardVisitor {
    in_windows_crate: bool,
    ctx: PlatformContext,
    diagnostics: Vec<Diagnostic>,
}

impl PlatformGuardVisitor {
    fn with_attrs<F>(&mut self, attrs: &[syn::Attribute], f: F)
    where
        F: FnOnce(&mut Self),
    {
        let previous = self.ctx;
        self.ctx = self.ctx.union(platform_from_attrs(attrs));
        f(self);
        self.ctx = previous;
    }

    fn check_segments(&mut self, segments: &[&str], span: Span) {
        let Some(&first) = segments.first() else {
            return;
        };
        if matches!(first, "crate" | "super" | "self") {
            return;
        }
        let requires_windows = WINDOWS_ONLY_CRATES_EVERYWHERE.contains(&first)
            || (!self.in_windows_crate && WINDOWS_ONLY_CRATES_OUTSIDE_WINDOWS.contains(&first))
            || matches!(segments, ["std", "os", "windows", ..]);
        if requires_windows && !self.ctx.windows {
            self.diagnostics.push(diagnostic(
                "unguarded-platform-api",
                "Windows-only crate or std::os::windows API must be gated behind #[cfg(windows)].",
                span,
            ));
            return;
        }
        let requires_unix =
            UNIX_ONLY_CRATES.contains(&first) || matches!(segments, ["std", "os", "unix", ..]);
        if requires_unix && !self.ctx.unix {
            self.diagnostics.push(diagnostic(
                "unguarded-platform-api",
                "Unix-only crate or std::os::unix API must be gated behind #[cfg(unix)].",
                span,
            ));
        }
    }

    fn visit_use_tree(&mut self, tree: &syn::UseTree, prefix: &mut Vec<String>) {
        match tree {
            syn::UseTree::Path(node) => {
                prefix.push(node.ident.to_string());
                self.visit_use_tree(&node.tree, prefix);
                prefix.pop();
            }
            syn::UseTree::Name(node) => {
                prefix.push(node.ident.to_string());
                let refs: Vec<&str> = prefix.iter().map(String::as_str).collect();
                self.check_segments(&refs, node.span());
                prefix.pop();
            }
            syn::UseTree::Rename(node) => {
                prefix.push(node.ident.to_string());
                let refs: Vec<&str> = prefix.iter().map(String::as_str).collect();
                self.check_segments(&refs, node.span());
                prefix.pop();
            }
            syn::UseTree::Glob(node) => {
                let refs: Vec<&str> = prefix.iter().map(String::as_str).collect();
                self.check_segments(&refs, node.span());
            }
            syn::UseTree::Group(node) => {
                for item in &node.items {
                    self.visit_use_tree(item, prefix);
                }
            }
        }
    }
}

impl<'ast> Visit<'ast> for PlatformGuardVisitor {
    fn visit_item(&mut self, node: &'ast syn::Item) {
        let attrs = item_attrs(node);
        self.with_attrs(attrs, |this| {
            if let syn::Item::ExternCrate(item) = node {
                let ident = item.ident.to_string();
                this.check_segments(&[ident.as_str()], item.span());
            }
            visit::visit_item(this, node);
        });
    }

    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        let mut prefix = Vec::new();
        self.visit_use_tree(&node.tree, &mut prefix);
    }

    fn visit_impl_item(&mut self, node: &'ast syn::ImplItem) {
        let attrs = impl_item_attrs(node);
        self.with_attrs(attrs, |this| visit::visit_impl_item(this, node));
    }

    fn visit_trait_item(&mut self, node: &'ast syn::TraitItem) {
        let attrs = trait_item_attrs(node);
        self.with_attrs(attrs, |this| visit::visit_trait_item(this, node));
    }

    fn visit_field(&mut self, node: &'ast syn::Field) {
        self.with_attrs(&node.attrs, |this| visit::visit_field(this, node));
    }

    fn visit_variant(&mut self, node: &'ast syn::Variant) {
        self.with_attrs(&node.attrs, |this| visit::visit_variant(this, node));
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        self.with_attrs(&node.attrs, |this| visit::visit_arm(this, node));
    }

    fn visit_stmt(&mut self, node: &'ast syn::Stmt) {
        match node {
            syn::Stmt::Local(local) => {
                self.with_attrs(&local.attrs, |this| visit::visit_local(this, local));
            }
            syn::Stmt::Expr(expr, _) => self.visit_expr(expr),
            syn::Stmt::Item(item) => self.visit_item(item),
            syn::Stmt::Macro(stmt_macro) => {
                self.with_attrs(&stmt_macro.attrs, |this| {
                    visit::visit_stmt_macro(this, stmt_macro);
                });
            }
        }
    }

    fn visit_expr(&mut self, node: &'ast syn::Expr) {
        let attrs = expr_attrs(node);
        self.with_attrs(attrs, |this| visit::visit_expr(this, node));
    }

    fn visit_path(&mut self, node: &'ast syn::Path) {
        if node.segments.len() >= 2 {
            let owned: Vec<String> = node
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect();
            let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            self.check_segments(&refs, node.span());
        }
        visit::visit_path(self, node);
    }
}

fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Const(node) => &node.attrs,
        syn::Item::Enum(node) => &node.attrs,
        syn::Item::ExternCrate(node) => &node.attrs,
        syn::Item::Fn(node) => &node.attrs,
        syn::Item::ForeignMod(node) => &node.attrs,
        syn::Item::Impl(node) => &node.attrs,
        syn::Item::Macro(node) => &node.attrs,
        syn::Item::Mod(node) => &node.attrs,
        syn::Item::Static(node) => &node.attrs,
        syn::Item::Struct(node) => &node.attrs,
        syn::Item::Trait(node) => &node.attrs,
        syn::Item::TraitAlias(node) => &node.attrs,
        syn::Item::Type(node) => &node.attrs,
        syn::Item::Union(node) => &node.attrs,
        syn::Item::Use(node) => &node.attrs,
        _ => &[],
    }
}

fn impl_item_attrs(item: &syn::ImplItem) -> &[syn::Attribute] {
    match item {
        syn::ImplItem::Const(node) => &node.attrs,
        syn::ImplItem::Fn(node) => &node.attrs,
        syn::ImplItem::Type(node) => &node.attrs,
        syn::ImplItem::Macro(node) => &node.attrs,
        _ => &[],
    }
}

fn trait_item_attrs(item: &syn::TraitItem) -> &[syn::Attribute] {
    match item {
        syn::TraitItem::Const(node) => &node.attrs,
        syn::TraitItem::Fn(node) => &node.attrs,
        syn::TraitItem::Type(node) => &node.attrs,
        syn::TraitItem::Macro(node) => &node.attrs,
        _ => &[],
    }
}

fn expr_attrs(expr: &syn::Expr) -> &[syn::Attribute] {
    match expr {
        syn::Expr::Array(node) => &node.attrs,
        syn::Expr::Assign(node) => &node.attrs,
        syn::Expr::Async(node) => &node.attrs,
        syn::Expr::Await(node) => &node.attrs,
        syn::Expr::Binary(node) => &node.attrs,
        syn::Expr::Block(node) => &node.attrs,
        syn::Expr::Break(node) => &node.attrs,
        syn::Expr::Call(node) => &node.attrs,
        syn::Expr::Cast(node) => &node.attrs,
        syn::Expr::Closure(node) => &node.attrs,
        syn::Expr::Const(node) => &node.attrs,
        syn::Expr::Continue(node) => &node.attrs,
        syn::Expr::Field(node) => &node.attrs,
        syn::Expr::ForLoop(node) => &node.attrs,
        syn::Expr::Group(node) => &node.attrs,
        syn::Expr::If(node) => &node.attrs,
        syn::Expr::Index(node) => &node.attrs,
        syn::Expr::Infer(node) => &node.attrs,
        syn::Expr::Let(node) => &node.attrs,
        syn::Expr::Lit(node) => &node.attrs,
        syn::Expr::Loop(node) => &node.attrs,
        syn::Expr::Macro(node) => &node.attrs,
        syn::Expr::Match(node) => &node.attrs,
        syn::Expr::MethodCall(node) => &node.attrs,
        syn::Expr::Paren(node) => &node.attrs,
        syn::Expr::Path(node) => &node.attrs,
        syn::Expr::Range(node) => &node.attrs,
        syn::Expr::Reference(node) => &node.attrs,
        syn::Expr::Repeat(node) => &node.attrs,
        syn::Expr::Return(node) => &node.attrs,
        syn::Expr::Struct(node) => &node.attrs,
        syn::Expr::Try(node) => &node.attrs,
        syn::Expr::TryBlock(node) => &node.attrs,
        syn::Expr::Tuple(node) => &node.attrs,
        syn::Expr::Unary(node) => &node.attrs,
        syn::Expr::Unsafe(node) => &node.attrs,
        syn::Expr::While(node) => &node.attrs,
        syn::Expr::Yield(node) => &node.attrs,
        _ => &[],
    }
}
