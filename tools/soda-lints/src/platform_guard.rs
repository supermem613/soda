use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use syn::visit::{self, Visit};

use crate::Diagnostic;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CfgMatrix {
    pub(crate) win_prod: bool,
    pub(crate) unix_prod: bool,
    pub(crate) win_test: bool,
    pub(crate) unix_test: bool,
}

impl CfgMatrix {
    pub(crate) const ALL: Self = Self {
        win_prod: true,
        unix_prod: true,
        win_test: true,
        unix_test: true,
    };

    pub(crate) const EMPTY: Self = Self {
        win_prod: false,
        unix_prod: false,
        win_test: false,
        unix_test: false,
    };

    pub(crate) const TEST_ONLY: Self = Self {
        win_prod: false,
        unix_prod: false,
        win_test: true,
        unix_test: true,
    };

    pub(crate) fn and(self, other: Self) -> Self {
        Self {
            win_prod: self.win_prod && other.win_prod,
            unix_prod: self.unix_prod && other.unix_prod,
            win_test: self.win_test && other.win_test,
            unix_test: self.unix_test && other.unix_test,
        }
    }

    pub(crate) fn or(self, other: Self) -> Self {
        Self {
            win_prod: self.win_prod || other.win_prod,
            unix_prod: self.unix_prod || other.unix_prod,
            win_test: self.win_test || other.win_test,
            unix_test: self.unix_test || other.unix_test,
        }
    }
}

pub(crate) fn cfg_matrix_from_attrs(attrs: &[syn::Attribute]) -> CfgMatrix {
    let mut matrix = CfgMatrix::ALL;
    for attr in attrs {
        if has_test_fn_attr(std::slice::from_ref(attr)) {
            matrix = matrix.and(CfgMatrix::TEST_ONLY);
            continue;
        }
        if !attr.path().is_ident("cfg") {
            continue;
        }
        let Ok(meta) = attr.parse_args::<syn::Meta>() else {
            continue;
        };
        matrix = matrix.and(CfgMatrix {
            win_prod: eval_cfg_cell(&meta, true, false).unwrap_or(true),
            unix_prod: eval_cfg_cell(&meta, false, false).unwrap_or(true),
            win_test: eval_cfg_cell(&meta, true, true).unwrap_or(true),
            unix_test: eval_cfg_cell(&meta, false, true).unwrap_or(true),
        });
    }
    matrix
}

