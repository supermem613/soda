use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::{Diagnostic, Finding};

use super::model::{
    shortest_cycle, shortest_cycle_starting_with, tarjan_sccs, CrateModel, FieldAccess, ModuleId,
    ParsedFile, Reference, ThingId, ThingKind, VisibilityScope,
};

// Measured on soda's 117 production Rust files across 7 directories on 2026-11-24:
// - Directories: 6 of 7 healthy directories hold 1..=7 Rust entries; `src/` alone holds 100.
// - File lines: p50 = 696, p75 = 1,657, p85 = 2,023, p90 = 2,500; 99 of 117 files <= 2,000.
// - Cognitive span: 7 items matches a single readable working set for tangles and shallow modules.
const MAX_DIRECTORY_MEMBERS: usize = 15;
const MAX_FILE_LINES: usize = 2_000;
const HELD_IN_MIND: usize = 7;

pub(super) fn check_layout(files: &[ParsedFile]) -> Vec<Finding> {
    let mut findings = Vec::new();

    for file in files {
        if file.lines > MAX_FILE_LINES {
            findings.push(Finding {
                path: file.normalized.clone(),
                diagnostic: Diagnostic {
                    rule: "long-file",
                    message: Cow::Owned(format!(
                        "file has {} lines, exceeding limit {MAX_FILE_LINES}",
                        file.lines
                    )),
                    line: 1,
                    column: 1,
                },
            });
        }
    }

    // Map each directory containing Rust files to its direct Rust files and child Rust directories,
    // plus its lexicographically first representative Rust file path for anchored output.
    let mut directories: BTreeMap<String, (BTreeSet<String>, String)> = BTreeMap::new();
    for file in files {
        let normalized = file.normalized.as_str();
        for (directory, member) in directory_holders(normalized) {
            let entry = directories
                .entry(directory.to_owned())
                .or_insert_with(|| (BTreeSet::new(), normalized.to_owned()));
            entry.0.insert(member.to_owned());
            if normalized < entry.1.as_str() {
                entry.1 = normalized.to_owned();
            }
        }
    }

    for (directory, (members, anchor_path)) in directories {
        if members.len() > MAX_DIRECTORY_MEMBERS {
            let label = if directory.is_empty() {
                ".".to_owned()
            } else {
                directory
            };
            findings.push(Finding {
                path: anchor_path,
                diagnostic: Diagnostic {
                    rule: "wide-directory",
                    message: Cow::Owned(format!(
                        "directory `{label}` has {} Rust entries, exceeding limit {MAX_DIRECTORY_MEMBERS}",
                        members.len()
                    )),
                    line: 1,
                    column: 1,
                },
            });
        }
    }

    findings
}

pub(super) fn check_crate(model: &CrateModel, files: &[ParsedFile]) -> Vec<Finding> {
    let mut findings = Vec::new();
    findings.extend(check_module_cycles(model, files));
    let tangle_of = compute_tangle_groups(model);
    findings.extend(check_tangles(model, files, &tangle_of));
    findings.extend(check_field_leaks(model, files, &tangle_of));
    findings.extend(check_shallow_modules(model, files));
    findings
}

fn check_module_cycles(model: &CrateModel, files: &[ParsedFile]) -> Vec<Finding> {
    let mut edges_by_parent: BTreeMap<ModuleId, BTreeMap<usize, BTreeSet<usize>>> = BTreeMap::new();
    let mut first_ref_by_edge: HashMap<(ModuleId, ModuleId), &Reference> = HashMap::new();

    for reference in &model.references {
        let Some((parent, from_sibling, to_sibling)) =
            model.sibling_pair(reference.from_module, reference.target_module)
        else {
            continue;
        };
        edges_by_parent
            .entry(parent)
            .or_default()
            .entry(from_sibling.0)
            .or_default()
            .insert(to_sibling.0);
        first_ref_by_edge
            .entry((from_sibling, to_sibling))
            .and_modify(|existing| {
                let candidate_key = (
                    &files[reference.file_index].normalized,
                    reference.line,
                    reference.column,
                );
                let existing_key = (
                    &files[existing.file_index].normalized,
                    existing.line,
                    existing.column,
                );
                if candidate_key < existing_key {
                    *existing = reference;
                }
            })
            .or_insert(reference);
    }

    let mut findings = Vec::new();
    for edges in edges_by_parent.values() {
        let sccs = tarjan_sccs(model.modules.len(), edges);
        for scc in sccs {
            let Some(witness) = shortest_cycle(&scc, edges) else {
                continue;
            };
            let witness_names: Vec<&str> = witness
                .iter()
                .map(|&id| model.modules[id].full_path.as_str())
                .collect();
            let first_edge = (ModuleId(witness[0]), ModuleId(witness[1]));
            let (path, line, column, symbol) = match first_ref_by_edge.get(&first_edge) {
                Some(reference) => (
                    files[reference.file_index].normalized.clone(),
                    reference.line,
                    reference.column,
                    reference.symbol.as_str(),
                ),
                None => {
                    let module = &model.modules[witness[0]];
                    (
                        files[module.file_index].normalized.clone(),
                        module.decl_line,
                        module.decl_column,
                        "",
                    )
                }
            };
            let detail = if symbol.is_empty() {
                format!("sibling module cycle: {}", witness_names.join(" -> "))
            } else {
                format!(
                    "sibling module cycle: {} (tie via `{symbol}`)",
                    witness_names.join(" -> ")
                )
            };
            findings.push(Finding {
                path,
                diagnostic: Diagnostic {
                    rule: "module-cycle",
                    message: Cow::Owned(detail),
                    line,
                    column,
                },
            });
        }
    }

    findings
}

