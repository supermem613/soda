use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use proc_macro2::Span;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

pub(super) struct ParsedFile {
    pub(super) path: PathBuf,
    pub(super) canonical: PathBuf,
    pub(super) normalized: String,
    pub(super) lines: usize,
    pub(super) syntax: syn::File,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(super) struct ModuleId(pub(super) usize);

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(super) struct ThingId(pub(super) usize);

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(super) enum VisibilityScope {
    Public,
    CrateOrSuper,
    Private,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(super) enum ThingKind {
    Struct,
    Other,
}

#[derive(Clone, Debug)]
pub(super) struct FieldInfo {
    pub(super) name: String,
    pub(super) holds_nothing: bool,
}

#[derive(Clone, Debug)]
pub(super) struct ModuleNode {
    pub(super) full_path: String,
    pub(super) parent: Option<ModuleId>,
    pub(super) children: Vec<ModuleId>,
    pub(super) child_by_name: BTreeMap<String, ModuleId>,
    pub(super) visibility: VisibilityScope,
    pub(super) file_index: usize,
    pub(super) decl_line: usize,
    pub(super) decl_column: usize,
    pub(super) items_by_name: BTreeMap<String, ThingId>,
    pub(super) imports: BTreeMap<String, ImportTarget>,
    pub(super) reexports: BTreeMap<String, ImportTarget>,
    pub(super) glob_targets: Vec<GlobImport>,
}

#[derive(Clone, Debug)]
pub(super) struct ImportTarget {
    pub(super) segments: Vec<String>,
    pub(super) file_index: usize,
    pub(super) line: usize,
    pub(super) column: usize,
}

#[derive(Clone, Debug)]
pub(super) struct GlobImport {
    pub(super) segments: Vec<String>,
    pub(super) file_index: usize,
    pub(super) line: usize,
    pub(super) column: usize,
}

#[derive(Clone, Debug)]
pub(super) struct Thing {
    pub(super) name: String,
    pub(super) home: ModuleId,
    pub(super) kind: ThingKind,
    pub(super) fields: Vec<FieldInfo>,
    pub(super) has_working_self_method: bool,
    pub(super) mut_field_getters: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub(super) struct WorkingFn {
    pub(super) home: ModuleId,
    pub(super) visibility: VisibilityScope,
    pub(super) is_wrapper: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Reference {
    pub(super) from_module: ModuleId,
    pub(super) from_thing: Option<ThingId>,
    pub(super) target_module: ModuleId,
    pub(super) target_thing: Option<ThingId>,
    pub(super) symbol: String,
    pub(super) file_index: usize,
    pub(super) line: usize,
    pub(super) column: usize,
}

#[derive(Clone, Debug)]
pub(super) struct FieldAccess {
    pub(super) owner: ThingId,
    pub(super) field: String,
    pub(super) accessor_thing: Option<ThingId>,
    pub(super) leaks: bool,
    pub(super) via_getter: Option<String>,
    pub(super) file_index: usize,
    pub(super) line: usize,
    pub(super) column: usize,
}

pub(super) struct CrateModel {
    pub(super) modules: Vec<ModuleNode>,
    pub(super) things: Vec<Thing>,
    pub(super) working_fns: Vec<WorkingFn>,
    pub(super) references: Vec<Reference>,
    pub(super) field_accesses: Vec<FieldAccess>,
}

struct ModuleBodySource<'a> {
    module_id: ModuleId,
    file_index: usize,
    items: &'a [syn::Item],
}

impl CrateModel {
    pub(super) fn build(
        files: &[ParsedFile],
        root_file_index: usize,
        covered_files: &mut HashSet<PathBuf>,
    ) -> Self {
        let mut by_canonical = HashMap::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            by_canonical.insert(file.canonical.clone(), index);
        }

        let mut model = Self {
            modules: Vec::new(),
            things: Vec::new(),
            working_fns: Vec::new(),
            references: Vec::new(),
            field_accesses: Vec::new(),
        };

        let root_name = root_module_name(&files[root_file_index].path);
        let root_id = ModuleId(0);
        model.modules.push(ModuleNode {
            full_path: root_name,
            parent: None,
            children: Vec::new(),
            child_by_name: BTreeMap::new(),
            visibility: VisibilityScope::Public,
            file_index: root_file_index,
            decl_line: 1,
            decl_column: 1,
            items_by_name: BTreeMap::new(),
            imports: BTreeMap::new(),
            reexports: BTreeMap::new(),
            glob_targets: Vec::new(),
        });

        let mut visited_files = HashSet::new();
        visited_files.insert(files[root_file_index].canonical.clone());
        covered_files.insert(files[root_file_index].canonical.clone());

        let mut bodies: Vec<ModuleBodySource<'_>> = Vec::new();
        let root_items = &files[root_file_index].syntax.items;
        let root_dir = module_search_dir(&files[root_file_index].path, &[]);
        model.discover_modules(
            files,
            &by_canonical,
            root_id,
            root_file_index,
            root_items,
            &root_dir,
            &mut visited_files,
            covered_files,
            &mut bodies,
        );

        // Pass 1: index top-level non-test items and imports per module.
        for body in &bodies {
            model.index_module_items(body.module_id, body.file_index, body.items);
        }

        // Pass 2: index inherent impl methods (working self methods + &mut field getters)
        // before scanning bodies so callers see getter metadata immediately.
        for body in &bodies {
            model.index_impl_metadata(body.module_id, body.items);
        }

        // Pass 3: collect cross-module/cross-item references and outside field accesses.
        for body in &bodies {
            model.collect_body_references(body.module_id, body.file_index, body.items);
        }

        model
    }

    #[allow(clippy::too_many_arguments)]
    fn discover_modules<'a>(
        &mut self,
        files: &'a [ParsedFile],
        by_canonical: &HashMap<PathBuf, usize>,
        module_id: ModuleId,
        file_index: usize,
        items: &'a [syn::Item],
        search_dir: &Path,
        visited_files: &mut HashSet<PathBuf>,
        covered_files: &mut HashSet<PathBuf>,
        bodies: &mut Vec<ModuleBodySource<'a>>,
    ) {
        bodies.push(ModuleBodySource {
            module_id,
            file_index,
            items,
        });

        for item in items {
            let syn::Item::Mod(item_mod) = item else {
                continue;
            };
            if is_test_only(&item_mod.attrs) {
                continue;
            }

            let mod_name = item_mod.ident.to_string();
            let parent_full = self.modules[module_id.0].full_path.clone();
            let full_path = if module_id.0 == 0 {
                mod_name.clone()
            } else {
                format!("{parent_full}::{mod_name}")
            };
            let visibility = visibility_scope(&item_mod.vis);
            let span_start = item_mod.ident.span().start();

            if let Some((_, inline_items)) = &item_mod.content {
                let child_id = ModuleId(self.modules.len());
                self.modules.push(ModuleNode {
                    full_path,
                    parent: Some(module_id),
                    children: Vec::new(),
                    child_by_name: BTreeMap::new(),
                    visibility,
                    file_index,
                    decl_line: span_start.line,
                    decl_column: span_start.column + 1,
                    items_by_name: BTreeMap::new(),
                    imports: BTreeMap::new(),
                    reexports: BTreeMap::new(),
                    glob_targets: Vec::new(),
                });
                self.modules[module_id.0].children.push(child_id);
                self.modules[module_id.0]
                    .child_by_name
                    .insert(mod_name.clone(), child_id);

                let nested_dir = search_dir.join(&mod_name);
                self.discover_modules(
                    files,
                    by_canonical,
                    child_id,
                    file_index,
                    inline_items,
                    &nested_dir,
                    visited_files,
                    covered_files,
                    bodies,
                );
                continue;
            }

            let resolved_file = resolve_external_mod_file(
                &files[file_index].path,
                search_dir,
                &mod_name,
                &item_mod.attrs,
                by_canonical,
            );
            let child_file_index = resolved_file.unwrap_or(file_index);
            let (decl_line, decl_column) = if resolved_file.is_some() {
                (1, 1)
            } else {
                (span_start.line, span_start.column + 1)
            };

            let child_id = ModuleId(self.modules.len());
            self.modules.push(ModuleNode {
                full_path,
                parent: Some(module_id),
                children: Vec::new(),
                child_by_name: BTreeMap::new(),
                visibility,
                file_index: child_file_index,
                decl_line,
                decl_column,
                items_by_name: BTreeMap::new(),
                imports: BTreeMap::new(),
                reexports: BTreeMap::new(),
                glob_targets: Vec::new(),
            });
            self.modules[module_id.0].children.push(child_id);
            self.modules[module_id.0]
                .child_by_name
                .insert(mod_name, child_id);

            if let Some(target_index) = resolved_file {
                let canonical = files[target_index].canonical.clone();
                if visited_files.insert(canonical.clone()) {
                    covered_files.insert(canonical);
                    let child_search_dir = module_search_dir(&files[target_index].path, &[]);
                    self.discover_modules(
                        files,
                        by_canonical,
                        child_id,
                        target_index,
                        &files[target_index].syntax.items,
                        &child_search_dir,
                        visited_files,
                        covered_files,
                        bodies,
                    );
                }
            }
        }
    }

    fn index_module_items(&mut self, module_id: ModuleId, file_index: usize, items: &[syn::Item]) {
        for item in items {
            match item {
                syn::Item::Struct(item_struct) if !is_test_only(&item_struct.attrs) => {
                    let fields = collect_struct_fields(&item_struct.fields);
                    let thing_id = self.add_thing(Thing {
                        name: item_struct.ident.to_string(),
                        home: module_id,
                        kind: ThingKind::Struct,
                        fields,
                        has_working_self_method: false,
                        mut_field_getters: BTreeMap::new(),
                    });
                    self.modules[module_id.0]
                        .items_by_name
                        .insert(item_struct.ident.to_string(), thing_id);
                }
                syn::Item::Enum(item_enum) if !is_test_only(&item_enum.attrs) => {
                    let thing_id = self.add_thing(Thing {
                        name: item_enum.ident.to_string(),
                        home: module_id,
                        kind: ThingKind::Other,
                        fields: Vec::new(),
                        has_working_self_method: false,
                        mut_field_getters: BTreeMap::new(),
                    });
                    self.modules[module_id.0]
                        .items_by_name
                        .insert(item_enum.ident.to_string(), thing_id);
                }
                syn::Item::Union(item_union) if !is_test_only(&item_union.attrs) => {
                    let thing_id = self.add_thing(Thing {
                        name: item_union.ident.to_string(),
                        home: module_id,
                        kind: ThingKind::Other,
                        fields: Vec::new(),
                        has_working_self_method: false,
                        mut_field_getters: BTreeMap::new(),
                    });
                    self.modules[module_id.0]
                        .items_by_name
                        .insert(item_union.ident.to_string(), thing_id);
                }
                syn::Item::Trait(item_trait) if !is_test_only(&item_trait.attrs) => {
                    let thing_id = self.add_thing(Thing {
                        name: item_trait.ident.to_string(),
                        home: module_id,
                        kind: ThingKind::Other,
                        fields: Vec::new(),
                        has_working_self_method: false,
                        mut_field_getters: BTreeMap::new(),
                    });
                    self.modules[module_id.0]
                        .items_by_name
                        .insert(item_trait.ident.to_string(), thing_id);
                }
                syn::Item::Type(item_type) if !is_test_only(&item_type.attrs) => {
                    let thing_id = self.add_thing(Thing {
                        name: item_type.ident.to_string(),
                        home: module_id,
                        kind: ThingKind::Other,
                        fields: Vec::new(),
                        has_working_self_method: false,
                        mut_field_getters: BTreeMap::new(),
                    });
                    self.modules[module_id.0]
                        .items_by_name
                        .insert(item_type.ident.to_string(), thing_id);
                }
                syn::Item::Fn(item_fn) if !is_test_only(&item_fn.attrs) => {
                    let thing_id = self.add_thing(Thing {
                        name: item_fn.sig.ident.to_string(),
                        home: module_id,
                        kind: ThingKind::Other,
                        fields: Vec::new(),
                        has_working_self_method: false,
                        mut_field_getters: BTreeMap::new(),
                    });
                    self.modules[module_id.0]
                        .items_by_name
                        .insert(item_fn.sig.ident.to_string(), thing_id);
                    self.working_fns.push(WorkingFn {
                        home: module_id,
                        visibility: visibility_scope(&item_fn.vis),
                        is_wrapper: is_delegation_wrapper(&item_fn.block),
                    });
                }
                syn::Item::Const(item_const) if !is_test_only(&item_const.attrs) => {
                    let thing_id = self.add_thing(Thing {
                        name: item_const.ident.to_string(),
                        home: module_id,
                        kind: ThingKind::Other,
                        fields: Vec::new(),
                        has_working_self_method: false,
                        mut_field_getters: BTreeMap::new(),
                    });
                    self.modules[module_id.0]
                        .items_by_name
                        .insert(item_const.ident.to_string(), thing_id);
                }
                syn::Item::Static(item_static) if !is_test_only(&item_static.attrs) => {
                    let thing_id = self.add_thing(Thing {
                        name: item_static.ident.to_string(),
                        home: module_id,
                        kind: ThingKind::Other,
                        fields: Vec::new(),
                        has_working_self_method: false,
                        mut_field_getters: BTreeMap::new(),
                    });
                    self.modules[module_id.0]
                        .items_by_name
                        .insert(item_static.ident.to_string(), thing_id);
                }
                syn::Item::Use(item_use) if !is_test_only(&item_use.attrs) => {
                    let is_reexport = !matches!(item_use.vis, syn::Visibility::Inherited);
                    let mut prefix = Vec::new();
                    self.collect_use_tree(
                        module_id,
                        file_index,
                        &item_use.tree,
                        &mut prefix,
                        is_reexport,
                    );
                }
                _ => {}
            }
        }
    }

    fn collect_use_tree(
        &mut self,
        module_id: ModuleId,
        file_index: usize,
        tree: &syn::UseTree,
        prefix: &mut Vec<String>,
        is_reexport: bool,
    ) {
        match tree {
            syn::UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.collect_use_tree(module_id, file_index, &path.tree, prefix, is_reexport);
                prefix.pop();
            }
            syn::UseTree::Name(name) => {
                let ident = name.ident.to_string();
                let mut full = prefix.clone();
                let alias = if ident == "self" {
                    full.last().cloned().unwrap_or_default()
                } else {
                    full.push(ident.clone());
                    ident
                };
                if !alias.is_empty() {
                    let start = name.ident.span().start();
                    let target = ImportTarget {
                        segments: full,
                        file_index,
                        line: start.line,
                        column: start.column + 1,
                    };
                    if is_reexport {
                        self.modules[module_id.0]
                            .reexports
                            .insert(alias.clone(), target.clone());
                    }
                    self.modules[module_id.0].imports.insert(alias, target);
                }
            }
            syn::UseTree::Rename(rename) => {
                let ident = rename.ident.to_string();
                let alias = rename.rename.to_string();
                if alias != "_" {
                    let mut full = prefix.clone();
                    if ident != "self" {
                        full.push(ident);
                    }
                    let start = rename.ident.span().start();
                    let target = ImportTarget {
                        segments: full,
                        file_index,
                        line: start.line,
                        column: start.column + 1,
                    };
                    if is_reexport {
                        self.modules[module_id.0]
                            .reexports
                            .insert(alias.clone(), target.clone());
                    }
                    self.modules[module_id.0].imports.insert(alias, target);
                }
            }
            syn::UseTree::Glob(glob) => {
                if !prefix.is_empty() {
                    let start = glob.star_token.span().start();
                    self.modules[module_id.0].glob_targets.push(GlobImport {
                        segments: prefix.clone(),
                        file_index,
                        line: start.line,
                        column: start.column + 1,
                    });
                }
            }
            syn::UseTree::Group(group) => {
                for item in &group.items {
                    self.collect_use_tree(module_id, file_index, item, prefix, is_reexport);
                }
            }
        }
    }