fn eval_cfg_cell(meta: &syn::Meta, is_windows: bool, is_test: bool) -> Option<bool> {
    match meta {
        syn::Meta::Path(path) => {
            if path.is_ident("windows") {
                Some(is_windows)
            } else if path.is_ident("unix") {
                Some(!is_windows)
            } else if path.is_ident("test") {
                Some(is_test)
            } else {
                None
            }
        }
        syn::Meta::NameValue(nv) => {
            if nv.path.is_ident("target_os") {
                let value = meta_str_value(&nv.value)?;
                match value.as_str() {
                    "windows" => Some(is_windows),
                    "linux" => Some(!is_windows),
                    _ => Some(false),
                }
            } else if nv.path.is_ident("target_family") {
                let value = meta_str_value(&nv.value)?;
                match value.as_str() {
                    "windows" => Some(is_windows),
                    "unix" => Some(!is_windows),
                    _ => Some(false),
                }
            } else {
                None
            }
        }
        syn::Meta::List(list) => {
            let Ok(items) = list.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return None;
            };
            if list.path.is_ident("not") {
                if items.len() == 1 {
                    eval_cfg_cell(&items[0], is_windows, is_test).map(|value| !value)
                } else {
                    None
                }
            } else if list.path.is_ident("all") {
                let mut all_true = true;
                for item in &items {
                    match eval_cfg_cell(item, is_windows, is_test) {
                        Some(false) => return Some(false),
                        Some(true) => {}
                        None => all_true = false,
                    }
                }
                if all_true {
                    Some(true)
                } else {
                    None
                }
            } else if list.path.is_ident("any") {
                let mut all_false = true;
                for item in &items {
                    match eval_cfg_cell(item, is_windows, is_test) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => all_false = false,
                    }
                }
                if all_false {
                    Some(false)
                } else {
                    None
                }
            } else {
                None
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

pub(crate) struct CfgGraphNode {
    pub(crate) canonical: PathBuf,
    pub(crate) own_cfg: CfgMatrix,
    pub(crate) edges: Vec<(PathBuf, CfgMatrix)>,
}

pub(crate) fn compute_inherited_cfg_matrices(
    graph: &[CfgGraphNode],
) -> HashMap<PathBuf, CfgMatrix> {
    let mut node_index = HashMap::with_capacity(graph.len());
    let mut has_incoming = HashSet::new();
    for (index, node) in graph.iter().enumerate() {
        node_index.insert(node.canonical.clone(), index);
        for (child, _) in &node.edges {
            has_incoming.insert(child.clone());
        }
    }

    let mut resolved = HashMap::with_capacity(graph.len());
    let mut queue = Vec::new();
    for node in graph {
        if has_incoming.contains(&node.canonical) {
            continue;
        }
        resolved.insert(node.canonical.clone(), node.own_cfg);
        queue.push(node.canonical.clone());
    }

    while let Some(current) = queue.pop() {
        let Some(&index) = node_index.get(&current) else {
            continue;
        };
        let current_cfg = resolved.get(&current).copied().unwrap_or(CfgMatrix::EMPTY);
        for (child, edge_cfg) in &graph[index].edges {
            let child_own = node_index
                .get(child)
                .map_or(CfgMatrix::ALL, |&idx| graph[idx].own_cfg);
            let propagated = current_cfg.and(*edge_cfg).and(child_own);
            let existing = resolved.get(child).copied().unwrap_or(CfgMatrix::EMPTY);
            let merged = existing.or(propagated);
            if merged != existing {
                resolved.insert(child.clone(), merged);
                queue.push(child.clone());
            }
        }
    }

    for node in graph {
        resolved
            .entry(node.canonical.clone())
            .or_insert(node.own_cfg);
    }
    resolved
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

pub(crate) struct PrivateItemDecl {
    name: String,
    kind: &'static str,
    line: usize,
    column: usize,
    inline_mod_path: Vec<String>,
    fn_id: Option<usize>,
    use_id: Option<usize>,
    crate_visible: bool,
    cfg: CfgMatrix,
}

pub(crate) struct IdentRef {
    name: String,
    inline_mod_path: Vec<String>,
    enclosing_fn: Option<usize>,
    source_use_id: Option<usize>,
    cfg: CfgMatrix,
}

pub(crate) struct PlatformUsageSummary {
    pub(crate) canonical: PathBuf,
    pub(crate) normalized: String,
    decls: Vec<PrivateItemDecl>,
    refs: Vec<IdentRef>,
}

pub(crate) fn collect_usage_summary(
    canonical: PathBuf,
    normalized: String,
    syntax: &syn::File,
    inherited_cfg: CfgMatrix,
) -> PlatformUsageSummary {
    let initial_cfg = inherited_cfg.and(cfg_matrix_from_attrs(&syntax.attrs));
    let initial_allow_dead_code = has_allow_dead_code_attr(&syntax.attrs);
    let initial_allow_unused_imports = has_allow_unused_imports_attr(&syntax.attrs);
    let mut collector = UsageCollector {
        cfg: initial_cfg,
        allow_dead_code: initial_allow_dead_code,
        allow_unused_imports: initial_allow_unused_imports,
        inline_mod_is_public: true,
        inline_mod_path: Vec::new(),
        enclosing_fn: None,
        next_fn_id: 1,
        next_use_id: 1,
        decls: Vec::new(),
        refs: Vec::new(),
    };
    collector.visit_module_items(&syntax.items);
    PlatformUsageSummary {
        canonical,
        normalized,
        decls: collector.decls,
        refs: collector.refs,
    }
}

pub(crate) fn lint_cross_platform_dead_code(
    graph: &[CfgGraphNode],
    summaries: &[PlatformUsageSummary],
) -> Vec<crate::Finding> {
    let mut children_by_parent: HashMap<&PathBuf, Vec<&PathBuf>> = HashMap::new();
    let mut has_incoming = HashSet::new();
    for node in graph {
        let entry = children_by_parent.entry(&node.canonical).or_default();
        for (child, _) in &node.edges {
            entry.push(child);
            has_incoming.insert(child);
        }
    }

    let mut crate_members_by_file: HashMap<&PathBuf, HashSet<&PathBuf>> = HashMap::new();
    for node in graph {
        if has_incoming.contains(&node.canonical) {
            continue;
        }
        let mut members = Vec::new();
        let mut visited = HashSet::new();
        let mut queue = vec![&node.canonical];
        visited.insert(&node.canonical);
        while let Some(current) = queue.pop() {
            members.push(current);
            if let Some(children) = children_by_parent.get(current) {
                for &child in children {
                    if visited.insert(child) {
                        queue.push(child);
                    }
                }
            }
        }
        for &member in &members {
            let entry = crate_members_by_file.entry(member).or_default();
            for &peer in &members {
                entry.insert(peer);
            }
        }
    }

    let mut summary_by_canonical: HashMap<&PathBuf, &PlatformUsageSummary> =
        HashMap::with_capacity(summaries.len());
    for summary in summaries {
        summary_by_canonical.insert(&summary.canonical, summary);
    }

    let mut findings = Vec::new();
    for summary in summaries {
        if summary.decls.is_empty() {
            continue;
        }
        let mut descendants = HashSet::new();
        let mut queue = Vec::new();
        if let Some(children) = children_by_parent.get(&summary.canonical) {
            for &child in children {
                if descendants.insert(child) {
                    queue.push(child);
                }
            }
        }
        while let Some(current) = queue.pop() {
            if let Some(children) = children_by_parent.get(current) {
                for &child in children {
                    if descendants.insert(child) {
                        queue.push(child);
                    }
                }
            }
        }

        for decl in &summary.decls {
            let mut refs_cfg = CfgMatrix::EMPTY;

            for ident_ref in &summary.refs {
                if ident_ref.name != decl.name {
                    continue;
                }
                if !decl.crate_visible
                    && !ident_ref.inline_mod_path.starts_with(&decl.inline_mod_path)
                {
                    continue;
                }
                if decl.fn_id.is_some() && ident_ref.enclosing_fn == decl.fn_id {
                    continue;
                }
                if decl.use_id.is_some() && ident_ref.source_use_id == decl.use_id {
                    continue;
                }
                refs_cfg = refs_cfg.or(ident_ref.cfg);
            }

            let external_files: Option<&HashSet<&PathBuf>> = if decl.crate_visible {
                crate_members_by_file.get(&summary.canonical)
            } else {
                Some(&descendants)
            };
            if let Some(files) = external_files {
                for &other in files {
                    if other == &summary.canonical {
                        continue;
                    }
                    let Some(other_summary) = summary_by_canonical.get(other) else {
                        continue;
                    };
                    for ident_ref in &other_summary.refs {
                        if ident_ref.name != decl.name {
                            continue;
                        }
                        refs_cfg = refs_cfg.or(ident_ref.cfg);
                    }
                }
            }

            let prod_pair = decl.cfg.win_prod && decl.cfg.unix_prod;
            let test_pair = decl.cfg.win_test && decl.cfg.unix_test;

            let dead_unix_prod = prod_pair && refs_cfg.win_prod && !refs_cfg.unix_prod;
            let dead_win_prod = prod_pair && refs_cfg.unix_prod && !refs_cfg.win_prod;
            let dead_unix_test = test_pair && refs_cfg.win_test && !refs_cfg.unix_test;
            let dead_win_test = test_pair && refs_cfg.unix_test && !refs_cfg.win_test;

            let visibility_label = if decl.crate_visible {
                "crate-private"
            } else {
                "private"
            };
            if dead_unix_prod || dead_unix_test {
                let hint = if dead_unix_prod && !dead_unix_test {
                    "gate it with #[cfg(any(windows, test))] or inline it"
                } else {
                    "gate it with #[cfg(windows)] or inline it"
                };
                findings.push(crate::Finding {
                    path: summary.normalized.clone(),
                    diagnostic: Diagnostic {
                        rule: "cross-platform-dead-code",
                        message: std::borrow::Cow::Owned(format!(
                            "{} {} `{}` is compiled on Unix/Linux but only referenced inside Windows-only cfg code; {}",
                            visibility_label, decl.kind, decl.name, hint
                        )),
                        line: decl.line,
                        column: decl.column,
                    },
                });
            } else if dead_win_prod || dead_win_test {
                let hint = if dead_win_prod && !dead_win_test {
                    "gate it with #[cfg(any(unix, test))] or inline it"
                } else {
                    "gate it with #[cfg(unix)] or inline it"
                };
                findings.push(crate::Finding {
                    path: summary.normalized.clone(),
                    diagnostic: Diagnostic {
                        rule: "cross-platform-dead-code",
                        message: std::borrow::Cow::Owned(format!(
                            "{} {} `{}` is compiled on Windows but only referenced inside Unix-only cfg code; {}",
                            visibility_label, decl.kind, decl.name, hint
                        )),
                        line: decl.line,
                        column: decl.column,
                    },
                });
            }
        }
    }
    findings
}

struct UsageCollector {
    cfg: CfgMatrix,
    allow_dead_code: bool,
    allow_unused_imports: bool,
    inline_mod_is_public: bool,
    inline_mod_path: Vec<String>,
    enclosing_fn: Option<usize>,
    next_fn_id: usize,
    next_use_id: usize,
    decls: Vec<PrivateItemDecl>,
    refs: Vec<IdentRef>,
}

impl UsageCollector {
    fn with_scope<F>(&mut self, attrs: &[syn::Attribute], f: F)
    where
        F: FnOnce(&mut Self),
    {
        let prev_cfg = self.cfg;
        let prev_allow = self.allow_dead_code;
        let prev_allow_imports = self.allow_unused_imports;
        self.cfg = self.cfg.and(cfg_matrix_from_attrs(attrs));
        self.allow_dead_code = self.allow_dead_code || has_allow_dead_code_attr(attrs);
        self.allow_unused_imports =
            self.allow_unused_imports || has_allow_unused_imports_attr(attrs);
        f(self);
        self.cfg = prev_cfg;
        self.allow_dead_code = prev_allow;
        self.allow_unused_imports = prev_allow_imports;
    }

    fn record_ident(&mut self, name: String) {
        self.refs.push(IdentRef {
            name,
            inline_mod_path: self.inline_mod_path.clone(),
            enclosing_fn: self.enclosing_fn,
            source_use_id: None,
            cfg: self.cfg,
        });
    }

    fn record_use_ident(&mut self, name: String, use_id: usize) {
        self.refs.push(IdentRef {
            name,
            inline_mod_path: self.inline_mod_path.clone(),
            enclosing_fn: self.enclosing_fn,
            source_use_id: Some(use_id),
            cfg: self.cfg,
        });
    }

    fn record_token_stream(&mut self, tokens: proc_macro2::TokenStream) {
        for tree in tokens {
            match tree {
                proc_macro2::TokenTree::Ident(ident) => {
                    self.record_ident(ident.to_string());
                }
                proc_macro2::TokenTree::Group(group) => {
                    self.record_token_stream(group.stream());
                }
                proc_macro2::TokenTree::Punct(_) | proc_macro2::TokenTree::Literal(_) => {}
            }
        }
    }

    fn record_reexported_use_tree(&mut self, tree: &syn::UseTree, use_id: usize) {
        match tree {
            syn::UseTree::Path(node) => self.record_reexported_use_tree(&node.tree, use_id),
            syn::UseTree::Name(node) => self.record_use_ident(node.ident.to_string(), use_id),
            syn::UseTree::Rename(node) => self.record_use_ident(node.ident.to_string(), use_id),
            syn::UseTree::Group(node) => {
                for item in &node.items {
                    self.record_reexported_use_tree(item, use_id);
                }
            }
            syn::UseTree::Glob(_) => {}
        }
    }

    fn collect_use_import_decls(
        &mut self,
        tree: &syn::UseTree,
        use_id: usize,
        crate_visible: bool,
    ) {
        match tree {
            syn::UseTree::Path(node) => {
                self.collect_use_import_decls(&node.tree, use_id, crate_visible);
            }
            syn::UseTree::Name(node) => {
                let name = node.ident.to_string();
                if name != "self" && !name.starts_with('_') {
                    let start = node.ident.span().start();
                    self.decls.push(PrivateItemDecl {
                        name,
                        kind: "import",
                        line: start.line,
                        column: start.column + 1,
                        inline_mod_path: self.inline_mod_path.clone(),
                        fn_id: None,
                        use_id: Some(use_id),
                        crate_visible,
                        cfg: self.cfg,
                    });
                }
            }
            syn::UseTree::Rename(node) => {
                let name = node.rename.to_string();
                if name != "_" && !name.starts_with('_') {
                    let start = node.rename.span().start();
                    self.decls.push(PrivateItemDecl {
                        name,
                        kind: "import",
                        line: start.line,
                        column: start.column + 1,
                        inline_mod_path: self.inline_mod_path.clone(),
                        fn_id: None,
                        use_id: Some(use_id),
                        crate_visible,
                        cfg: self.cfg,
                    });
                }
            }
            syn::UseTree::Group(node) => {
                for item in &node.items {
                    self.collect_use_import_decls(item, use_id, crate_visible);
                }
            }
            syn::UseTree::Glob(_) => {}
        }
    }

    fn visit_module_items(&mut self, items: &[syn::Item]) {
        for item in items {
            match item {
                syn::Item::Fn(func) => {
                    let fn_id = self.next_fn_id;
                    self.next_fn_id += 1;
                    self.with_scope(&func.attrs, |this| {
                        let name = func.sig.ident.to_string();
                        let is_private = matches!(func.vis, syn::Visibility::Inherited);
                        let is_cross_platform = (this.cfg.win_prod && this.cfg.unix_prod)
                            || (this.cfg.win_test && this.cfg.unix_test);
                        if is_private
                            && is_cross_platform
                            && !this.allow_dead_code
                            && !has_test_fn_attr(&func.attrs)
                            && !has_export_attr(&func.attrs)
                            && name != "main"
                            && !name.starts_with('_')
                        {
                            let start = func.sig.ident.span().start();
                            this.decls.push(PrivateItemDecl {
                                name,
                                kind: "function",
                                line: start.line,
                                column: start.column + 1,
                                inline_mod_path: this.inline_mod_path.clone(),
                                fn_id: Some(fn_id),
                                use_id: None,
                                crate_visible: false,
                                cfg: this.cfg,
                            });
                        }
                        let prev_fn = this.enclosing_fn;
                        this.enclosing_fn = Some(fn_id);
                        visit::visit_item_fn(this, func);
                        this.enclosing_fn = prev_fn;
                    });
                }
                syn::Item::Const(item_const) => {
                    self.with_scope(&item_const.attrs, |this| {
                        let name = item_const.ident.to_string();
                        let is_private = matches!(item_const.vis, syn::Visibility::Inherited);
                        let is_cross_platform = (this.cfg.win_prod && this.cfg.unix_prod)
                            || (this.cfg.win_test && this.cfg.unix_test);
                        if is_private
                            && is_cross_platform
                            && !this.allow_dead_code
                            && !name.starts_with('_')
                        {
                            let start = item_const.ident.span().start();
                            this.decls.push(PrivateItemDecl {
                                name,
                                kind: "constant",
                                line: start.line,
                                column: start.column + 1,
                                inline_mod_path: this.inline_mod_path.clone(),
                                fn_id: None,
                                use_id: None,
                                crate_visible: false,
                                cfg: this.cfg,
                            });
                        }
                        visit::visit_item_const(this, item_const);
                    });
                }
                syn::Item::Static(item_static) => {
                    self.with_scope(&item_static.attrs, |this| {
                        let name = item_static.ident.to_string();
                        let is_private = matches!(item_static.vis, syn::Visibility::Inherited);
                        let is_cross_platform = (this.cfg.win_prod && this.cfg.unix_prod)
                            || (this.cfg.win_test && this.cfg.unix_test);
                        if is_private
                            && is_cross_platform
                            && !this.allow_dead_code
                            && !has_export_attr(&item_static.attrs)
                            && !name.starts_with('_')
                        {
                            let start = item_static.ident.span().start();
                            this.decls.push(PrivateItemDecl {
                                name,
                                kind: "static",
                                line: start.line,
                                column: start.column + 1,
                                inline_mod_path: this.inline_mod_path.clone(),
                                fn_id: None,
                                use_id: None,
                                crate_visible: false,
                                cfg: this.cfg,
                            });
                        }
                        visit::visit_item_static(this, item_static);
                    });
                }
                syn::Item::Mod(module) => {
                    self.with_scope(&module.attrs, |this| {
                        if let Some((_, nested_items)) = &module.content {
                            let prev_public = this.inline_mod_is_public;
                            this.inline_mod_is_public =
                                prev_public && matches!(module.vis, syn::Visibility::Public(_));
                            this.inline_mod_path.push(module.ident.to_string());
                            this.visit_module_items(nested_items);
                            this.inline_mod_path.pop();
                            this.inline_mod_is_public = prev_public;
                        }
                    });
                }
                syn::Item::Use(item_use) => {
                    let use_id = self.next_use_id;
                    self.next_use_id += 1;
                    self.with_scope(&item_use.attrs, |this| {
                        let externally_public = this.inline_mod_is_public
                            && matches!(item_use.vis, syn::Visibility::Public(_));
                        if !matches!(item_use.vis, syn::Visibility::Inherited) {
                            this.record_reexported_use_tree(&item_use.tree, use_id);
                        }
                        let is_cross_platform = (this.cfg.win_prod && this.cfg.unix_prod)
                            || (this.cfg.win_test && this.cfg.unix_test);
                        if !externally_public
                            && is_cross_platform
                            && !this.allow_dead_code
                            && !this.allow_unused_imports
                        {
                            let crate_visible = !matches!(item_use.vis, syn::Visibility::Inherited);
                            this.collect_use_import_decls(&item_use.tree, use_id, crate_visible);
                        }
                    });
                }
                other => {
                    let attrs = item_attrs(other);
                    self.with_scope(attrs, |this| visit::visit_item(this, other));
                }
            }
        }
    }
}

impl<'ast> Visit<'ast> for UsageCollector {
    fn visit_item(&mut self, node: &'ast syn::Item) {
        let attrs = item_attrs(node);
        self.with_scope(attrs, |this| {
            if let syn::Item::Use(item_use) = node {
                if !matches!(item_use.vis, syn::Visibility::Inherited) {
                    let use_id = this.next_use_id;
                    this.next_use_id += 1;
                    this.record_reexported_use_tree(&item_use.tree, use_id);
                }
                return;
            }
            visit::visit_item(this, node);
        });
    }

    fn visit_attribute(&mut self, node: &'ast syn::Attribute) {
        if node.path().is_ident("cfg") || node.path().is_ident("cfg_attr") {
            return;
        }
        if node.path().is_ident("derive") {
            if let syn::Meta::List(list) = &node.meta {
                self.record_token_stream(list.tokens.clone());
            }
        }
        visit::visit_attribute(self, node);
    }

    fn visit_impl_item(&mut self, node: &'ast syn::ImplItem) {
        let attrs = impl_item_attrs(node);
        self.with_scope(attrs, |this| visit::visit_impl_item(this, node));
    }

    fn visit_trait_item(&mut self, node: &'ast syn::TraitItem) {
        let attrs = trait_item_attrs(node);
        self.with_scope(attrs, |this| visit::visit_trait_item(this, node));
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        self.with_scope(&node.attrs, |this| visit::visit_arm(this, node));
    }

    fn visit_stmt(&mut self, node: &'ast syn::Stmt) {
        match node {
            syn::Stmt::Local(local) => {
                self.with_scope(&local.attrs, |this| visit::visit_local(this, local));
            }
            syn::Stmt::Expr(expr, _) => self.visit_expr(expr),
            syn::Stmt::Item(item) => self.visit_item(item),
            syn::Stmt::Macro(stmt_macro) => {
                self.with_scope(&stmt_macro.attrs, |this| {
                    this.record_token_stream(stmt_macro.mac.tokens.clone());
                    visit::visit_stmt_macro(this, stmt_macro);
                });
            }
        }
    }

    fn visit_expr(&mut self, node: &'ast syn::Expr) {
        let attrs = expr_attrs(node);
        self.with_scope(attrs, |this| visit::visit_expr(this, node));
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        self.record_token_stream(node.tokens.clone());
        visit::visit_macro(self, node);
    }

    fn visit_path(&mut self, node: &'ast syn::Path) {
        for segment in &node.segments {
            self.record_ident(segment.ident.to_string());
        }
        visit::visit_path(self, node);
    }

    fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
        // WHY: Unit constants in match arms (e.g. `MY_CONST => ...`) parse as PatIdent when unqualified.
        let name = node.ident.to_string();
        if name.bytes().any(|b| b.is_ascii_uppercase()) {
            self.record_ident(name);
        }
        visit::visit_pat_ident(self, node);
    }
}

fn has_test_fn_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "test")
    })
}

fn has_export_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("no_mangle")
            || attr.path().is_ident("export_name")
            || attr.path().is_ident("used")
    })
}

fn has_allow_dead_code_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !(attr.path().is_ident("allow") || attr.path().is_ident("expect")) {
            return false;
        }
        let Ok(items) = attr.parse_args_with(
            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
        ) else {
            return false;
        };
        items.iter().any(|item| {
            matches!(
                item,
                syn::Meta::Path(path)
                    if path.is_ident("dead_code") || path.is_ident("unused")
            )
        })
    })
}

fn has_allow_unused_imports_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !(attr.path().is_ident("allow") || attr.path().is_ident("expect")) {
            return false;
        }
        let Ok(items) = attr.parse_args_with(
            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
        ) else {
            return false;
        };
        items.iter().any(|item| {
            matches!(
                item,
                syn::Meta::Path(path)
                    if path.is_ident("unused_imports") || path.is_ident("unused")
            )
        })
    })
}
