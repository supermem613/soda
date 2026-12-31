//! `shelves/index.json` and the shelf archives.

use super::*;
use crate::shelf_manifest::{self, ShelfManifest, ShelfManifestEntry};

fn archives(area: &Area) -> Vec<(String, PathBuf)> {
    let mut found = fs::read_dir(area.paths.shelves_root())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "dpk"))
        .filter_map(|path| {
            let id = path.file_stem()?.to_str()?.to_owned();
            crate::shelf::is_valid_shelf_id(&id).then_some((id, path))
        })
        .collect::<Vec<_>>();
    found.sort();
    found
}

pub(super) fn inspect(area: &Area) -> Vec<Damage> {
    let lock = crate::locks::LockResource::repo_shelves(area.paths.root());
    if crate::locks::is_resource_locked(&lock) {
        // A shelf command writes the archive before the index.
        return Vec::new();
    }
    let index = area.paths.shelf_manifest_path();
    let mut found = Vec::new();
    let archives = archives(area);
    let mut readable = BTreeSet::new();
    for (id, path) in &archives {
        match crate::shelf::read_shelf_archive_path(path) {
            Ok(_) => {
                readable.insert(id.clone());
            }
            Err(error) => {
                let target = path.clone();
                found.push(Damage::new(
                    "shelf",
                    path,
                    format!("shelf {id} cannot be read: {error}"),
                    move |area| {
                        area.set_aside(&target)?;
                        rebuild_index(area)?;
                        Ok(
                            "Moved the shelf to the backup, so that the other shelves work"
                                .to_owned(),
                        )
                    },
                ));
            }
        }
    }
    let problem = match shelf_manifest::read_manifest(&area.paths) {
        Err(error) => match shelf_manifest::inspect_legacy_shelf_manifest(&area.paths) {
            Ok(true) => return found,
            _ => Some(error.to_string()),
        },
        Ok(manifest) => {
            let listed = manifest.shelves.keys().cloned().collect::<BTreeSet<_>>();
            let present = archives
                .iter()
                .map(|(id, _)| id.clone())
                .collect::<BTreeSet<_>>();
            let without_file = listed.difference(&present).cloned().collect::<Vec<_>>();
            let not_listed = readable.difference(&listed).cloned().collect::<Vec<_>>();
            match (without_file.is_empty(), not_listed.is_empty()) {
                (true, true) => None,
                (false, _) => Some(format!(
                    "the shelf list names shelves without a file: {}",
                    without_file.join(", ")
                )),
                (true, false) => Some(format!(
                    "the shelf list misses shelves: {}",
                    not_listed.join(", ")
                )),
            }
        }
    };
    if let Some(problem) = problem {
        found.push(Damage::new("shelf-index", &index, problem, |area| {
            let count = rebuild_index(area)?;
            Ok(format!("Rebuilt the shelf list from {count} shelf file(s)"))
        }));
    }
    found
}

/// Keeps the entries that are readable, and takes the others from the archives.
fn rebuild_index(area: &Area) -> Result<usize, String> {
    let path = area.paths.shelf_manifest_path();
    let entries = |bytes: &[u8]| {
        let value = serde_json::from_slice::<Value>(bytes).ok()?;
        let shelves = value["shelves"].as_object()?.clone();
        Some(
            shelves
                .into_iter()
                .filter_map(|(id, entry)| {
                    let entry = serde_json::from_value::<ShelfManifestEntry>(entry).ok()?;
                    (entry.id == id).then_some((id, entry))
                })
                .collect::<BTreeMap<_, _>>(),
        )
    };
    let lock = crate::locks::LockResource::repo_shelves(area.paths.root());
    crate::locks::run_guarded_resource(&lock, crate::locks::LockOptions::default(), || {
        let current = fs::read(&path).unwrap_or_default();
        let mut known = area
            .saved("workspace/shelves/index.json", entries)
            .unwrap_or_default();
        known.extend(entries(&current).unwrap_or_default());
        let mut manifest = ShelfManifest::default();
        for (id, archive_path) in archives(area) {
            let Ok(archive) = crate::shelf::read_shelf_archive_path(&archive_path) else {
                continue;
            };
            let entry = known.remove(&id).unwrap_or_else(|| {
                let name = archive
                    .metadata
                    .descriptions
                    .iter()
                    .flat_map(|text| text.lines())
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or(&id)
                    .trim()
                    .to_owned();
                ShelfManifestEntry {
                    id: id.clone(),
                    source_cl: name.clone(),
                    name,
                    timestamp: format!("{}.000Z", archive.metadata.datime),
                    extra: BTreeMap::new(),
                }
            });
            manifest.shelves.insert(id, entry);
        }
        area.set_aside(&path)?;
        shelf_manifest::write_manifest(&area.paths, &manifest)
            .map_err(|error| error.to_string())?;
        Ok::<_, String>(manifest.shelves.len())
    })
    .map_err(|error| error.to_string())
}