    fn index_impl_metadata(&mut self, module_id: ModuleId, items: &[syn::Item]) {
        for item in items {
            let syn::Item::Impl(item_impl) = item else {
                continue;
            };
            if is_test_only(&item_impl.attrs) || item_impl.trait_.is_some() {
                continue;
            }
            let Some(owner_id) = self.resolve_type_thing(module_id, &item_impl.self_ty) else {
                continue;
            };
            let owner_home = self.things[owner_id.0].home;
            let is_struct = self.things[owner_id.0].kind == ThingKind::Struct;
            let valid_fields: HashSet<String> = self.things[owner_id.0]
                .fields
                .iter()
                .filter(|field| !field.holds_nothing)
                .map(|field| field.name.clone())
                .collect();

            for impl_item in &item_impl.items {
                let syn::ImplItem::Fn(method) = impl_item else {
                    continue;
                };
                if is_test_only(&method.attrs) {
                    continue;
                }
                self.working_fns.push(WorkingFn {
                    home: owner_home,
                    visibility: visibility_scope(&method.vis),
                    is_wrapper: is_delegation_wrapper(&method.block),
                });

                if !is_struct || !has_self_receiver(&method.sig) {
                    continue;
                }

                if let Some(leaked_field) = extract_mut_self_field_getter(&method.block) {
                    if valid_fields.contains(&leaked_field) {
                        self.things[owner_id.0]
                            .mut_field_getters
                            .insert(method.sig.ident.to_string(), leaked_field);
                        continue;
                    }
                }

                if body_touches_self_field(&method.block, &valid_fields) {
                    self.things[owner_id.0].has_working_self_method = true;
                }
            }
        }
    }

