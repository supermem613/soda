//! Cross-handle Windows file-instance identity helpers for lock reclamation.
//!
//! Uses `GetFileInformationByHandleEx(FileIdInfo)` (128-bit NTFS/ReFS file ID
//! with sequence number + 64-bit volume serial) and falls back to
//! `GetFileInformationByHandle` on filesystems that do not support `FileIdInfo`.

#[cfg(not(windows))]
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

#[cfg(windows)]
mod imp {
    use super::WindowsFileIdentity;
    use std::fs::File;
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FileDispositionInfo, FileIdInfo, GetFileInformationByHandle,
        GetFileInformationByHandleEx, SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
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
        let owned = OwnedHandle(handle);
        let actual = identity_from_raw_handle(owned.0)?;
        if &actual != expected {
            return Ok(false);
        }
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        let ok = unsafe {
            SetFileInformationByHandle(
                owned.0,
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
}

#[cfg(windows)]
pub use imp::{delete_if_identity_matches, file_identity_from_file, file_identity_no_follow};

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
