use super::cli::{config_failure, mutate_config, scope_path, ConfigScopeArg};
use super::*;
use crate::git_engine::GitRepository;

const REPO_DEFAULT_KEYS: [ConfigKey; 3] = [
    ConfigKey::SidequestRoot,
    ConfigKey::SidequestSetup,
    ConfigKey::SidequestSparse,
];

/// Copies the matching profile templates into the workspace config.
///
/// INVARIANT: An existing workspace value is never overwritten. The check runs again under the
/// config lock, so a value that another process adds after the plan also stays.
pub(super) fn apply(
    resolver: &ConfigResolver,
    workspace_root: &Path,
    preview: bool,
) -> Result<Value, ConfigCommandError> {
    let origin = GitRepository::open(workspace_root)
        .and_then(|repository| repository.origin_url())
        .map_err(|error| ConfigCommandError::Failed(error.to_string()))?
        .ok_or_else(|| {
            ConfigCommandError::Failed(
                "repo defaults match the origin URL, but this repository has no origin remote."
                    .to_owned(),
            )
        })?;
    let defaults = read_config_file(&scope_path(resolver, ConfigScopeArg::Profile)?)
        .map_err(config_failure)?
        .and_then(|config| config.repo_defaults)
        .unwrap_or_default();
    let merged = merge_matching(&defaults, &origin);
    let path = scope_path(resolver, ConfigScopeArg::Workspace)?;
    let current = read_config_file(&path)
        .map_err(config_failure)?
        .unwrap_or_default();
    let missing = |config: &ConfigFile, key| config.value(key).is_none();

    let mut applied = Vec::new();
    if preview {
        applied.extend(merged.keys().copied().filter(|key| missing(&current, *key)));
    } else if merged.keys().any(|key| missing(&current, *key)) {
        mutate_config(&path, |config| {
            for (key, (value, _)) in &merged {
                if missing(config, *key) {
                    config.set_value(*key, value);
                    applied.push(*key);
                }
            }
            Ok(())
        })?;
    }
    Ok(Value::Array(
        merged
            .iter()
            .map(|(key, (value, pattern))| {
                let action = match (applied.contains(key), preview) {
                    (false, _) => "skip-existing",
                    (true, true) => "would-apply",
                    (true, false) => "applied",
                };
                json!({
                    "match": pattern,
                    "key": key.as_str(),
                    "value": value,
                    "action": action,
                    "scope": "workspace",
                    "sourcePath": path.to_string_lossy(),
                })
            })
            .collect(),
    ))
}

/// Merges the matching templates in order. A later template replaces an earlier value.
fn merge_matching<'a>(
    defaults: &'a [RepoDefaultConfig],
    origin: &str,
) -> BTreeMap<ConfigKey, (&'a str, &'a str)> {
    let origin = normalize_repository_url(origin);
    let mut merged = BTreeMap::new();
    for entry in defaults {
        if !matches_repository(&entry.match_pattern, &origin) {
            continue;
        }
        for key in REPO_DEFAULT_KEYS {
            let value = match key {
                ConfigKey::SidequestRoot => &entry.values.sidequest_root,
                ConfigKey::SidequestSetup => &entry.values.sidequest_setup,
                _ => &entry.values.sidequest_sparse,
            };
            if let Some(value) = value {
                merged.insert(key, (value.as_str(), entry.match_pattern.as_str()));
            }
        }
    }
    merged
}

fn matches_repository(pattern: &str, normalized_origin: &str) -> bool {
    let pattern = normalize_repository_url(pattern);
    let mut pattern = pattern.split('/');
    let mut origin = normalized_origin.split('/');
    loop {
        match (pattern.next(), origin.next()) {
            (None, None) => return true,
            (Some(want), Some(have)) if want == "*" || want == have => {}
            _ => return false,
        }
    }
}

/// Gives the HTTPS, SSH, and Azure DevOps forms of one repository the same `host/path` text.
///
/// GitHub and Azure DevOps ignore case in repository paths, so the comparison does too.
fn normalize_repository_url(url: &str) -> String {
    let url = url.trim().to_lowercase();
    let (authority, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/').unwrap_or((rest, "")),
        // The scp form is `user@host:path`. A plain `host/path` pattern has no colon.
        None => match url.split_once(':') {
            Some((host, path)) if !host.contains('/') => (host, path),
            _ => url.split_once('/').unwrap_or((&url, "")),
        },
    };
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = host.split_once(':').map_or(host, |(host, _)| host);
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let segments: Vec<_> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if let ("ssh.dev.azure.com", ["v3", organization, project, repository]) =
        (host, segments.as_slice())
    {
        return format!("dev.azure.com/{organization}/{project}/_git/{repository}");
    }
    if let Some(organization) = host.strip_suffix(".visualstudio.com") {
        let segments = segments
            .strip_prefix(&["defaultcollection"])
            .unwrap_or(&segments);
        return format!("dev.azure.com/{organization}/{}", segments.join("/"));
    }
    std::iter::once(host)
        .chain(segments)
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_repository_has_one_normalized_form() {
        for (expected, forms) in [
            (
                "github.com/owner/repo",
                &[
                    "https://github.com/Owner/repo.git",
                    "https://user:token@github.com/owner/repo/",
                    "git@github.com:owner/repo.git",
                    "ssh://git@github.com:22/owner/repo",
                    "github.com/owner/repo",
                ][..],
            ),
            (
                "dev.azure.com/org/project/_git/repo",
                &[
                    "https://dev.azure.com/org/project/_git/repo",
                    "https://org@dev.azure.com/org/project/_git/repo",
                    "git@ssh.dev.azure.com:v3/org/project/repo",
                    "https://org.visualstudio.com/project/_git/repo",
                    "https://org.visualstudio.com/DefaultCollection/project/_git/repo",
                ],
            ),
        ] {
            for form in forms {
                assert_eq!(normalize_repository_url(form), expected, "{form}");
            }
        }
    }

    #[test]
    fn a_star_matches_exactly_one_segment() {
        let origin = normalize_repository_url("https://github.com/owner/repo.git");
        for pattern in [
            "github.com/owner/*",
            "github.com/*/repo",
            "git@github.com:owner/*",
        ] {
            assert!(matches_repository(pattern, &origin), "{pattern}");
        }
        for pattern in [
            "*",
            "github.com/*",
            "github.com/owner/*/*",
            "github.com/owner/re*",
            "example.com/owner/*",
        ] {
            assert!(!matches_repository(pattern, &origin), "{pattern}");
        }
    }
}
