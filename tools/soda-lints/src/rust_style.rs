use std::path::Path;

use proc_macro2::{Literal, Span, TokenStream, TokenTree};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use super::Diagnostic;

pub(super) fn lint(
    path: &Path,
    source: &str,
    syntax: &syn::File,
    in_test: bool,
) -> Vec<Diagnostic> {
    let in_test = in_test || super::test_sleep::test_attributes(&syntax.attrs);
    let mut diagnostics = Vec::new();
    diagnostics.extend(lint_no_prose_comments(source));

    lint_colocated_test_modules(&syntax.items, in_test, &mut diagnostics);

    if in_test {
        lint_test_file_name(path, &mut diagnostics);
    }

    let mut glob_visitor = PublicGlobVisitor {
        diagnostics: Vec::new(),
        publicly_reachable: true,
    };
    for item in &syntax.items {
        glob_visitor.visit_item(item);
    }
    diagnostics.extend(glob_visitor.diagnostics);

    let mut unit_visitor = UnitReturnVisitor {
        diagnostics: Vec::new(),
    };
    for item in &syntax.items {
        unit_visitor.visit_item(item);
    }
    diagnostics.extend(unit_visitor.diagnostics);

    diagnostics
}

fn direct_diagnostic(
    rule: &'static str,
    message: &'static str,
    line: usize,
    column: usize,
) -> Diagnostic {
    Diagnostic {
        rule,
        message: std::borrow::Cow::Borrowed(message),
        line,
        column,
    }
}

fn span_diagnostic(rule: &'static str, message: &'static str, span: Span) -> Diagnostic {
    let start = span.start();
    direct_diagnostic(rule, message, start.line, start.column + 1)
}

fn lint_no_prose_comments(source: &str) -> Vec<Diagnostic> {
    let line_starts: Vec<_> = std::iter::once(0)
        .chain(
            source
                .bytes()
                .enumerate()
                .filter_map(|(index, byte)| (byte == b'\n').then_some(index + 1)),
        )
        .collect();
    let mut protected = Vec::new();
    if let Ok(tokens) = source.parse::<TokenStream>() {
        collect_literal_ranges(source, &tokens, &line_starts, &mut protected);
    }
    protected.sort_by_key(|range| range.0);
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in protected {
        if let Some(last) = merged.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged.push((start, end));
    }

    let mut protected = merged.into_iter().peekable();
    let bytes = source.as_bytes();
    let mut diagnostics = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        while protected.peek().is_some_and(|(_, end)| *end <= index) {
            protected.next();
        }
        if let Some((start, end)) = protected.peek() {
            if *start <= index {
                index = *end;
                protected.next();
                continue;
            }
        }

        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'/') {
            let mut line_end = index + 2;
            while line_end < bytes.len() && bytes[line_end] != b'\n' {
                line_end += 1;
            }
            let comment = &source[index..line_end];
            let body = &source[index + 2..line_end];
            let is_doc = comment.starts_with("//!")
                || (comment.starts_with("///") && !comment.starts_with("////"));
            if !is_doc && !is_allowed_rationale_or_legal(body) {
                let (line, column) = byte_location(&line_starts, index);
                diagnostics.push(direct_diagnostic(
                    "no-prose-comments",
                    "Remove narration comments; keep rationale, documentation, and legal headers.",
                    line,
                    column,
                ));
            }
            index = line_end;
            continue;
        }

        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            let mut depth = 1usize;
            let mut cursor = index + 2;
            let mut end = bytes.len();
            while cursor + 1 < bytes.len() {
                if bytes[cursor] == b'/' && bytes[cursor + 1] == b'*' {
                    depth += 1;
                    cursor += 2;
                } else if bytes[cursor] == b'*' && bytes[cursor + 1] == b'/' {
                    depth -= 1;
                    cursor += 2;
                    if depth == 0 {
                        end = cursor;
                        break;
                    }
                } else {
                    cursor += 1;
                }
            }

            let body_start = index + 2;
            let body_end = if end >= index + 2 && bytes.get(end - 2..end) == Some(&b"*/"[..]) {
                end - 2
            } else {
                end
            };
            let body = &source[body_start..body_end.min(source.len())];
            let comment = &source[index..end];
            let is_doc = comment.starts_with("/*!")
                || (comment.starts_with("/**")
                    && !comment.starts_with("/***")
                    && comment != "/**/");
            if !is_doc && !is_allowed_rationale_or_legal(body) {
                let (line, column) = byte_location(&line_starts, index);
                diagnostics.push(direct_diagnostic(
                    "no-prose-comments",
                    "Remove narration comments; keep rationale, documentation, and legal headers.",
                    line,
                    column,
                ));
            }
            index = end;
            continue;
        }

        index += 1;
    }
    diagnostics
}

