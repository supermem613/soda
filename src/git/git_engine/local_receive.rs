use super::*;
use crate::owned_process::{run_process, DEFAULT_TIMEOUT};
use sha2::{Digest, Sha256};

pub(super) fn path_id(path: &Path, file_url: bool) -> String {
    let mut digest = Sha256::new();
    digest.update(if file_url { b"file\0" } else { b"path\0" });
    digest.update(path.as_os_str().as_encoded_bytes());
    history_and_refs::digest_to_hex(&digest.finalize())
}

pub(super) fn file_endpoint_path(address: &str) -> Option<PathBuf> {
    // Match libgit2's git_fs_path_fromurl. URL parsing would fold `..` before
    // decoding separators or letting the filesystem follow symbolic links.
    let raw = address.strip_prefix("file://")?;
    let path = raw.strip_prefix("localhost").unwrap_or(raw);
    let tail = path.strip_prefix('/')?;
    if tail.is_empty() || tail.starts_with('/') {
        return None;
    }
    let encoded = if cfg!(windows) { tail } else { path };
    let decoded: std::borrow::Cow<'_, [u8]> = percent_encoding::percent_decode_str(encoded).into();
    gix_path::from_byte_slice(&decoded)
        .ok()?
        .canonicalize()
        .ok()
}

pub(super) fn destination(
    endpoint: &PublicationEndpoint,
) -> Result<Option<PathBuf>, GitRepositoryError> {
    let address = &endpoint.url;
    let path = if let Some((scheme, _)) = address.split_once("://") {
        if !scheme.eq_ignore_ascii_case("file") {
            return Ok(None);
        }
        file_endpoint_path(address).ok_or_else(endpoint_changed)?
    } else if is_ssh_remote_url(address) {
        return Ok(None);
    } else {
        Path::new(address)
            .canonicalize()
            .map_err(|_| endpoint_changed())?
    };
    // Compare the exact directory passed to send-pack, not a second resolution
    // of a link that could have changed since inspection.
    if path.to_str().is_none()
        || endpoint.id.as_ref() != Some(&path_id(&path, address.contains("://")))
    {
        return Err(endpoint_changed());
    }
    Ok(Some(crate::workspace_paths::strip_windows_verbatim(&path)))
}

fn receive_error(message: String) -> GitRepositoryError {
    GitRepositoryError::Remote(GitErrorDetails {
        code: "LocalReceiveFailed".to_owned(),
        message,
    })
}

impl GitRepository {
    pub(super) fn send_local(
        &self,
        path: &Path,
        refspecs: &[&str],
        pinned: &(String, Oid),
        lease: Oid,
    ) -> Result<(), GitRepositoryError> {
        let (target, commit) = pinned;
        let [refspec] = refspecs else {
            return Err(endpoint_changed());
        };
        let (source, destination) = refspec
            .trim_start_matches('+')
            .split_once(':')
            .ok_or_else(endpoint_changed)?;
        if destination != target || self.resolve_commitish(source)? != *commit {
            return Err(receive_error(format!(
                "local source ref moved before push; expected {commit}; rerun sd push"
            )));
        }
        let expected = if lease == Oid::ZERO_SHA1 {
            String::new()
        } else {
            lease.to_string()
        };
        // send-pack uses the resolved address directly. Unlike push, it does not
        // resolve a named remote again or run a second client pre-push hook.
        let output = run_process(
            std::ffi::OsStr::new("git"),
            &[
                "send-pack".to_owned(),
                format!("--force-with-lease={target}:{expected}"),
                "--".to_owned(),
                path.to_str().ok_or_else(endpoint_changed)?.to_owned(),
                format!("{commit}:{target}"),
            ],
            self._repository.path(),
            DEFAULT_TIMEOUT,
            false,
        );
        if output.status != 0 || output.timed_out || output.capture_limit_hit {
            let detail =
                crate::transport_trace::redact_text(&String::from_utf8_lossy(&output.stderr));
            return Err(receive_error(format!(
                "guarded local Git receive failed: {}",
                detail.trim()
            )));
        }
        Ok(())
    }
}
