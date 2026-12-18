use std::error::Error;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::path_policy::{
    repo_relative_literal_for_root, resolve_filesystem_artifact_path, RepoRelativeLiteralError,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PathListError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for PathListError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => write!(formatter, "{message}"),
            Self::Failed(message) => write!(formatter, "{message}"),
        }
    }
}

impl Error for PathListError {}

pub fn parse_path_list_bytes(
    bytes: &[u8],
    nul_delimited: bool,
) -> Result<Vec<String>, PathListError> {
    if nul_delimited {
        let mut paths = Vec::new();
        for slice in bytes.split(|byte| *byte == b'\0') {
            if slice.is_empty() {
                continue;
            }
            let path = std::str::from_utf8(slice).map_err(|error| {
                PathListError::Invalid(format!("invalid UTF-8 in path list: {error}"))
            })?;
            paths.push(path.to_owned());
        }
        return Ok(paths);
    }

    let text = std::str::from_utf8(bytes)
        .map_err(|error| PathListError::Invalid(format!("invalid UTF-8 in path list: {error}")))?;
    let mut paths = Vec::new();
    for line in text.split('\n') {
        let path = line.strip_suffix('\r').unwrap_or(line);
        if !path.is_empty() {
            paths.push(path.to_owned());
        }
    }
    Ok(paths)
}

pub fn read_path_list(
    source: &str,
    nul_delimited: bool,
    working_dir: &Path,
) -> Result<Vec<String>, PathListError> {
    let bytes = if source == "-" {
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .read_to_end(&mut bytes)
            .map_err(|error| {
                PathListError::Failed(format!(
                    "failed to read path list from '-' (stdin): {error}"
                ))
            })?;
        bytes
    } else {
        let resolved: PathBuf = resolve_filesystem_artifact_path(working_dir, Path::new(source));
        std::fs::read(&resolved).map_err(|error| {
            PathListError::Failed(format!("failed to read path list from '{source}': {error}"))
        })?
    };
    parse_path_list_bytes(&bytes, nul_delimited)
}

pub fn resolve_literal_repo_paths(
    raw_paths: &[String],
    repo_root: &Path,
    working_dir: &Path,
) -> Result<Vec<String>, PathListError> {
    let mut resolved = Vec::with_capacity(raw_paths.len());
    for raw_path in raw_paths {
        let path =
            repo_relative_literal_for_root(raw_path, repo_root, working_dir).map_err(|error| {
                match error {
                    RepoRelativeLiteralError::Invalid(message) => PathListError::Invalid(message),
                    RepoRelativeLiteralError::Failed(message) => PathListError::Failed(message),
                }
            })?;
        resolved.push(path);
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_test(bytes: &[u8], nul_delimited: bool) -> Result<Vec<String>, String> {
        parse_path_list_bytes(bytes, nul_delimited).map_err(|error| error.to_string())
    }

    #[test]
    fn parses_newlines_with_crlf_and_preserves_spaces() -> Result<(), String> {
        let paths = parse_test(b"src/main.rs\r\n  docs/read me.md \r\n", false)?;
        assert_eq!(paths, vec!["src/main.rs", "  docs/read me.md "]);
        Ok(())
    }

    #[test]
    fn parses_nul_delimited_entries_and_embedded_newlines() -> Result<(), String> {
        let bytes = b"src/a.rs\0dir/name\nwith newline.rs\0\0";
        let paths = parse_test(bytes, true)?;
        assert_eq!(
            paths,
            vec![
                "src/a.rs".to_owned(),
                "dir/name\nwith newline.rs".to_owned()
            ]
        );
        Ok(())
    }

    #[test]
    fn rejects_invalid_utf8() -> Result<(), String> {
        match parse_path_list_bytes(&[0xff, b'a'], false) {
            Err(PathListError::Invalid(_)) => {}
            Ok(_) => return Err("newline parser accepted invalid UTF-8".to_owned()),
            Err(other) => {
                return Err(format!("unexpected newline parser error: {other}"));
            }
        }
        match parse_path_list_bytes(&[b'a', 0, 0xff], true) {
            Err(PathListError::Invalid(_)) => {}
            Ok(_) => return Err("NUL parser accepted invalid UTF-8".to_owned()),
            Err(other) => {
                return Err(format!("unexpected NUL parser error: {other}"));
            }
        }
        Ok(())
    }

    #[test]
    fn preserves_literal_metacharacters() -> Result<(), String> {
        let raw_paths = vec!["src/*.rs".to_owned(), "fixtures/file[1].txt".to_owned()];
        let resolved = resolve_literal_repo_paths(&raw_paths, Path::new("."), Path::new("."))
            .map_err(|error| error.to_string())?;
        assert_eq!(
            resolved,
            vec!["src/*.rs".to_owned(), "fixtures/file[1].txt".to_owned()]
        );
        Ok(())
    }
}