fn collect_literal_ranges(
    source: &str,
    tokens: &TokenStream,
    line_starts: &[usize],
    ranges: &mut Vec<(usize, usize)>,
) {
    fn visit_tokens(
        source: &str,
        tokens: &TokenStream,
        line_starts: &[usize],
        ranges: &mut Vec<(usize, usize)>,
    ) {
        for token in tokens.clone() {
            match token {
                TokenTree::Group(group) => {
                    visit_tokens(source, &group.stream(), line_starts, ranges)
                }
                TokenTree::Literal(literal) => {
                    collect_literal_range(source, &literal, line_starts, ranges)
                }
                _ => {}
            }
        }
    }
    visit_tokens(source, tokens, line_starts, ranges);
}

fn collect_literal_range(
    source: &str,
    literal: &Literal,
    line_starts: &[usize],
    ranges: &mut Vec<(usize, usize)>,
) {
    let span = literal.span();
    let start = span_location_offset(source, line_starts, span.start().line, span.start().column);
    let end = span_location_offset(source, line_starts, span.end().line, span.end().column);
    if start < end {
        ranges.push((start, end));
    }
}

fn span_location_offset(source: &str, line_starts: &[usize], line: usize, column: usize) -> usize {
    let line_index = line.saturating_sub(1);
    if let Some(line_start) = line_starts.get(line_index) {
        (*line_start + column).min(source.len())
    } else {
        source.len()
    }
}

fn byte_location(line_starts: &[usize], offset: usize) -> (usize, usize) {
    let line = line_starts.partition_point(|start| *start <= offset);
    (line, offset - line_starts[line - 1] + 1)
}

fn is_allowed_rationale_or_legal(text: &str) -> bool {
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("WHY:")
            || trimmed.starts_with("SAFETY:")
            || trimmed.starts_with("WARNING:")
            || trimmed.starts_with("INVARIANT:")
        {
            return true;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("spdx-license-identifier")
            || lower.contains("copyright")
            || lower.contains("permission is hereby granted")
        {
            return true;
        }
    }
    false
}

fn lint_colocated_test_modules(
    items: &[syn::Item],
    in_test: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    struct Modules<'a> {
        in_test: bool,
        diagnostics: &'a mut Vec<Diagnostic>,
    }
    impl<'ast> Visit<'ast> for Modules<'_> {
        fn visit_item(&mut self, item: &'ast syn::Item) {
            let attributes: &[syn::Attribute] = match item {
                syn::Item::Fn(item) => &item.attrs,
                syn::Item::Mod(item) => &item.attrs,
                syn::Item::Impl(item) => &item.attrs,
                syn::Item::Trait(item) => &item.attrs,
                syn::Item::Const(item) => &item.attrs,
                syn::Item::Static(item) => &item.attrs,
                _ => &[],
            };
            let previous = self.in_test;
            self.in_test |= super::test_sleep::test_attributes(attributes);
            visit::visit_item(self, item);
            self.in_test = previous;
        }

        fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
            let previous = self.in_test;
            self.in_test |= super::test_sleep::test_attributes(&item.attrs);
            visit::visit_impl_item_fn(self, item);
            self.in_test = previous;
        }

        fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
            let previous = self.in_test;
            self.in_test |= super::test_sleep::test_attributes(&item.attrs);
            visit::visit_trait_item_fn(self, item);
            self.in_test = previous;
        }

        fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
            if module.content.is_none() && self.in_test {
                if let Some(attribute) = module
                    .attrs
                    .iter()
                    .find(|attribute| attribute.path().is_ident("path"))
                {
                    if let Some(literal) = literal_path_attribute(attribute) {
                        if is_absolute_rust_path(&literal) || relative_rust_path_escapes(&literal) {
                            self.diagnostics.push(span_diagnostic(
                            "colocated-test-modules",
                            "Keep test-only modules and their literal paths near the subject module.",
                            attribute.span(),
                        ));
                        }
                    }
                }
            }

            visit::visit_item_mod(self, module);
        }
    }
    let mut visitor = Modules {
        in_test,
        diagnostics,
    };
    for item in items {
        visitor.visit_item(item);
    }
}

