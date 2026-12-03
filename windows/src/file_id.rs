//! Cross-handle Windows file-instance identity helpers for lock reclamation.
//!
//! Uses `GetFileInformationByHandleEx(FileIdInfo)` (128-bit NTFS/ReFS file ID
//! with sequence number + 64-bit volume serial) and falls back to
//! `GetFileInformationByHandle` on filesystems that do not support `FileIdInfo`.

use std::fs::File;
#[cfg(not(windows))]
use std::io;
#[cfg(not(windows))]
use std::path::Path;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowsFileIdentity {
    pub volume_serial: u64,
    pub file_id: String,
}

/// Pins a reference lock and its non-redirected parent directories.
pub struct ReferenceLockHandle {
    file: File,
    _parents: Vec<File>,
}

impl ReferenceLockHandle {
    pub fn file(&self) -> &File {
        &self.file
    }
}

#[cfg(windows)]
mod imp {
    use super::{ReferenceLockHandle, WindowsFileIdentity};
    use std::fs::File;
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::Path;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER,
        ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FileDispositionInfo, FileDispositionInfoEx, FileIdInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx, SetFileInformationByHandle,
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO,
        FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_ID_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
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
        path: &Path,
        expected: &WindowsFileIdentity,
    ) -> io::Result<Option<ReferenceLockHandle>> {
        let handle = match open_reference_lock(path, true) {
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

    /// Opens one non-redirected file instance for metadata and identity inspection.
    pub fn open_reference_lock_no_follow(path: &Path) -> io::Result<ReferenceLockHandle> {
        open_reference_lock(path, false)
    }

    fn open_reference_lock(path: &Path, exclusive: bool) -> io::Result<ReferenceLockHandle> {
        let absolute = std::path::absolute(path)?;
        let parent = absolute.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "reference lock has no parent")
        })?;
        let mut ancestors = parent.ancestors().collect::<Vec<_>>();
        ancestors.reverse();
        let mut parents = Vec::new();
        for path in ancestors {
            // INVARIANT: Deny directory writes and renames until the final file handle closes.
            let directory = open_reference_file(
                path,
                FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ,
            )?;
            reject_reparse_point(&directory)?;
            parents.push(directory);
        }
        let (access, share) = if exclusive {
            (DELETE | FILE_READ_ATTRIBUTES, 0)
        } else {
            (
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            )
        };
        let file = open_reference_file(&absolute, access, share)?;
        reject_reparse_point(&file)?;
        Ok(ReferenceLockHandle {
            file,
            _parents: parents,
        })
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

        #[test]
        fn reference_ancestor_pin_blocks_competing_delete_access() -> io::Result<()> {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let parent = std::env::temp_dir().join(format!(
                "soda-reference-ancestor-{}-{unique}",
                std::process::id()
            ));
            std::fs::create_dir(&parent)?;
            let path = parent.join("main.lock");
            std::fs::write(&path, [])?;
            let handle = open_reference_lock_no_follow(&path)?;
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
        fn delete_if_identity_matches_unlinks_name_while_reader_handle_is_open() -> io::Result<()> {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let parent = std::env::temp_dir().join(format!(
                "soda-posix-delete-reclaim-{}-{unique}",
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
pub fn open_reference_lock_no_follow(_path: &Path) -> io::Result<ReferenceLockHandle> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows reference lock handles are unavailable",
    ))
}

#[cfg(not(windows))]
pub fn open_exclusive_if_identity_matches(
    _path: &Path,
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