fn compute_tangle_groups(model: &CrateModel) -> Vec<Option<usize>> {
    let mut edges: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for reference in &model.references {
        let (Some(from_thing), Some(target_thing)) = (reference.from_thing, reference.target_thing)
        else {
            continue;
        };
        if from_thing == target_thing {
            continue;
        }
        edges
            .entry(from_thing.0)
            .or_default()
            .insert(target_thing.0);
    }
    let sccs = tarjan_sccs(model.things.len(), &edges);
    let mut tangle_of = vec![None; model.things.len()];
    for (group_index, members) in sccs.iter().enumerate() {
        for &member in members {
            tangle_of[member] = Some(group_index);
        }
    }
    tangle_of
}

fn check_tangles(
    model: &CrateModel,
    files: &[ParsedFile],
    tangle_of: &[Option<usize>],
) -> Vec<Finding> {
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (thing_idx, group) in tangle_of.iter().enumerate() {
        if let Some(group_id) = group {
            groups.entry(*group_id).or_default().push(thing_idx);
        }
    }

    let mut edges: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    let mut written_modules: BTreeMap<usize, BTreeSet<ModuleId>> = BTreeMap::new();
    let mut first_ref_by_edge: HashMap<(usize, usize), &Reference> = HashMap::new();

    for (&group_id, members) in &groups {
        let entry = written_modules.entry(group_id).or_default();
        for &member in members {
            entry.insert(model.things[member].home);
        }
    }

    for reference in &model.references {
        let (Some(from_thing), Some(target_thing)) = (reference.from_thing, reference.target_thing)
        else {
            continue;
        };
        if from_thing == target_thing {
            continue;
        }
        let Some(group_id) = tangle_of[from_thing.0] else {
            continue;
        };
        if tangle_of[target_thing.0] != Some(group_id) {
            continue;
        }
        written_modules
            .entry(group_id)
            .or_default()
            .insert(reference.from_module);
        edges
            .entry(from_thing.0)
            .or_default()
            .insert(target_thing.0);
        first_ref_by_edge
            .entry((from_thing.0, target_thing.0))
            .and_modify(|existing| {
                let candidate_key = (
                    &files[reference.file_index].normalized,
                    reference.line,
                    reference.column,
                );
                let existing_key = (
                    &files[existing.file_index].normalized,
                    existing.line,
                    existing.column,
                );
                if candidate_key < existing_key {
                    *existing = reference;
                }
            })
            .or_insert(reference);
    }

    let mut findings = Vec::new();
    for (group_id, members) in groups {
        let module_count = written_modules
            .get(&group_id)
            .map(BTreeSet::len)
            .unwrap_or(0);
        if module_count <= 1 && members.len() <= HELD_IN_MIND {
            continue;
        }
        let witness = if module_count > 1 {
            shortest_cycle_starting_with(&members, &edges, |from, to| {
                model.things[from].home != model.things[to].home
            })
            .or_else(|| shortest_cycle(&members, &edges))
        } else {
            shortest_cycle(&members, &edges)
        };
        let Some(witness) = witness else {
            continue;
        };
        let witness_names: Vec<String> = witness
            .iter()
            .map(|&id| model.thing_display(ThingId(id)))
            .collect();
        let first_edge = (witness[0], witness[1]);
        let Some(reference) = first_ref_by_edge.get(&first_edge) else {
            continue;
        };
        let message = if module_count > 1 {
            format!(
                "{} mutually dependent items across {module_count} modules: {}",
                members.len(),
                witness_names.join(" -> ")
            )
        } else {
            format!(
                "{} mutually dependent items in one module (limit {HELD_IN_MIND}): {}",
                members.len(),
                witness_names.join(" -> ")
            )
        };
        findings.push(Finding {
            path: files[reference.file_index].normalized.clone(),
            diagnostic: Diagnostic {
                rule: "tangle",
                message: Cow::Owned(message),
                line: reference.line,
                column: reference.column,
            },
        });
    }

    findings
}