fn literal_path_attribute(attribute: &syn::Attribute) -> Option<String> {
    let syn::Meta::NameValue(value) = &attribute.meta else {
        return None;
    };
    let syn::Expr::Lit(value) = &value.value else {
        return None;
    };
    let syn::Lit::Str(value) = &value.lit else {
        return None;
    };
    Some(value.value())
}

fn is_absolute_rust_path(path: &str) -> bool {
    if std::path::Path::new(path).is_absolute() {
        return true;
    }
    let replaced = path.replace('\\', "/");
    replaced.starts_with('/')
        || replaced.as_bytes().get(1).is_some_and(|byte| *byte == b':')
            && replaced
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
}

fn relative_rust_path_escapes(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    let mut depth = 0usize;
    for component in normalized.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if depth == 0 {
                    return true;
                }
                depth -= 1;
            }
            _ => depth += 1,
        }
    }
    false
}

fn lint_test_file_name(path: &Path, diagnostics: &mut Vec<Diagnostic>) {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    if matches!(file_name, "main.rs" | "mod.rs") {
        return;
    }
    let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
        return;
    };
    let mut characters = stem.chars();
    let valid_first = characters
        .next()
        .is_some_and(|character| character == '_' || character.is_ascii_lowercase());
    let valid_rest = characters.all(|character| {
        character == '_' || character.is_ascii_digit() || character.is_ascii_lowercase()
    });
    if !valid_first || !valid_rest {
        diagnostics.push(direct_diagnostic(
            "rust-test-file-names",
            "Use lowercase snake_case Rust test filenames.",
            1,
            1,
        ));
    }
}

fn use_tree_has_glob(tree: &syn::UseTree) -> bool {
    match tree {
        syn::UseTree::Glob(_) => true,
        syn::UseTree::Group(group) => group.items.iter().any(use_tree_has_glob),
        syn::UseTree::Path(path) => use_tree_has_glob(&path.tree),
        syn::UseTree::Name(_) | syn::UseTree::Rename(_) => false,
    }
}

struct PublicGlobVisitor {
    diagnostics: Vec<Diagnostic>,
    publicly_reachable: bool,
}

impl<'ast> Visit<'ast> for PublicGlobVisitor {
    fn visit_block(&mut self, _block: &'ast syn::Block) {}

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        if self.publicly_reachable
            && matches!(item.vis, syn::Visibility::Public(_))
            && use_tree_has_glob(&item.tree)
        {
            self.diagnostics.push(span_diagnostic(
                "no-public-glob-reexports",
                "Export symbols explicitly instead of glob re-exporting.",
                item.span(),
            ));
        }
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let parent_reachable = self.publicly_reachable;
        if let Some((_, items)) = &module.content {
            self.publicly_reachable =
                parent_reachable && matches!(module.vis, syn::Visibility::Public(_));
            for item in items {
                self.visit_item(item);
            }
            self.publicly_reachable = parent_reachable;
        }
    }
}

fn has_explicit_empty_unit_return(signature: &syn::Signature) -> bool {
    let syn::ReturnType::Type(_, ty) = &signature.output else {
        return false;
    };
    matches!(ty.as_ref(), syn::Type::Tuple(tuple) if tuple.elems.is_empty())
}

struct UnitReturnVisitor {
    diagnostics: Vec<Diagnostic>,
}

impl<'ast> Visit<'ast> for UnitReturnVisitor {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if item.sig.abi.is_none() && has_explicit_empty_unit_return(&item.sig) {
            self.diagnostics.push(span_diagnostic(
                "no-explicit-unit-return",
                "Remove redundant explicit unit return types from implementations.",
                item.sig.span(),
            ));
        }
        visit::visit_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if item.sig.abi.is_none() && has_explicit_empty_unit_return(&item.sig) {
            self.diagnostics.push(span_diagnostic(
                "no-explicit-unit-return",
                "Remove redundant explicit unit return types from implementations.",
                item.sig.span(),
            ));
        }
        visit::visit_impl_item_fn(self, item);
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if item.default.is_some()
            && item.sig.abi.is_none()
            && has_explicit_empty_unit_return(&item.sig)
        {
            self.diagnostics.push(span_diagnostic(
                "no-explicit-unit-return",
                "Remove redundant explicit unit return types from implementations.",
                item.sig.span(),
            ));
        }
        visit::visit_trait_item_fn(self, item);
    }
}
