//! Cross-handle Windows file-instance identity helpers for lock reclamation.
//!
//! Uses `GetFileInformationByHandleEx(FileIdInfo)` (128-bit NTFS/ReFS file ID
//! with sequence number + 64-bit volume serial) and falls back to
//! `GetFileInformationByHandle` on filesystems that do not support `FileIdInfo`.

use std::fs::File;
#[cfg(not(windows))]
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowsFileIdentity {
    pub volume_serial: u64,
    pub file_id: String,
}

/// Pins a reference lock and its non-redirected parent directories.
pub struct ReferenceLockHandle {
    file: File,
    parent_final_path: PathBuf,
    _parents: Vec<File>,
}

impl ReferenceLockHandle {
    pub fn file(&self) -> &File {
        &self.file
    }

    /// Returns the resolved canonical directory containing the pinned lock file.
    pub fn parent_final_path(&self) -> &Path {
        &self.parent_final_path
    }
}

#[cfg(windows)]
mod imp {
    use super::{ReferenceLockHandle, WindowsFileIdentity};
    use std::ffi::OsString;
    use std::fs::File;
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::{Component, Path, PathBuf};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER,
        ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FileDispositionInfo, FileDispositionInfoEx, FileIdInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
        SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, DELETE,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_FLAG_DELETE,
        FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING, VOLUME_NAME_DOS, VOLUME_NAME_GUID,
    };

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn encode_wide_null(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    fn identity_from_raw_handle(handle: HANDLE) -> io::Result<WindowsFileIdentity> {
        let mut id_info: FILE_ID_INFO = unsafe { zeroed() };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&mut id_info as *mut FILE_ID_INFO).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if ok != 0 {
            let mut hex = String::with_capacity(6 + 32);
            hex.push_str("id128:");
            for byte in id_info.FileId.Identifier {
                use std::fmt::Write as _;
                let _ = write!(&mut hex, "{byte:02x}");
            }
            return Ok(WindowsFileIdentity {
                volume_serial: id_info.VolumeSerialNumber,
                file_id: hex,
            });
        }

        let mut basic: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        let basic_ok = unsafe { GetFileInformationByHandle(handle, &mut basic) };
        if basic_ok != 0 {
            return Ok(WindowsFileIdentity {
                volume_serial: u64::from(basic.dwVolumeSerialNumber),
                file_id: format!(
                    "id64:{:08x}{:08x}",
                    basic.nFileIndexHigh, basic.nFileIndexLow
                ),
            });
        }

        Err(io::Error::last_os_error())
    }

    pub fn file_identity_from_file(file: &File) -> io::Result<WindowsFileIdentity> {
        identity_from_raw_handle(file.as_raw_handle() as HANDLE)
    }

    pub fn file_identity_no_follow(path: &Path) -> io::Result<WindowsFileIdentity> {
        let wide = encode_wide_null(path);
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let owned = OwnedHandle(handle);
        identity_from_raw_handle(owned.0)
    }

    pub fn delete_if_identity_matches(
        path: &Path,
        expected: &WindowsFileIdentity,
    ) -> io::Result<bool> {
        let wide = encode_wide_null(path);
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                DELETE | FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let error = io::Error::last_os_error();
            let raw = error.raw_os_error().map(|code| code as u32);
            if matches!(
                raw,
                Some(ERROR_FILE_NOT_FOUND)
                    | Some(ERROR_PATH_NOT_FOUND)
                    | Some(ERROR_SHARING_VIOLATION)
            ) {
                return Ok(false);
            }
            return Err(error);
        }
        // SAFETY: CreateFileW returned a valid handle owned only by this scope.
        let file = unsafe { File::from_raw_handle(handle as _) };
        let actual = file_identity_from_file(&file)?;
        if &actual != expected {
            return Ok(false);
        }
        delete_open_file(&file)
    }

    /// Opens the expected file instance only when no reader or writer holds it.
    pub fn open_exclusive_if_identity_matches(
        anchor_dir: &Path,
        relative_lock: &Path,
        expected: &WindowsFileIdentity,
    ) -> io::Result<Option<ReferenceLockHandle>> {
        let handle = match open_reference_lock(anchor_dir, relative_lock, true) {
            Ok(handle) => handle,
            Err(error)
                if matches!(
                    error.raw_os_error().map(|code| code as u32),
                    Some(ERROR_FILE_NOT_FOUND)
                        | Some(ERROR_PATH_NOT_FOUND)
                        | Some(ERROR_SHARING_VIOLATION)
                ) =>
            {
                return Ok(None)
            }
            Err(error) => return Err(error),
        };
        if &file_identity_from_file(handle.file())? != expected {
            return Ok(None);
        }
        Ok(Some(handle))
    }

    /// Opens one non-redirected file instance beneath `anchor_dir` for metadata and identity inspection.
    pub fn open_reference_lock_no_follow(
        anchor_dir: &Path,
        relative_lock: &Path,
    ) -> io::Result<ReferenceLockHandle> {
        open_reference_lock(anchor_dir, relative_lock, false)
    }

    fn open_reference_lock(
        anchor_dir: &Path,
        relative_lock: &Path,
        exclusive: bool,
    ) -> io::Result<ReferenceLockHandle> {
        // WHY: Strip trailing separators while keeping drive roots so no-follow inspects anchor_dir itself.
        let normalized_anchor: PathBuf = std::path::absolute(anchor_dir)?.components().collect();
        let root_dir = open_reference_file(
            &normalized_anchor,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ,
        )?;
        reject_reparse_point(&root_dir)?;
        if !root_dir.metadata()?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "reference lock anchor is not a directory",
            ));
        }
        // INVARIANT: Resolve the pinned anchor to a canonical path before walking relative children.
        let mut current_path = final_path(&root_dir)?;
        let mut parents = vec![root_dir];

        let mut components = relative_lock.components().peekable();
        if components.peek().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "reference lock relative path is empty",
            ));
        }

        while let Some(component) = components.next() {
            let Component::Normal(name) = component else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "reference lock relative path contains an unsafe component",
                ));
            };
            let candidate = current_path.join(name);
            if components.peek().is_some() {
                // INVARIANT: Deny directory writes and renames until the final file handle closes.
                let directory = open_reference_file(
                    &candidate,
                    FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
                    FILE_SHARE_READ,
                )?;
                reject_reparse_point(&directory)?;
                if !directory.metadata()?.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "reference lock parent component is not a directory",
                    ));
                }
                current_path = final_path(&directory)?;
                parents.push(directory);
            } else {
                let (access, share) = if exclusive {
                    (DELETE | FILE_READ_ATTRIBUTES, 0)
                } else {
                    (
                        FILE_READ_ATTRIBUTES,
                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    )
                };
                let file = open_reference_file(&candidate, access, share)?;
                reject_reparse_point(&file)?;
                return Ok(ReferenceLockHandle {
                    file,
                    parent_final_path: current_path,
                    _parents: parents,
                });
            }
        }

        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "reference lock relative path is empty",
        ))
    }

    /// Resolves an open handle to a canonical path, preferring `VOLUME_NAME_GUID` so
    /// directory-mounted volumes without drive letters work, with `VOLUME_NAME_DOS` fallback
    /// for network shares or filesystems without a local volume GUID.
    fn final_path(file: &File) -> io::Result<PathBuf> {
        match final_path_with_flags(file, VOLUME_NAME_GUID)
            .or_else(|_| final_path_with_flags(file, VOLUME_NAME_DOS))
        {
            Ok(path) => Ok(path),
            // INVARIANT: Never map an already-open handle resolution failure to ErrorKind::NotFound.
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(io::Error::other(error)),
            Err(error) => Err(error),
        }
    }

    fn final_path_with_flags(file: &File, flags: u32) -> io::Result<PathBuf> {
        let mut buffer = vec![0u16; 512];
        loop {
            // SAFETY: live handle and writable UTF-16 buffer of `buffer.len()` units.
            let written = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle() as HANDLE,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    flags,
                )
            } as usize;
            if written == 0 {
                return Err(io::Error::last_os_error());
            }
            if written < buffer.len() {
                buffer.truncate(written);
                return Ok(OsString::from_wide(&buffer).into());
            }
            buffer.resize(written + 1, 0);
        }
    }

    fn reject_reparse_point(file: &File) -> io::Result<()> {
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "reference lock path contains a reparse point; preserved",
            ));
        }
        Ok(())
    }

    fn open_reference_file(path: &Path, access: u32, share: u32) -> io::Result<File> {
        let wide = encode_wide_null(path);
        // SAFETY: wide is null-terminated and remains alive for this call.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                access,
                share,
                null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateFileW returned a valid handle owned only by this scope.
        Ok(unsafe { File::from_raw_handle(handle as _) })
    }

    /// Deletes the pinned file instance, preferring POSIX unlink semantics so
    /// concurrent attribute-reader handles cannot leave the path delete-pending.
    pub fn delete_open_file(file: &File) -> io::Result<bool> {
        let posix = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
        };
        // SAFETY: file and posix remain alive for the call with the exact buffer size.
        let ok = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle() as HANDLE,
                FileDispositionInfoEx,
                (&posix as *const FILE_DISPOSITION_INFO_EX).cast(),
                size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            )
        };
        if ok != 0 {
            return Ok(true);
        }
        let posix_error = io::Error::last_os_error();
        let posix_raw = posix_error.raw_os_error().map(|code| code as u32);
        if matches!(
            posix_raw,
            Some(ERROR_FILE_NOT_FOUND) | Some(ERROR_PATH_NOT_FOUND) | Some(ERROR_SHARING_VIOLATION)
        ) {
            return Ok(false);
        }
        if !matches!(
            posix_raw,
            Some(ERROR_INVALID_FUNCTION)
                | Some(ERROR_INVALID_PARAMETER)
                | Some(ERROR_NOT_SUPPORTED)
        ) {
            return Err(posix_error);
        }

        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: file and disposition remain alive for the call with the exact buffer size.
        let ok = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle() as HANDLE,
                FileDispositionInfo,
                (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            let raw = error.raw_os_error().map(|code| code as u32);
            if matches!(
                raw,
                Some(ERROR_FILE_NOT_FOUND)
                    | Some(ERROR_PATH_NOT_FOUND)
                    | Some(ERROR_SHARING_VIOLATION)
            ) {
                return Ok(false);
            }
            return Err(error);
        }
        Ok(true)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(0);

        #[test]
        fn reference_ancestor_pin_blocks_competing_delete_access() -> io::Result<()> {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let sequence = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
            let parent = std::env::temp_dir().join(format!(
                "soda-reference-ancestor-{}-{unique}-{sequence}",
                std::process::id()
            ));
            std::fs::create_dir(&parent)?;
            let path = parent.join("main.lock");
            std::fs::write(&path, [])?;
            let handle = open_reference_lock_no_follow(&parent, Path::new("main.lock"))?;
            let competing = open_reference_file(
                &parent,
                DELETE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            );
            let error = competing.as_ref().err().and_then(io::Error::raw_os_error);
            drop(competing);
            drop(handle);
            std::fs::remove_dir_all(&parent)?;
            assert_eq!(error, Some(ERROR_SHARING_VIOLATION as i32));
            Ok(())
        }

        #[test]
        fn reference_lock_allows_workspace_parent_junction_and_pins_children() -> io::Result<()> {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let sequence = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
            let physical = std::env::temp_dir().join(format!(
                "soda-reflock-physical-{}-{unique}-{sequence}",
                std::process::id()
            ));
            let alias_root = std::env::temp_dir().join(format!(
                "soda-reflock-alias-{}-{unique}-{sequence}",
                std::process::id()
            ));
            let heads = physical
                .join("repo")
                .join(".git")
                .join("refs")
                .join("heads");
            std::fs::create_dir_all(&heads)?;
            std::fs::create_dir_all(&alias_root)?;
            let lock_path = heads.join("main.lock");
            std::fs::write(&lock_path, [])?;

            let junction = alias_root.join("repos");
            let status = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&junction)
                .arg(&physical)
                .status()?;
            assert!(status.success());

            let aliased_git =
                PathBuf::from(format!("{}/", junction.join("repo").join(".git").display()));
            let handle =
                open_reference_lock_no_follow(&aliased_git, Path::new("refs/heads/main.lock"))?;
            let pinned_id = file_identity_from_file(handle.file())?;
            let direct_id = file_identity_no_follow(&lock_path)?;
            assert_eq!(pinned_id, direct_id);
            assert!(
                handle
                    .parent_final_path()
                    .to_string_lossy()
                    .starts_with(r"\\?\Volume{"),
                "expected volume-GUID canonical parent path, got {}",
                handle.parent_final_path().display()
            );
            assert_eq!(
                file_identity_no_follow(&handle.parent_final_path().join("main.lock"))?,
                direct_id
            );

            let competing = open_reference_file(
                &heads,
                DELETE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            );
            let error = competing.as_ref().err().and_then(io::Error::raw_os_error);
            drop(competing);
            drop(handle);
            let _ = std::fs::remove_dir(&junction);
            let _ = std::fs::remove_dir_all(&alias_root);
            let _ = std::fs::remove_dir_all(&physical);
            assert_eq!(error, Some(ERROR_SHARING_VIOLATION as i32));
            Ok(())
        }

        #[test]
        fn reference_lock_rejects_reparse_point_at_anchor_with_trailing_separator() -> io::Result<()>
        {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let sequence = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "soda-reflock-anchor-junc-{}-{unique}-{sequence}",
                std::process::id()
            ));
            let target_git = root.join("target-git");
            std::fs::create_dir_all(&target_git)?;
            std::fs::write(target_git.join("HEAD.lock"), [])?;

            let redirected_git = root.join(".git");
            let status = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&redirected_git)
                .arg(&target_git)
                .status()?;
            assert!(status.success());

            let trailing = PathBuf::from(format!("{}\\", redirected_git.display()));
            let result = open_reference_lock_no_follow(&trailing, Path::new("HEAD.lock"));
            let _ = std::fs::remove_dir(&redirected_git);
            let _ = std::fs::remove_dir_all(&root);
            let error = match result {
                Ok(_) => {
                    return Err(io::Error::other(
                        "redirected anchor directory should be rejected",
                    ))
                }
                Err(error) => error,
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert!(error.to_string().contains("reparse point"));
            Ok(())
        }

        #[test]
        fn delete_if_identity_matches_unlinks_name_while_reader_handle_is_open() -> io::Result<()> {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let sequence = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
            let parent = std::env::temp_dir().join(format!(
                "soda-posix-delete-reclaim-{}-{unique}-{sequence}",
                std::process::id()
            ));
            std::fs::create_dir(&parent)?;
            let path = parent.join("index.lock");
            std::fs::write(&path, b"dead soda lock")?;
            let expected = file_identity_no_follow(&path)?;

            // WHY: Simulate a losing thread inspecting index.lock via file_identity_no_follow
            // at the exact instant the winning reclaimer deletes and recreates index.lock.
            let reader = open_reference_file(
                &path,
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            )?;

            let deleted = delete_if_identity_matches(&path, &expected)?;
            assert!(deleted);

            let recreated = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path);

            drop(reader);
            let recreated = recreated?;
            drop(recreated);
            std::fs::remove_dir_all(&parent)?;
            Ok(())
        }
    }
}