    fn collect_body_references(
        &mut self,
        module_id: ModuleId,
        file_index: usize,
        items: &[syn::Item],
    ) {
        let imports: Vec<(String, ImportTarget)> = self.modules[module_id.0]
            .imports
            .iter()
            .map(|(alias, target)| (alias.clone(), target.clone()))
            .collect();
        for (_alias, target) in imports {
            if let Some((target_module, target_thing)) =
                self.resolve_segments(module_id, &target.segments, 0)
            {
                let symbol = target.segments.join("::");
                self.references.push(Reference {
                    from_module: module_id,
                    from_thing: None,
                    target_module,
                    target_thing,
                    symbol,
                    file_index: target.file_index,
                    line: target.line,
                    column: target.column,
                });
            }
        }

        let globs = self.modules[module_id.0].glob_targets.clone();
        for glob in globs {
            if let Some((target_module, target_thing)) =
                self.resolve_segments(module_id, &glob.segments, 0)
            {
                let symbol = format!("{}::*", glob.segments.join("::"));
                self.references.push(Reference {
                    from_module: module_id,
                    from_thing: None,
                    target_module,
                    target_thing,
                    symbol,
                    file_index: glob.file_index,
                    line: glob.line,
                    column: glob.column,
                });
            }
        }

        let mut collector = ReferenceCollector {
            model: self,
            module_id,
            file_index,
            current_thing: None,
            locals: Vec::new(),
        };

        for item in items {
            collector.visit_top_item(item);
        }
    }

    fn add_thing(&mut self, thing: Thing) -> ThingId {
        let id = ThingId(self.things.len());
        self.things.push(thing);
        id
    }

    pub(super) fn resolve_type_thing(
        &self,
        module_id: ModuleId,
        ty: &syn::Type,
    ) -> Option<ThingId> {
        let segments = extract_type_path_segments(ty)?;
        let (_, thing) = self.resolve_segments(module_id, &segments, 0)?;
        thing
    }

    pub(super) fn resolve_segments(
        &self,
        module_id: ModuleId,
        segments: &[String],
        depth: usize,
    ) -> Option<(ModuleId, Option<ThingId>)> {
        if segments.is_empty() || depth > 8 {
            return None;
        }
        let first = segments[0].as_str();
        if first == "crate" {
            return self.walk_from_module(ModuleId(0), &segments[1..], depth + 1);
        }
        if first == "self" {
            return self.walk_from_module(module_id, &segments[1..], depth + 1);
        }
        if first == "super" {
            let mut current = module_id;
            let mut rest = segments;
            while let Some((head, tail)) = rest.split_first() {
                if head == "super" {
                    current = self.modules[current.0].parent?;
                    rest = tail;
                } else {
                    break;
                }
            }
            return self.walk_from_module(current, rest, depth + 1);
        }

        if let Some(import) = self.modules[module_id.0].imports.get(first) {
            let mut expanded = import.segments.clone();
            expanded.extend_from_slice(&segments[1..]);
            return self.resolve_segments(module_id, &expanded, depth + 1);
        }

        if let Some(&child_id) = self.modules[module_id.0].child_by_name.get(first) {
            return self.walk_from_module(child_id, &segments[1..], depth + 1);
        }

        if let Some(&thing_id) = self.modules[module_id.0].items_by_name.get(first) {
            return Some((module_id, Some(thing_id)));
        }

        None
    }

    fn walk_from_module(
        &self,
        mut current: ModuleId,
        mut rest: &[String],
        depth: usize,
    ) -> Option<(ModuleId, Option<ThingId>)> {
        if depth > 8 {
            return None;
        }
        while let Some((head, tail)) = rest.split_first() {
            if let Some(&child) = self.modules[current.0].child_by_name.get(head) {
                current = child;
                rest = tail;
                continue;
            }
            if let Some(&thing_id) = self.modules[current.0].items_by_name.get(head) {
                return Some((current, Some(thing_id)));
            }
            if let Some(reexport) = self.modules[current.0].reexports.get(head) {
                let mut expanded = reexport.segments.clone();
                expanded.extend_from_slice(tail);
                return self.resolve_segments(current, &expanded, depth + 1);
            }
            // Known module reached with a trailing associated item or unresolved symbol.
            return Some((current, None));
        }
        Some((current, None))
    }

