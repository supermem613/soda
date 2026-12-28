use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

// Keep Cargo's rebuild triggers and the updater's view of local inputs identical.
pub(super) const INPUTS: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "build.rs",
    ".cargo/config.toml",
    "src",
    "resources",
    "ui-contract/Cargo.toml",
    "ui-contract/src",
    "vendor/git2/Cargo.toml",
    "vendor/git2/src",
    "windows/Cargo.toml",
    "windows/src",
    "windows/assets",
];

pub(super) fn input_files(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut pending: Vec<_> = INPUTS.iter().map(PathBuf::from).collect();
    let mut files = Vec::new();
    while let Some(relative) = pending.pop() {
        let path = root.join(&relative);
        let kind = path.symlink_metadata()?.file_type();
        if kind.is_dir() {
            for entry in fs::read_dir(path)? {
                pending.push(relative.join(entry?.file_name()));
            }
        } else if kind.is_file() {
            files.push(relative);
        } else {
            return Err(io::Error::other("unsupported Soda build input"));
        }
    }
    files.sort_unstable();
    Ok(files)
}

pub(super) fn fingerprint(root: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    for relative in input_files(root)? {
        let name = relative.as_os_str().as_encoded_bytes();
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name);
        hash.update(Sha256::digest(fs::read(root.join(relative))?));
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