#[cfg(windows)]
pub use imp::{
    delete_if_identity_matches, delete_open_file, file_identity_from_file, file_identity_no_follow,
    open_exclusive_if_identity_matches, open_reference_lock_no_follow,
};

#[cfg(not(windows))]
pub fn open_reference_lock_no_follow(
    _anchor_dir: &Path,
    _relative_lock: &Path,
) -> io::Result<ReferenceLockHandle> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows reference lock handles are unavailable",
    ))
}

#[cfg(not(windows))]
pub fn open_exclusive_if_identity_matches(
    _anchor_dir: &Path,
    _relative_lock: &Path,
    _expected: &WindowsFileIdentity,
) -> io::Result<Option<ReferenceLockHandle>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "exclusive Windows file ownership verification is unavailable on this platform",
    ))
}

#[cfg(not(windows))]
pub fn delete_open_file(_file: &File) -> io::Result<bool> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows handle-based deletion is unavailable on this platform",
    ))
}

#[cfg(not(windows))]
pub fn file_identity_from_file(_file: &File) -> io::Result<WindowsFileIdentity> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows file identity is unavailable on this platform",
    ))
}

#[cfg(not(windows))]
pub fn file_identity_no_follow(_path: &Path) -> io::Result<WindowsFileIdentity> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows file identity is unavailable on this platform",
    ))
}

#[cfg(not(windows))]
pub fn delete_if_identity_matches(
    _path: &Path,
    _expected: &WindowsFileIdentity,
) -> io::Result<bool> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows file identity is unavailable on this platform",
    ))
}