    pub(super) fn is_ancestor(&self, ancestor: ModuleId, mut descendant: ModuleId) -> bool {
        while let Some(parent) = self.modules[descendant.0].parent {
            if parent == ancestor {
                return true;
            }
            descendant = parent;
        }
        false
    }

    pub(super) fn sibling_pair(
        &self,
        from: ModuleId,
        to: ModuleId,
    ) -> Option<(ModuleId, ModuleId, ModuleId)> {
        if from == to || self.is_ancestor(from, to) || self.is_ancestor(to, from) {
            return None;
        }
        let from_chain = self.ancestor_chain(from);
        let to_chain = self.ancestor_chain(to);
        let mut common_depth = 0;
        while common_depth < from_chain.len()
            && common_depth < to_chain.len()
            && from_chain[common_depth] == to_chain[common_depth]
        {
            common_depth += 1;
        }
        if common_depth == 0 || common_depth >= from_chain.len() || common_depth >= to_chain.len() {
            return None;
        }
        Some((
            from_chain[common_depth - 1],
            from_chain[common_depth],
            to_chain[common_depth],
        ))
    }

    fn ancestor_chain(&self, mut module: ModuleId) -> Vec<ModuleId> {
        let mut chain = vec![module];
        while let Some(parent) = self.modules[module.0].parent {
            chain.push(parent);
            module = parent;
        }
        chain.reverse();
        chain
    }

    pub(super) fn thing_display(&self, thing_id: ThingId) -> String {
        let thing = &self.things[thing_id.0];
        let home = &self.modules[thing.home.0];
        if thing.home.0 == 0 {
            thing.name.clone()
        } else {
            format!("{}::{}", home.full_path, thing.name)
        }
    }
}

#[derive(Copy, Clone)]
struct LocalBinding {
    struct_id: Option<ThingId>,
    mutable: bool,
}

struct ReferenceCollector<'a> {
    model: &'a mut CrateModel,
    module_id: ModuleId,
    file_index: usize,
    current_thing: Option<ThingId>,
    locals: Vec<HashMap<String, LocalBinding>>,
}

impl<'a> ReferenceCollector<'a> {
    fn visit_top_item(&mut self, item: &syn::Item) {
        match item {
            syn::Item::Mod(_) | syn::Item::Use(_) => {}
            syn::Item::Struct(s) if !is_test_only(&s.attrs) => {
                let prev = self.current_thing;
                self.current_thing = self.model.modules[self.module_id.0]
                    .items_by_name
                    .get(&s.ident.to_string())
                    .copied();
                self.visit_item_struct(s);
                self.current_thing = prev;
            }
            syn::Item::Enum(e) if !is_test_only(&e.attrs) => {
                let prev = self.current_thing;
                self.current_thing = self.model.modules[self.module_id.0]
                    .items_by_name
                    .get(&e.ident.to_string())
                    .copied();
                self.visit_item_enum(e);
                self.current_thing = prev;
            }
            syn::Item::Union(u) if !is_test_only(&u.attrs) => {
                let prev = self.current_thing;
                self.current_thing = self.model.modules[self.module_id.0]
                    .items_by_name
                    .get(&u.ident.to_string())
                    .copied();
                self.visit_item_union(u);
                self.current_thing = prev;
            }
            syn::Item::Trait(t) if !is_test_only(&t.attrs) => {
                let prev = self.current_thing;
                self.current_thing = self.model.modules[self.module_id.0]
                    .items_by_name
                    .get(&t.ident.to_string())
                    .copied();
                self.visit_item_trait(t);
                self.current_thing = prev;
            }
            syn::Item::Type(t) if !is_test_only(&t.attrs) => {
                let prev = self.current_thing;
                self.current_thing = self.model.modules[self.module_id.0]
                    .items_by_name
                    .get(&t.ident.to_string())
                    .copied();
                self.visit_item_type(t);
                self.current_thing = prev;
            }
            syn::Item::Fn(f) if !is_test_only(&f.attrs) => {
                let prev = self.current_thing;
                self.current_thing = self.model.modules[self.module_id.0]
                    .items_by_name
                    .get(&f.sig.ident.to_string())
                    .copied();
                self.visit_function(&f.sig, &f.block, None);
                self.current_thing = prev;
            }
            syn::Item::Const(c) if !is_test_only(&c.attrs) => {
                let prev = self.current_thing;
                self.current_thing = self.model.modules[self.module_id.0]
                    .items_by_name
                    .get(&c.ident.to_string())
                    .copied();
                self.visit_item_const(c);
                self.current_thing = prev;
            }
            syn::Item::Static(s) if !is_test_only(&s.attrs) => {
                let prev = self.current_thing;
                self.current_thing = self.model.modules[self.module_id.0]
                    .items_by_name
                    .get(&s.ident.to_string())
                    .copied();
                self.visit_item_static(s);
                self.current_thing = prev;
            }
            syn::Item::Impl(item_impl) if !is_test_only(&item_impl.attrs) => {
                let owner_thing = self
                    .model
                    .resolve_type_thing(self.module_id, &item_impl.self_ty);
                let prev = self.current_thing;
                self.current_thing = owner_thing;
                self.visit_generics(&item_impl.generics);
                if let Some((trait_path, _)) = &item_impl.trait_ {
                    self.record_path_reference(trait_path, false);
                    visit::visit_path(self, trait_path);
                }
                self.visit_type(&item_impl.self_ty);
                for impl_item in &item_impl.items {
                    match impl_item {
                        syn::ImplItem::Fn(method) if !is_test_only(&method.attrs) => {
                            let self_struct = owner_thing
                                .filter(|id| self.model.things[id.0].kind == ThingKind::Struct);
                            self.visit_function(&method.sig, &method.block, self_struct);
                        }
                        syn::ImplItem::Const(c) if !is_test_only(&c.attrs) => {
                            self.visit_impl_item_const(c);
                        }
                        syn::ImplItem::Type(t) if !is_test_only(&t.attrs) => {
                            self.visit_impl_item_type(t);
                        }
                        _ => {}
                    }
                }
                self.current_thing = prev;
            }
            _ => {}
        }
    }

    fn visit_function(
        &mut self,
        sig: &syn::Signature,
        block: &syn::Block,
        self_struct: Option<ThingId>,
    ) {
        self.visit_signature(sig);
        self.push_scope();
        if let Some(struct_id) = self_struct {
            if has_self_receiver(sig) {
                self.bind_local(
                    "self".to_owned(),
                    LocalBinding {
                        struct_id: Some(struct_id),
                        mutable: receiver_is_mutable(sig),
                    },
                );
            }
        }
        for input in &sig.inputs {
            if let syn::FnArg::Typed(pat_type) = input {
                let resolved_struct = self.resolve_struct_type(&pat_type.ty);
                let type_mut = type_is_mut_ref(&pat_type.ty);
                self.bind_pattern(&pat_type.pat, resolved_struct, type_mut);
            }
        }
        self.visit_block(block);
        self.pop_scope();
    }