fn check_field_leaks(
    model: &CrateModel,
    files: &[ParsedFile],
    tangle_of: &[Option<usize>],
) -> Vec<Finding> {
    let mut outside_by_field: HashMap<(ThingId, String), Vec<&FieldAccess>> = HashMap::new();
    for access in &model.field_accesses {
        let owner = access.owner;
        let owner_tangle = tangle_of[owner.0];
        let is_insider = access.accessor_thing.is_some_and(|accessor| {
            accessor == owner || (owner_tangle.is_some() && tangle_of[accessor.0] == owner_tangle)
        });
        if !is_insider {
            outside_by_field
                .entry((owner, access.field.clone()))
                .or_default()
                .push(access);
        }
    }

    let mut findings = Vec::new();
    for (thing_idx, thing) in model.things.iter().enumerate() {
        if thing.kind != ThingKind::Struct || !thing.has_working_self_method {
            continue;
        }
        let owner = ThingId(thing_idx);
        let real_fields: Vec<&str> = thing
            .fields
            .iter()
            .filter(|field| !field.holds_nothing)
            .map(|field| field.name.as_str())
            .collect();
        if real_fields.is_empty() {
            continue;
        }
        let has_kept_field = real_fields
            .iter()
            .any(|field| !outside_by_field.contains_key(&(owner, (*field).to_owned())));
        if !has_kept_field {
            continue;
        }

        for field_name in real_fields {
            let Some(accesses) = outside_by_field.get(&(owner, field_name.to_owned())) else {
                continue;
            };
            let mut leaks: Vec<&FieldAccess> = accesses
                .iter()
                .copied()
                .filter(|access| access.leaks)
                .collect();
            if leaks.is_empty() {
                continue;
            }
            leaks.sort_by(|left, right| {
                (&files[left.file_index].normalized, left.line, left.column).cmp(&(
                    &files[right.file_index].normalized,
                    right.line,
                    right.column,
                ))
            });
            let first = leaks[0];
            let owner_name = model.thing_display(owner);
            let via = match &first.via_getter {
                Some(getter) => format!(" via `{getter}`"),
                None => String::new(),
            };
            findings.push(Finding {
                path: files[first.file_index].normalized.clone(),
                diagnostic: Diagnostic {
                    rule: "field-leak",
                    message: Cow::Owned(format!(
                        "outside code mutates or operates on `{owner_name}.{field_name}`{via} while `{owner_name}` guards other fields"
                    )),
                    line: first.line,
                    column: first.column,
                },
            });
        }
    }

    findings
}

fn check_shallow_modules(model: &CrateModel, files: &[ParsedFile]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (module_idx, module) in model.modules.iter().enumerate() {
        if module.children.is_empty() {
            continue;
        }
        let boundary = ModuleId(module_idx);
        let is_crate_root = module_idx == 0;
        let mut total_working = 0usize;
        let mut shown_working = 0usize;

        for func in &model.working_fns {
            if func.is_wrapper {
                continue;
            }
            if func.home != boundary && !model.is_ancestor(boundary, func.home) {
                continue;
            }
            total_working += 1;
            if is_fn_shown_outside(model, boundary, is_crate_root, func.home, func.visibility) {
                shown_working += 1;
            }
        }

        let hidden_working = total_working.saturating_sub(shown_working);
        if shown_working > HELD_IN_MIND && hidden_working <= shown_working {
            findings.push(Finding {
                path: files[module.file_index].normalized.clone(),
                diagnostic: Diagnostic {
                    rule: "shallow-module",
                    message: Cow::Owned(format!(
                        "`{}` exposes {shown_working} of {total_working} working functions ({hidden_working} hidden; limit > {HELD_IN_MIND} with hidden <= shown)",
                        module.full_path
                    )),
                    line: module.decl_line,
                    column: module.decl_column,
                },
            });
        }
    }
    findings
}

fn is_fn_shown_outside(
    model: &CrateModel,
    boundary: ModuleId,
    is_crate_root: bool,
    fn_home: ModuleId,
    fn_visibility: VisibilityScope,
) -> bool {
    let min_visible = |vis: VisibilityScope| {
        if is_crate_root {
            vis == VisibilityScope::Public
        } else {
            matches!(vis, VisibilityScope::Public | VisibilityScope::CrateOrSuper)
        }
    };

    if !min_visible(fn_visibility) {
        return false;
    }

    let mut cursor = fn_home;
    while cursor != boundary {
        if !min_visible(model.modules[cursor.0].visibility) {
            return false;
        }
        let Some(parent) = model.modules[cursor.0].parent else {
            return false;
        };
        cursor = parent;
    }
    true
}

fn directory_holders(path: &str) -> Vec<(&str, &str)> {
    let mut result = Vec::new();
    let mut start = 0usize;
    for (idx, _) in path.match_indices('/') {
        let end = idx + 1;
        let directory = if start == 0 { "" } else { &path[..start - 1] };
        result.push((directory, &path[start..end]));
        start = end;
    }
    let directory = if start == 0 { "" } else { &path[..start - 1] };
    result.push((directory, &path[start..]));
    result
}
