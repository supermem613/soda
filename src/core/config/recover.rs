//! Checks and rebuilds a damaged config file for `sd doctor`.

use super::*;

/// Reports why commands cannot read a config file. A missing file is correct.
pub(crate) fn inspect_config_file(path: &Path) -> Result<(), ConfigError> {
    // `doctor` converts the older routing format in its own check.
    if inspect_legacy_workspace_routing_config(path)? {
        return Ok(());
    }
    read_config_file(path).map(drop)
}

/// Writes the settings that are still valid. Returns the names of the others, or `None` if
/// neither the damaged file nor the saved copy is readable.
pub(crate) fn recover_config_file(
    path: &Path,
    damaged: &[u8],
    saved: Option<Value>,
) -> Result<Option<Vec<String>>, ConfigError> {
    let source = serde_json::from_slice::<Value>(damaged)
        .ok()
        .filter(Value::is_object)
        .or(saved);
    let mut kept = serde_json::json!({ "version": CONFIG_VERSION });
    let mut dropped = Vec::new();
    if let Some(Value::Object(settings)) = &source {
        for (name, value) in settings.iter().filter(|(name, _)| *name != "version") {
            keep_valid(path, &mut kept, &[name.as_str()], value, &mut dropped);
        }
    }
    write_config_file(path, &parse_config_file(&kept.to_string(), path)?)?;
    Ok(source.map(|_| dropped))
}

fn keep_valid(
    path: &Path,
    kept: &mut Value,
    keys: &[&str],
    value: &Value,
    dropped: &mut Vec<String>,
) {
    let mut trial = kept.clone();
    let slot = keys
        .iter()
        .fold(&mut trial, |parent, key| &mut parent[*key]);
    *slot = value.clone();
    let valid = parse_config_file(&trial.to_string(), path)
        .is_ok_and(|config| validate_config_file(&config, path).is_ok());
    if valid {
        *kept = trial;
        return;
    }
    let Some(group) = value.as_object().filter(|group| !group.is_empty()) else {
        dropped.push(keys.join("."));
        return;
    };
    for (name, value) in group {
        let mut keys = keys.to_vec();
        keys.push(name);
        keep_valid(path, kept, &keys, value, dropped);
    }
}