    fn push_scope(&mut self) {
        self.locals.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.locals.pop();
    }

    fn bind_local(&mut self, name: String, binding: LocalBinding) {
        if let Some(scope) = self.locals.last_mut() {
            scope.insert(name, binding);
        }
    }

    fn is_local_shadowed(&self, name: &str) -> bool {
        self.locals
            .iter()
            .rev()
            .any(|scope| scope.contains_key(name))
    }

    fn lookup_local_binding(&self, name: &str) -> Option<LocalBinding> {
        for scope in self.locals.iter().rev() {
            if let Some(entry) = scope.get(name) {
                return Some(*entry);
            }
        }
        None
    }

    fn resolve_struct_type(&self, ty: &syn::Type) -> Option<ThingId> {
        let thing_id = self.model.resolve_type_thing(self.module_id, ty)?;
        (self.model.things[thing_id.0].kind == ThingKind::Struct).then_some(thing_id)
    }

    fn bind_pattern(&mut self, pat: &syn::Pat, known_struct: Option<ThingId>, type_mut: bool) {
        match pat {
            syn::Pat::Ident(pat_ident) => {
                self.bind_local(
                    pat_ident.ident.to_string(),
                    LocalBinding {
                        struct_id: known_struct,
                        mutable: type_mut || pat_ident.mutability.is_some(),
                    },
                );
                if let Some((_, subpat)) = &pat_ident.subpat {
                    self.bind_pattern(subpat, known_struct, type_mut);
                }
            }
            syn::Pat::Type(pat_type) => {
                let annotated = self.resolve_struct_type(&pat_type.ty).or(known_struct);
                let mutable = type_mut || type_is_mut_ref(&pat_type.ty);
                self.bind_pattern(&pat_type.pat, annotated, mutable);
            }
            syn::Pat::Reference(pat_ref) => self.bind_pattern(
                &pat_ref.pat,
                known_struct,
                type_mut || pat_ref.mutability.is_some(),
            ),
            syn::Pat::Paren(pat_paren) => self.bind_pattern(&pat_paren.pat, known_struct, type_mut),
            syn::Pat::Tuple(tuple) => {
                for elem in &tuple.elems {
                    self.bind_pattern(elem, None, false);
                }
            }
            syn::Pat::TupleStruct(ts) => {
                for elem in &ts.elems {
                    self.bind_pattern(elem, None, false);
                }
            }
            syn::Pat::Struct(ps) => {
                for field in &ps.fields {
                    self.bind_pattern(&field.pat, None, false);
                }
            }
            syn::Pat::Slice(slice) => {
                for elem in &slice.elems {
                    self.bind_pattern(elem, None, false);
                }
            }
            syn::Pat::Or(or_pat) => {
                for case in &or_pat.cases {
                    self.bind_pattern(case, known_struct, type_mut);
                }
            }
            _ => {}
        }
    }

    fn resolve_expr_struct(&self, expr: &syn::Expr) -> Option<ThingId> {
        self.resolve_expr_struct_binding(expr).map(|(id, _)| id)
    }

    fn resolve_expr_struct_binding(&self, expr: &syn::Expr) -> Option<(ThingId, bool)> {
        match unwrap_expr(expr) {
            syn::Expr::Path(expr_path) => {
                if expr_path.qself.is_none() && expr_path.path.segments.len() == 1 {
                    let ident = expr_path.path.segments[0].ident.to_string();
                    let binding = self.lookup_local_binding(&ident)?;
                    return binding.struct_id.map(|id| (id, binding.mutable));
                }
                None
            }
            syn::Expr::Reference(expr_ref) => {
                let (id, _) = self.resolve_expr_struct_binding(&expr_ref.expr)?;
                Some((id, expr_ref.mutability.is_some()))
            }
            syn::Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Deref(_)) => {
                self.resolve_expr_struct_binding(&unary.expr)
            }
            syn::Expr::Struct(expr_struct) => {
                let segments = path_segments(&expr_struct.path);
                let (_, thing_id) = self.model.resolve_segments(self.module_id, &segments, 0)?;
                let thing_id = thing_id?;
                (self.model.things[thing_id.0].kind == ThingKind::Struct)
                    .then_some((thing_id, true))
            }
            _ => None,
        }
    }

    fn record_path_reference(&mut self, path: &syn::Path, check_local_shadow: bool) {
        let segments = path_segments(path);
        if segments.is_empty() {
            return;
        }
        if check_local_shadow && segments.len() == 1 && self.is_local_shadowed(&segments[0]) {
            return;
        }
        let Some((target_module, target_thing)) =
            self.model.resolve_segments(self.module_id, &segments, 0)
        else {
            return;
        };
        let start = path.span().start();
        self.model.references.push(Reference {
            from_module: self.module_id,
            from_thing: self.current_thing,
            target_module,
            target_thing,
            symbol: segments.join("::"),
            file_index: self.file_index,
            line: start.line,
            column: start.column + 1,
        });
    }

    fn record_field_access(
        &mut self,
        owner: ThingId,
        field_name: String,
        leaks: bool,
        via_getter: Option<String>,
        span: Span,
    ) {
        let has_field = self.model.things[owner.0]
            .fields
            .iter()
            .any(|field| !field.holds_nothing && field.name == field_name);
        if !has_field {
            return;
        }
        let start = span.start();
        self.model.field_accesses.push(FieldAccess {
            owner,
            field: field_name,
            accessor_thing: self.current_thing,
            leaks,
            via_getter,
            file_index: self.file_index,
            line: start.line,
            column: start.column + 1,
        });
    }

    fn try_record_leaked_field_expr(&mut self, expr: &syn::Expr, span: Span) -> bool {
        let target = match unwrap_expr(expr) {
            syn::Expr::Index(index_expr) => unwrap_expr(&index_expr.expr),
            other => other,
        };
        let syn::Expr::Field(field_expr) = target else {
            return false;
        };
        let Some(owner) = self.resolve_expr_struct(&field_expr.base) else {
            return false;
        };
        let Some(field_name) = member_name(&field_expr.member) else {
            return false;
        };
        self.record_field_access(owner, field_name, true, None, span);
        self.visit_expr(&field_expr.base);
        if let syn::Expr::Index(index_expr) = unwrap_expr(expr) {
            self.visit_expr(&index_expr.index);
        }
        true
    }

    fn try_record_field_method_call(
        &mut self,
        receiver: &syn::Expr,
        method_name: &str,
        span: Span,
    ) -> bool {
        let syn::Expr::Field(field_expr) = unwrap_expr(receiver) else {
            return false;
        };
        let Some((owner, base_mutable)) = self.resolve_expr_struct_binding(&field_expr.base) else {
            return false;
        };
        let Some(field_name) = member_name(&field_expr.member) else {
            return false;
        };
        // Immutable &T bindings can only mutate a field via interior mutability.
        let leaks = is_interior_mutator(method_name)
            || (base_mutable && !is_read_only_field_method(method_name));
        self.record_field_access(owner, field_name, leaks, None, span);
        self.visit_expr(&field_expr.base);
        true
    }
}

