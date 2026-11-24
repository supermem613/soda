mod model;
mod rules;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::Finding;

pub(crate) fn collect_findings(paths: &[String]) -> Result<Vec<Finding>, String> {
    let mut source_paths = Vec::new();
    for raw_path in paths {
        collect_rust_files(Path::new(raw_path), &mut source_paths)?;
    }
    source_paths.sort();
    source_paths.dedup();
    if source_paths.is_empty() {
        return Err("no Rust source files found".to_owned());
    }

    let mut parsed_files = Vec::with_capacity(source_paths.len());
    for path in source_paths {
        let display = path.display().to_string();
        let text =
            fs::read_to_string(&path).map_err(|error| format!("{display}: read error: {error}"))?;
        let syntax =
            syn::parse_file(&text).map_err(|error| format!("{display}: parse error: {error}"))?;
        let canonical = fs::canonicalize(&path)
            .map_err(|error| format!("{display}: canonicalize error: {error}"))?;
        let normalized = crate::normalized_path(&path);
        let lines = text.lines().count();
        parsed_files.push(model::ParsedFile {
            path,
            canonical,
            normalized,
            lines,
            syntax,
        });
    }

    let mut findings = rules::check_layout(&parsed_files);

    let mut covered_files = HashSet::new();
    let root_indices = crate_root_indices(&parsed_files);
    for root_index in root_indices {
        let crate_model = model::CrateModel::build(&parsed_files, root_index, &mut covered_files);
        findings.extend(rules::check_crate(&crate_model, &parsed_files));
    }

    for file_index in 0..parsed_files.len() {
        if covered_files.contains(&parsed_files[file_index].canonical) {
            continue;
        }
        let crate_model = model::CrateModel::build(&parsed_files, file_index, &mut covered_files);
        findings.extend(rules::check_crate(&crate_model, &parsed_files));
    }

    findings.sort_by(|left, right| {
        (
            &left.path,
            left.diagnostic.line,
            left.diagnostic.column,
            left.diagnostic.rule,
            left.diagnostic.message.as_ref(),
        )
            .cmp(&(
                &right.path,
                right.diagnostic.line,
                right.diagnostic.column,
                right.diagnostic.rule,
                right.diagnostic.message.as_ref(),
            ))
    });
    findings.dedup_by(|left, right| {
        left.path == right.path
            && left.diagnostic.line == right.diagnostic.line
            && left.diagnostic.column == right.diagnostic.column
            && left.diagnostic.rule == right.diagnostic.rule
            && left.diagnostic.message == right.diagnostic.message
    });

    Ok(findings)
}

fn crate_root_indices(files: &[model::ParsedFile]) -> Vec<usize> {
    let mut roots = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let is_root = matches!(
            file.path.file_name().and_then(|name| name.to_str()),
            Some("lib.rs" | "main.rs")
        );
        if is_root {
            roots.push(index);
        }
    }
    roots
}

fn collect_rust_files(path: &Path, sources: &mut Vec<PathBuf>) -> Result<(), String> {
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
        let entry_path = entry.path();
        let file_name = entry.file_name();
        let ignored = matches!(
            file_name.to_str(),
            Some(".git" | ".sd" | "target" | "node_modules")
        );
        if ignored {
            continue;
        }
        collect_rust_files(&entry_path, sources)?;
    }
    Ok(())
}