impl<'ast> Visit<'ast> for ReferenceCollector<'_> {
    fn visit_item(&mut self, node: &'ast syn::Item) {
        if is_item_test_only(node) {
            return;
        }
        match node {
            syn::Item::Mod(_) => {}
            _ => visit::visit_item(self, node),
        }
    }

    fn visit_block(&mut self, node: &'ast syn::Block) {
        self.push_scope();
        for stmt in &node.stmts {
            self.visit_stmt(stmt);
        }
        self.pop_scope();
    }

    fn visit_local(&mut self, node: &'ast syn::Local) {
        let mut inferred_struct = None;
        let mut init_mut_ref = false;
        if let Some(init) = &node.init {
            if let Some((id, mutable)) = self.resolve_expr_struct_binding(&init.expr) {
                inferred_struct = Some(id);
                // Preserve `&mut` mutability when binding a mutable reference without `let mut`.
                init_mut_ref = matches!(unwrap_expr(&init.expr), syn::Expr::Reference(r) if r.mutability.is_some())
                    || (mutable && matches!(unwrap_expr(&init.expr), syn::Expr::Path(_)));
            }
            self.visit_expr(&init.expr);
            if let Some((_, diverge)) = &init.diverge {
                self.visit_expr(diverge);
            }
        }
        self.visit_pat(&node.pat);
        self.bind_pattern(&node.pat, inferred_struct, init_mut_ref);
    }

    fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
        self.visit_expr(&node.expr);
        self.push_scope();
        self.bind_pattern(&node.pat, None, false);
        self.visit_block(&node.body);
        self.pop_scope();
    }

    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        self.push_scope();
        for input in &node.inputs {
            self.visit_pat(input);
            self.bind_pattern(input, None, false);
        }
        self.visit_expr(&node.body);
        self.pop_scope();
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        self.push_scope();
        self.visit_pat(&node.pat);
        self.bind_pattern(&node.pat, None, false);
        self.visit_expr(&node.body);
        self.pop_scope();
    }

    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        if node.qself.is_none() {
            self.record_path_reference(&node.path, false);
        }
        visit::visit_type_path(self, node);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if node.qself.is_none() {
            self.record_path_reference(&node.path, true);
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        self.record_path_reference(&node.path, false);
        visit::visit_expr_struct(self, node);
    }

    fn visit_expr_assign(&mut self, node: &'ast syn::ExprAssign) {
        if !self.try_record_leaked_field_expr(&node.left, node.span()) {
            self.visit_expr(&node.left);
        }
        self.visit_expr(&node.right);
    }

    fn visit_expr_binary(&mut self, node: &'ast syn::ExprBinary) {
        let is_compound_assign = matches!(
            node.op,
            syn::BinOp::AddAssign(_)
                | syn::BinOp::SubAssign(_)
                | syn::BinOp::MulAssign(_)
                | syn::BinOp::DivAssign(_)
                | syn::BinOp::RemAssign(_)
                | syn::BinOp::BitXorAssign(_)
                | syn::BinOp::BitAndAssign(_)
                | syn::BinOp::BitOrAssign(_)
                | syn::BinOp::ShlAssign(_)
                | syn::BinOp::ShrAssign(_)
        );
        if is_compound_assign && self.try_record_leaked_field_expr(&node.left, node.span()) {
            self.visit_expr(&node.right);
            return;
        }
        visit::visit_expr_binary(self, node);
    }

    fn visit_expr_reference(&mut self, node: &'ast syn::ExprReference) {
        if node.mutability.is_some() && self.try_record_leaked_field_expr(&node.expr, node.span()) {
            return;
        }
        visit::visit_expr_reference(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let method_name = node.method.to_string();
        let mut handled_receiver =
            self.try_record_field_method_call(&node.receiver, &method_name, node.span());
        if !handled_receiver {
            if let Some(owner) = self.resolve_expr_struct(&node.receiver) {
                if let Some(leaked_field) = self.model.things[owner.0]
                    .mut_field_getters
                    .get(&method_name)
                    .cloned()
                {
                    self.record_field_access(
                        owner,
                        leaked_field,
                        true,
                        Some(method_name),
                        node.span(),
                    );
                    self.visit_expr(&node.receiver);
                    handled_receiver = true;
                }
            }
        }
        if !handled_receiver {
            self.visit_expr(&node.receiver);
        }
        for arg in &node.args {
            self.visit_expr(arg);
        }
    }

    fn visit_expr_index(&mut self, node: &'ast syn::ExprIndex) {
        self.visit_expr(&node.expr);
        self.visit_expr(&node.index);
    }

    fn visit_expr_field(&mut self, node: &'ast syn::ExprField) {
        if let Some(owner) = self.resolve_expr_struct(&node.base) {
            if let Some(field_name) = member_name(&node.member) {
                self.record_field_access(owner, field_name, false, None, node.span());
            }
        }
        visit::visit_expr_field(self, node);
    }
}

pub(super) fn tarjan_sccs(
    node_count: usize,
    edges: &BTreeMap<usize, BTreeSet<usize>>,
) -> Vec<Vec<usize>> {
    struct Frame {
        node: usize,
        neighbors: Vec<usize>,
        next_neighbor: usize,
    }

    let mut next_index = 0usize;
    let mut indices = vec![None; node_count];
    let mut lowlink = vec![0usize; node_count];
    let mut on_stack = vec![false; node_count];
    let mut tarjan_stack = Vec::new();
    let mut sccs = Vec::new();

    for start in 0..node_count {
        if indices[start].is_some() {
            continue;
        }
        let mut call_stack = vec![Frame {
            node: start,
            neighbors: edges
                .get(&start)
                .map(|set| set.iter().copied().collect())
                .unwrap_or_default(),
            next_neighbor: 0,
        }];
        indices[start] = Some(next_index);
        lowlink[start] = next_index;
        next_index += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;

        while let Some(frame) = call_stack.last_mut() {
            let current = frame.node;
            if frame.next_neighbor < frame.neighbors.len() {
                let neighbor = frame.neighbors[frame.next_neighbor];
                frame.next_neighbor += 1;
                if indices[neighbor].is_none() {
                    indices[neighbor] = Some(next_index);
                    lowlink[neighbor] = next_index;
                    next_index += 1;
                    tarjan_stack.push(neighbor);
                    on_stack[neighbor] = true;
                    call_stack.push(Frame {
                        node: neighbor,
                        neighbors: edges
                            .get(&neighbor)
                            .map(|set| set.iter().copied().collect())
                            .unwrap_or_default(),
                        next_neighbor: 0,
                    });
                } else if on_stack[neighbor] {
                    lowlink[current] = lowlink[current].min(indices[neighbor].unwrap_or(0));
                }
            } else {
                let Some(finished) = call_stack.pop() else {
                    break;
                };
                if let Some(parent) = call_stack.last() {
                    lowlink[parent.node] = lowlink[parent.node].min(lowlink[finished.node]);
                }
                if lowlink[finished.node] == indices[finished.node].unwrap_or(usize::MAX) {
                    let mut component = Vec::new();
                    while let Some(member) = tarjan_stack.pop() {
                        on_stack[member] = false;
                        component.push(member);
                        if member == finished.node {
                            break;
                        }
                    }
                    if component.len() >= 2 {
                        component.sort_unstable();
                        sccs.push(component);
                    }
                }
            }
        }
    }

    sccs.sort();
    sccs
}

pub(super) fn shortest_cycle(
    members: &[usize],
    edges: &BTreeMap<usize, BTreeSet<usize>>,
) -> Option<Vec<usize>> {
    shortest_cycle_starting_with(members, edges, |_, _| true)
}

pub(super) fn shortest_cycle_starting_with<F>(
    members: &[usize],
    edges: &BTreeMap<usize, BTreeSet<usize>>,
    allow_first_edge: F,
) -> Option<Vec<usize>>
where
    F: Fn(usize, usize) -> bool,
{
    let member_set: HashSet<usize> = members.iter().copied().collect();
    let mut best: Option<Vec<usize>> = None;

    for &start in members {
        let Some(first_hops) = edges.get(&start) else {
            continue;
        };
        for &first_hop in first_hops {
            if first_hop == start
                || !member_set.contains(&first_hop)
                || !allow_first_edge(start, first_hop)
            {
                continue;
            }
            let mut queue = VecDeque::new();
            let mut prev: HashMap<usize, usize> = HashMap::new();
            queue.push_back(first_hop);
            prev.insert(first_hop, start);

            while let Some(current) = queue.pop_front() {
                let Some(nexts) = edges.get(&current) else {
                    continue;
                };
                if nexts.contains(&start) {
                    let mut path = vec![start];
                    let mut cursor = current;
                    let mut reversed = Vec::new();
                    while cursor != start {
                        reversed.push(cursor);
                        cursor = prev[&cursor];
                    }
                    reversed.reverse();
                    path.extend(reversed);
                    path.push(start);
                    let better = match &best {
                        None => true,
                        Some(existing) => {
                            path.len() < existing.len()
                                || (path.len() == existing.len() && path < *existing)
                        }
                    };
                    if better {
                        best = Some(path);
                    }
                    break;
                }
                for &next in nexts {
                    if member_set.contains(&next) && !prev.contains_key(&next) {
                        prev.insert(next, current);
                        queue.push_back(next);
                    }
                }
            }
        }
    }

    best
}

fn root_module_name(path: &Path) -> String {
    match path.file_stem().and_then(|stem| stem.to_str()) {
        Some("lib" | "main" | "mod") => "crate".to_owned(),
        Some(other) => other.to_owned(),
        None => "crate".to_owned(),
    }
}

fn module_search_dir(file_path: &Path, inline_prefix: &[String]) -> PathBuf {
    let parent = file_path.parent().unwrap_or_else(|| Path::new(""));
    let is_root = matches!(
        file_path.file_name().and_then(|name| name.to_str()),
        Some("lib.rs" | "main.rs" | "mod.rs")
    );
    let mut base = if is_root {
        parent.to_path_buf()
    } else {
        parent.join(file_path.file_stem().unwrap_or_default())
    };
    for segment in inline_prefix {
        base = base.join(segment);
    }
    base
}

fn resolve_external_mod_file(
    declaring_file: &Path,
    search_dir: &Path,
    mod_name: &str,
    attrs: &[syn::Attribute],
    by_canonical: &HashMap<PathBuf, usize>,
) -> Option<usize> {
    if let Some(custom_path) = explicit_path_attr(attrs) {
        let base_dir = declaring_file.parent().unwrap_or_else(|| Path::new(""));
        for base in [base_dir, search_dir] {
            let candidate = base.join(&custom_path);
            if let Ok(canonical) = std::fs::canonicalize(&candidate) {
                if let Some(&index) = by_canonical.get(&canonical) {
                    return Some(index);
                }
            }
        }
        return None;
    }

    for candidate in [
        search_dir.join(format!("{mod_name}.rs")),
        search_dir.join(mod_name).join("mod.rs"),
    ] {
        if let Ok(canonical) = std::fs::canonicalize(&candidate) {
            if let Some(&index) = by_canonical.get(&canonical) {
                return Some(index);
            }
        }
    }
    None
}

fn explicit_path_attr(attrs: &[syn::Attribute]) -> Option<String> {
    for attr in attrs {
        if !attr.path().is_ident("path") {
            continue;
        }
        if let syn::Meta::NameValue(name_value) = &attr.meta {
            if let syn::Expr::Lit(expr_lit) = &name_value.value {
                if let syn::Lit::Str(lit_str) = &expr_lit.lit {
                    return Some(lit_str.value());
                }
            }
        }
    }
    None
}

fn visibility_scope(vis: &syn::Visibility) -> VisibilityScope {
    match vis {
        syn::Visibility::Public(_) => VisibilityScope::Public,
        syn::Visibility::Restricted(_) => VisibilityScope::CrateOrSuper,
        syn::Visibility::Inherited => VisibilityScope::Private,
    }
}

fn is_test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if attr.path().is_ident("test") {
            return true;
        }
        let last = attr.path().segments.last().map(|seg| seg.ident.to_string());
        if last.as_deref() == Some("test") {
            return true;
        }
        if attr.path().is_ident("cfg") {
            let mut mentions_test = false;
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("test") {
                    mentions_test = true;
                } else if meta.path.is_ident("all") || meta.path.is_ident("any") {
                    let _ = meta.parse_nested_meta(|nested| {
                        if nested.path.is_ident("test") {
                            mentions_test = true;
                        }
                        Ok(())
                    });
                }
                Ok(())
            });
            return mentions_test;
        }
        false
    })
}

fn is_item_test_only(item: &syn::Item) -> bool {
    let attrs = match item {
        syn::Item::Const(i) => &i.attrs,
        syn::Item::Enum(i) => &i.attrs,
        syn::Item::ExternCrate(i) => &i.attrs,
        syn::Item::Fn(i) => &i.attrs,
        syn::Item::ForeignMod(i) => &i.attrs,
        syn::Item::Impl(i) => &i.attrs,
        syn::Item::Macro(i) => &i.attrs,
        syn::Item::Mod(i) => &i.attrs,
        syn::Item::Static(i) => &i.attrs,
        syn::Item::Struct(i) => &i.attrs,
        syn::Item::Trait(i) => &i.attrs,
        syn::Item::TraitAlias(i) => &i.attrs,
        syn::Item::Type(i) => &i.attrs,
        syn::Item::Union(i) => &i.attrs,
        syn::Item::Use(i) => &i.attrs,
        _ => return false,
    };
    is_test_only(attrs)
}

fn collect_struct_fields(fields: &syn::Fields) -> Vec<FieldInfo> {
    let mut out = Vec::new();
    match fields {
        syn::Fields::Named(named) => {
            for field in &named.named {
                if let Some(ident) = &field.ident {
                    out.push(FieldInfo {
                        name: ident.to_string(),
                        holds_nothing: is_phantom_data(&field.ty),
                    });
                }
            }
        }
        syn::Fields::Unnamed(unnamed) => {
            for (index, field) in unnamed.unnamed.iter().enumerate() {
                out.push(FieldInfo {
                    name: index.to_string(),
                    holds_nothing: is_phantom_data(&field.ty),
                });
            }
        }
        syn::Fields::Unit => {}
    }
    out
}

fn is_phantom_data(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Path(type_path) => type_path
            .path
            .segments
            .last()
            .is_some_and(|seg| seg.ident == "PhantomData"),
        syn::Type::Paren(paren) => is_phantom_data(&paren.elem),
        syn::Type::Group(group) => is_phantom_data(&group.elem),
        _ => false,
    }
}

fn extract_type_path_segments(ty: &syn::Type) -> Option<Vec<String>> {
    match ty {
        syn::Type::Path(type_path) if type_path.qself.is_none() => {
            // Unwrap common smart-pointer wrappers (Box<T>, Arc<T>, Rc<T>) to their inner type.
            if let Some(last) = type_path.path.segments.last() {
                let ident = last.ident.to_string();
                if matches!(ident.as_str(), "Box" | "Arc" | "Rc") {
                    if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
                        if let Some(syn::GenericArgument::Type(inner)) = args.args.first() {
                            if let Some(inner_segs) = extract_type_path_segments(inner) {
                                return Some(inner_segs);
                            }
                        }
                    }
                }
            }
            Some(path_segments(&type_path.path))
        }
        syn::Type::Reference(reference) => extract_type_path_segments(&reference.elem),
        syn::Type::Paren(paren) => extract_type_path_segments(&paren.elem),
        syn::Type::Group(group) => extract_type_path_segments(&group.elem),
        _ => None,
    }
}

fn path_segments(path: &syn::Path) -> Vec<String> {
    path.segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect()
}

fn unwrap_expr(mut expr: &syn::Expr) -> &syn::Expr {
    loop {
        match expr {
            syn::Expr::Paren(paren) => expr = &paren.expr,
            syn::Expr::Group(group) => expr = &group.expr,
            _ => return expr,
        }
    }
}

fn member_name(member: &syn::Member) -> Option<String> {
    match member {
        syn::Member::Named(ident) => Some(ident.to_string()),
        syn::Member::Unnamed(index) => Some(index.index.to_string()),
    }
}

fn has_self_receiver(sig: &syn::Signature) -> bool {
    sig.inputs
        .first()
        .is_some_and(|arg| matches!(arg, syn::FnArg::Receiver(_)))
}

fn extract_mut_self_field_getter(block: &syn::Block) -> Option<String> {
    if block.stmts.len() != 1 {
        return None;
    }
    let expr = match &block.stmts[0] {
        syn::Stmt::Expr(expr, None) => expr,
        syn::Stmt::Expr(syn::Expr::Return(ret), _) => ret.expr.as_deref()?,
        _ => return None,
    };
    let syn::Expr::Reference(expr_ref) = unwrap_expr(expr) else {
        return None;
    };
    expr_ref.mutability?;
    let syn::Expr::Field(field_expr) = unwrap_expr(&expr_ref.expr) else {
        return None;
    };
    if !is_self_expr(&field_expr.base) {
        return None;
    }
    member_name(&field_expr.member)
}

fn is_self_expr(expr: &syn::Expr) -> bool {
    match unwrap_expr(expr) {
        syn::Expr::Path(path) => path.qself.is_none() && path.path.is_ident("self"),
        syn::Expr::Reference(expr_ref) => is_self_expr(&expr_ref.expr),
        syn::Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Deref(_)) => {
            is_self_expr(&unary.expr)
        }
        _ => false,
    }
}

fn body_touches_self_field(block: &syn::Block, valid_fields: &HashSet<String>) -> bool {
    struct SelfFieldFinder<'a> {
        valid_fields: &'a HashSet<String>,
        found: bool,
    }
    impl<'ast> Visit<'ast> for SelfFieldFinder<'_> {
        fn visit_expr_field(&mut self, node: &'ast syn::ExprField) {
            if !self.found && is_self_expr(&node.base) {
                if let Some(name) = member_name(&node.member) {
                    if self.valid_fields.contains(&name) {
                        self.found = true;
                        return;
                    }
                }
            }
            visit::visit_expr_field(self, node);
        }
    }
    let mut finder = SelfFieldFinder {
        valid_fields,
        found: false,
    };
    finder.visit_block(block);
    finder.found
}

fn is_delegation_wrapper(block: &syn::Block) -> bool {
    if block.stmts.len() != 1 {
        return false;
    }
    let expr = match &block.stmts[0] {
        syn::Stmt::Expr(expr, None) => unwrap_expr(expr),
        syn::Stmt::Expr(syn::Expr::Return(ret), _) => match ret.expr.as_deref() {
            Some(inner) => unwrap_expr(inner),
            None => return false,
        },
        _ => return false,
    };
    match expr {
        syn::Expr::Call(call) => call.args.iter().all(is_trivial_forwarding_arg),
        syn::Expr::MethodCall(call) => {
            is_trivial_forwarding_arg(&call.receiver)
                && call.args.iter().all(is_trivial_forwarding_arg)
        }
        _ => false,
    }
}

fn is_trivial_forwarding_arg(expr: &syn::Expr) -> bool {
    match unwrap_expr(expr) {
        syn::Expr::Path(_) => true,
        syn::Expr::Field(field) => is_trivial_forwarding_arg(&field.base),
        syn::Expr::Reference(reference) => is_trivial_forwarding_arg(&reference.expr),
        syn::Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Deref(_)) => {
            is_trivial_forwarding_arg(&unary.expr)
        }
        _ => false,
    }
}

fn receiver_is_mutable(sig: &syn::Signature) -> bool {
    matches!(
        sig.inputs.first(),
        Some(syn::FnArg::Receiver(receiver)) if receiver.mutability.is_some()
    )
}

fn type_is_mut_ref(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Reference(reference) => reference.mutability.is_some(),
        syn::Type::Group(group) => type_is_mut_ref(&group.elem),
        syn::Type::Paren(paren) => type_is_mut_ref(&paren.elem),
        _ => false,
    }
}

fn is_interior_mutator(method: &str) -> bool {
    matches!(
        method,
        "borrow_mut"
            | "try_borrow_mut"
            | "lock"
            | "try_lock"
            | "write"
            | "try_write"
            | "set"
            | "replace"
            | "swap"
            | "store"
            | "fetch_add"
            | "fetch_sub"
            | "fetch_and"
            | "fetch_or"
            | "fetch_xor"
            | "fetch_max"
            | "fetch_min"
            | "compare_exchange"
            | "compare_exchange_weak"
    )
}

fn is_read_only_field_method(method: &str) -> bool {
    matches!(
        method,
        "as_bytes"
            | "as_deref"
            | "as_millis"
            | "as_nanos"
            | "as_path"
            | "as_ref"
            | "as_secs"
            | "as_secs_f64"
            | "as_slice"
            | "as_str"
            | "all"
            | "and_then"
            | "any"
            | "bytes"
            | "chars"
            | "clone"
            | "cloned"
            | "cmp"
            | "contains"
            | "contains_key"
            | "copied"
            | "count"
            | "display"
            | "ends_with"
            | "eq"
            | "find"
            | "first"
            | "fmt"
            | "get"
            | "hash"
            | "is_empty"
            | "is_err"
            | "is_none"
            | "is_none_or"
            | "is_ok"
            | "is_some"
            | "is_some_and"
            | "iter"
            | "keys"
            | "last"
            | "len"
            | "lines"
            | "map"
            | "max"
            | "min"
            | "ok_or"
            | "ok_or_else"
            | "position"
            | "powi"
            | "split"
            | "starts_with"
            | "to_owned"
            | "to_path_buf"
            | "to_string"
            | "to_vec"
            | "trim"
            | "unwrap_or"
            | "unwrap_or_default"
            | "unwrap_or_else"
            | "values"
    )
}
