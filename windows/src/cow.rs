//! Windows ReFS block cloning primitives for copy-on-write sidequest worktrees.
//!
//! Block cloning (`FSCTL_DUPLICATE_EXTENTS_TO_FILE`) shares clusters between
//! regular files on the same ReFS volume (including Windows Dev Drive). Files
//! shorter than one cluster are copied directly so ReFS keeps them resident in
//! volume metadata instead of allocating private clusters on both files.

use std::fs::File;
use std::io;
use std::path::Path;

/// Windows requires each `FSCTL_DUPLICATE_EXTENTS_TO_FILE` request to stay below 4 GiB.
pub const MAX_CLONE_BYTES: u64 = (4 << 30) - (1 << 20);

/// Fixed 64 KiB buffer for chunked donor byte verification (matches ReFS 64 KiB cluster size).
pub const COMPARE_CHUNK_BYTES: usize = 64 * 1024;

/// Volume capabilities and identity used to decide whether two paths share a ReFS volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeInfo {
    pub volume_serial: u32,
    pub supports_block_cloning: bool,
}

/// Git-compatible file timestamps and byte size read from an open file handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStat {
    pub ctime_seconds: i32,
    pub ctime_nanoseconds: u32,
    pub mtime_seconds: i32,
    pub mtime_nanoseconds: u32,
    pub file_size: u64,
}

/// Result of materializing one regular file through the ReFS CoW primitive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneOutcome {
    BlockCloned { bytes: u64, cluster_size: u32 },
    CopiedResident { bytes: u64 },
    Empty,
}

/// Allocated physical cluster run reported by `FSCTL_GET_RETRIEVAL_POINTERS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileExtent {
    pub vcn: i64,
    pub lcn: i64,
    pub cluster_count: u64,
}

/// Cluster-sharing comparison between two files' physical retrieval extents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedExtentsSummary {
    pub shared_clusters: u64,
    pub source_clusters: u64,
    pub destination_clusters: u64,
}

/// Returns the full-cluster byte count eligible for ReFS extent sharing.
///
/// ReFS shares full clusters via `FSCTL_DUPLICATE_EXTENTS_TO_FILE` and keeps
/// any partial trailing cluster private to each file.
pub const fn shared_bytes_for_file(bytes: u64, cluster_size: u32) -> u64 {
    if cluster_size == 0 {
        return 0;
    }
    let cluster = cluster_size as u64;
    (bytes / cluster) * cluster
}

/// Computes the count of physical clusters (LCNs) shared between two extent lists.
pub fn count_shared_extents(
    source: &[FileExtent],
    destination: &[FileExtent],
) -> SharedExtentsSummary {
    fn allocated_ranges(extents: &[FileExtent]) -> (Vec<(i64, i64)>, u64) {
        let mut ranges = Vec::new();
        let mut total = 0u64;
        for extent in extents {
            if extent.lcn < 0 || extent.cluster_count == 0 {
                continue;
            }
            let Ok(count_i64) = i64::try_from(extent.cluster_count) else {
                continue;
            };
            let end = extent.lcn.saturating_add(count_i64);
            if end > extent.lcn {
                ranges.push((extent.lcn, end));
                total = total.saturating_add((end - extent.lcn) as u64);
            }
        }
        ranges.sort_unstable();
        let mut merged: Vec<(i64, i64)> = Vec::with_capacity(ranges.len());
        for (start, end) in ranges {
            if let Some(last) = merged.last_mut() {
                if start <= last.1 {
                    last.1 = last.1.max(end);
                    continue;
                }
            }
            merged.push((start, end));
        }
        (merged, total)
    }

    let (src_ranges, source_clusters) = allocated_ranges(source);
    let (dst_ranges, destination_clusters) = allocated_ranges(destination);
    let mut shared_clusters = 0u64;
    let mut i = 0usize;
    let mut j = 0usize;
    while i < src_ranges.len() && j < dst_ranges.len() {
        let (s0, s1) = src_ranges[i];
        let (d0, d1) = dst_ranges[j];
        let start = s0.max(d0);
        let end = s1.min(d1);
        if start < end {
            shared_clusters = shared_clusters.saturating_add((end - start) as u64);
        }
        if s1 < d1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    SharedExtentsSummary {
        shared_clusters,
        source_clusters,
        destination_clusters,
    }
}

/// Converts a Windows `FILETIME` (100 ns ticks since 1601-01-01) into Git's Unix
/// timestamp representation.
pub const fn unix_time_from_filetime(filetime: u64) -> (i32, u32) {
    const UNIX_EPOCH_AS_FILETIME: u64 = 116_444_736_000_000_000;
    let ticks = filetime.saturating_sub(UNIX_EPOCH_AS_FILETIME);
    let seconds = (ticks / 10_000_000) as u32 as i32;
    let nanoseconds = ((ticks % 10_000_000) * 100) as u32;
    (seconds, nanoseconds)
}

/// Plans cluster-aligned `(offset, byte_count)` duplicate-extents chunks for a
/// file of `length` bytes on a volume with `cluster_size`-byte clusters.
pub fn plan_duplicate_chunks(length: u64, cluster_size: u32) -> io::Result<Vec<(u64, u64)>> {
    let cluster = u64::from(cluster_size);
    if cluster == 0 || !cluster.is_power_of_two() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid ReFS cluster size {cluster}"),
        ));
    }
    let rounded = length
        .checked_add(cluster - 1)
        .map(|value| (value / cluster) * cluster)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "file length overflow"))?;
    let step = (MAX_CLONE_BYTES / cluster) * cluster;
    if step == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("ReFS cluster size {cluster} exceeds maximum clone chunk size"),
        ));
    }
    let mut chunks = Vec::new();
    let mut offset = 0u64;
    while offset < rounded {
        let count = (rounded - offset).min(step);
        chunks.push((offset, count));
        offset += count;
    }
    Ok(chunks)
}

#[cfg(windows)]
mod platform {
    use super::{
        plan_duplicate_chunks, unix_time_from_filetime, CloneOutcome, FileExtent, FileStat,
        VolumeInfo,
    };
    use std::ffi::{c_void, OsString};
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, Write};
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::{Component, Path, PathBuf};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{ERROR_HANDLE_EOF, ERROR_MORE_DATA, FILETIME};
    use windows_sys::Win32::Storage::FileSystem::{
        FileEndOfFileInfo, GetFileInformationByHandle, GetFinalPathNameByHandleW,
        GetVolumeInformationByHandleW, SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE,
        FILE_END_OF_FILE_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    use windows_sys::Win32::System::Ioctl::{
        CHECKSUM_TYPE_NONE, DUPLICATE_EXTENTS_DATA, FSCTL_DUPLICATE_EXTENTS_TO_FILE,
        FSCTL_GET_INTEGRITY_INFORMATION, FSCTL_GET_INTEGRITY_INFORMATION_BUFFER,
        FSCTL_GET_RETRIEVAL_POINTERS, FSCTL_SET_INTEGRITY_INFORMATION,
        FSCTL_SET_INTEGRITY_INFORMATION_BUFFER, FSCTL_SET_SPARSE, RETRIEVAL_POINTERS_BUFFER,
        STARTING_VCN_INPUT_BUFFER,
    };
    use windows_sys::Win32::System::SystemServices::FILE_SUPPORTS_BLOCK_REFCOUNTING;
    use windows_sys::Win32::System::IO::DeviceIoControl;

    pub fn probe_volume(path: &Path) -> io::Result<VolumeInfo> {
        // Follow mount points so a Dev Drive mounted at a folder reports the
        // mounted ReFS volume rather than the host volume.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let info = file_information(&file)?;
        let supports_block_cloning = supports_block_cloning(&file)?;
        Ok(VolumeInfo {
            volume_serial: info.dwVolumeSerialNumber,
            supports_block_cloning,
        })
    }

    pub fn open_directory_locked(path: &Path) -> io::Result<File> {
        // Follow mount points on the worktree root so Dev Drives mounted at a
        // folder work, while every relative child component still rejects reparse points.
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let info = file_information(&file)?;
        if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a directory: {}", path.display()),
            ));
        }
        Ok(file)
    }

    pub fn open_relative_regular_file_locked(root: &File, relative: &Path) -> io::Result<File> {
        let mut parent = root.try_clone()?;
        let mut components = relative.components().peekable();
        if components.peek().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty tracked relative path",
            ));
        }
        while let Some(component) = components.next() {
            let Component::Normal(name) = component else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unsafe relative path: {}", relative.display()),
                ));
            };
            let leaf = components.peek().is_none();
            let path = final_path(&parent)?.join(name);
            let mut options = OpenOptions::new();
            options.read(true);
            let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
            if leaf {
                // Denying concurrent write and delete shares prevents a writer
                // from mutating the donor between stat checks and block cloning.
                options.share_mode(FILE_SHARE_READ);
            } else {
                options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
                flags |= FILE_FLAG_BACKUP_SEMANTICS;
            }
            let file = options.custom_flags(flags).open(&path)?;
            let info = file_information(&file)?;
            if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("path component is a reparse point: {}", path.display()),
                ));
            }
            let is_dir = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
            if leaf {
                if is_dir {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("leaf path is a directory: {}", path.display()),
                    ));
                }
            } else if !is_dir {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("parent component is not a directory: {}", path.display()),
                ));
            }
            parent = file;
        }
        Ok(parent)
    }

    pub fn open_file_stat(file: &File) -> io::Result<FileStat> {
        let info = file_information(file)?;
        let (ctime_seconds, ctime_nanoseconds) =
            unix_time_from_filetime(filetime_to_u64(info.ftCreationTime));
        let (mtime_seconds, mtime_nanoseconds) =
            unix_time_from_filetime(filetime_to_u64(info.ftLastWriteTime));
        let file_size = u64::from(info.nFileSizeHigh) << 32 | u64::from(info.nFileSizeLow);
        Ok(FileStat {
            ctime_seconds,
            ctime_nanoseconds,
            mtime_seconds,
            mtime_nanoseconds,
            file_size,
        })
    }

    pub fn clone_open_file(
        source: &File,
        destination: &Path,
    ) -> io::Result<(CloneOutcome, FileStat)> {
        let metadata = source.metadata()?;
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "source is not a regular file",
            ));
        }
        if !supports_block_cloning(source)? {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "volume does not support block cloning",
            ));
        }
        let integrity = integrity_information(source)?;
        let destination_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(destination)?;
        let result = populate_cloned_destination(
            source,
            &destination_file,
            metadata.file_attributes(),
            metadata.file_size(),
            integrity,
        );
        match result {
            Ok(outcome) => {
                let stat = open_file_stat(&destination_file)?;
                Ok((outcome, stat))
            }
            Err(error) => {
                drop(destination_file);
                let _ = fs::remove_file(destination);
                Err(error)
            }
        }
    }

    pub fn read_open_file_all(file: &File, expected_length: u64) -> io::Result<Vec<u8>> {
        let capacity = usize::try_from(expected_length)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "file too large to buffer"))?;
        let mut bytes = vec![0u8; capacity];
        let mut offset = 0usize;
        while offset < bytes.len() {
            let read = file.seek_read(&mut bytes[offset..], offset as u64)?;
            if read == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "source file shrank while being read",
                ));
            }
            offset += read;
        }
        let mut extra = [0u8; 1];
        if file.seek_read(&mut extra, expected_length)? != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "source file grew while being read",
            ));
        }
        Ok(bytes)
    }

    pub fn open_file_matches_bytes(file: &File, expected: &[u8]) -> io::Result<bool> {
        let mut buf = vec![0u8; super::COMPARE_CHUNK_BYTES];
        let mut offset = 0usize;
        while offset < expected.len() {
            let want = (expected.len() - offset).min(buf.len());
            let read = file.seek_read(&mut buf[..want], offset as u64)?;
            if read == 0 {
                return Ok(false);
            }
            if buf[..read] != expected[offset..offset + read] {
                return Ok(false);
            }
            offset += read;
        }
        let mut extra = [0u8; 1];
        Ok(file.seek_read(&mut extra, expected.len() as u64)? == 0)
    }

    fn populate_cloned_destination(
        source: &File,
        destination: &File,
        source_attributes: u32,
        length: u64,
        integrity: FSCTL_GET_INTEGRITY_INFORMATION_BUFFER,
    ) -> io::Result<CloneOutcome> {
        // ReFS requires equal sparse and integrity settings between donor and target.
        if source_attributes & FILE_ATTRIBUTE_SPARSE_FILE != 0 {
            control::<(), ()>(destination, FSCTL_SET_SPARSE, None, None)?;
        }
        if integrity.ChecksumAlgorithm != CHECKSUM_TYPE_NONE as u16 {
            let settings = FSCTL_SET_INTEGRITY_INFORMATION_BUFFER {
                ChecksumAlgorithm: integrity.ChecksumAlgorithm,
                Reserved: integrity.Reserved,
                Flags: integrity.Flags,
            };
            control::<_, ()>(
                destination,
                FSCTL_SET_INTEGRITY_INFORMATION,
                Some(&settings),
                None,
            )?;
        }
        if length == 0 {
            return Ok(CloneOutcome::Empty);
        }
        if length < u64::from(integrity.ClusterSizeInBytes) {
            copy_bytes(source, destination, length)?;
            return Ok(CloneOutcome::CopiedResident { bytes: length });
        }
        set_end_of_file(destination, length)?;
        duplicate_extents(source, destination, length, integrity.ClusterSizeInBytes)?;
        Ok(CloneOutcome::BlockCloned {
            bytes: length,
            cluster_size: integrity.ClusterSizeInBytes,
        })
    }

    fn copy_bytes(source: &File, destination: &File, length: u64) -> io::Result<()> {
        let bytes = read_open_file_all(source, length)?;
        let mut writer = destination;
        writer.write_all(&bytes)
    }

    fn duplicate_extents(
        source: &File,
        destination: &File,
        length: u64,
        cluster_size: u32,
    ) -> io::Result<()> {
        for (offset, count) in plan_duplicate_chunks(length, cluster_size)? {
            let source_offset = i64::try_from(offset)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "offset overflow"))?;
            let byte_count = i64::try_from(count)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "byte count overflow"))?;
            let request = DUPLICATE_EXTENTS_DATA {
                FileHandle: source.as_raw_handle(),
                SourceFileOffset: source_offset,
                TargetFileOffset: source_offset,
                ByteCount: byte_count,
            };
            control::<_, ()>(
                destination,
                FSCTL_DUPLICATE_EXTENTS_TO_FILE,
                Some(&request),
                None,
            )?;
        }
        Ok(())
    }

    fn integrity_information(file: &File) -> io::Result<FSCTL_GET_INTEGRITY_INFORMATION_BUFFER> {
        // SAFETY: zero-initialized POD output buffer for FSCTL_GET_INTEGRITY_INFORMATION.
        let mut buffer: FSCTL_GET_INTEGRITY_INFORMATION_BUFFER = unsafe { zeroed() };
        control::<(), _>(
            file,
            FSCTL_GET_INTEGRITY_INFORMATION,
            None,
            Some(&mut buffer),
        )?;
        Ok(buffer)
    }

    fn supports_block_cloning(file: &File) -> io::Result<bool> {
        let mut flags = 0u32;
        // SAFETY: live file handle; zero-length name buffers are never written.
        let result = unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                &mut flags,
                null_mut(),
                0,
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(flags & FILE_SUPPORTS_BLOCK_REFCOUNTING != 0)
    }

    fn set_end_of_file(file: &File, length: u64) -> io::Result<()> {
        let end_of_file = i64::try_from(length)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "file length overflow"))?;
        let info = FILE_END_OF_FILE_INFO {
            EndOfFile: end_of_file,
        };
        // SAFETY: live handle and properly sized FILE_END_OF_FILE_INFO buffer.
        let result = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileEndOfFileInfo,
                (&raw const info).cast(),
                size_of::<FILE_END_OF_FILE_INFO>() as u32,
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn file_information(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
        // SAFETY: zero-initialized POD output buffer for GetFileInformationByHandle.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        // SAFETY: live file handle and valid mutable output struct.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info)
    }

    fn final_path(file: &File) -> io::Result<PathBuf> {
        let mut buffer = vec![0u16; 512];
        loop {
            // SAFETY: live handle and writable UTF-16 buffer of `buffer.len()` units.
            let written = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    0,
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

    fn control<I, O>(
        file: &File,
        code: u32,
        input: Option<&I>,
        output: Option<&mut O>,
    ) -> io::Result<()> {
        let (input_ptr, input_size) = input.map_or((null(), 0), |value| {
            ((value as *const I).cast::<c_void>(), size_of::<I>() as u32)
        });
        let (output_ptr, output_size) = output.map_or((null_mut(), 0), |value| {
            ((value as *mut O).cast::<c_void>(), size_of::<O>() as u32)
        });
        let mut returned = 0u32;
        // SAFETY: synchronous DeviceIoControl with live handle and caller-typed buffers.
        let result = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                code,
                input_ptr,
                input_size,
                output_ptr,
                output_size,
                &mut returned,
                null_mut(),
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn file_extents(file: &File) -> io::Result<Vec<FileExtent>> {
        // WHY: 64 extents per ioctl covers typical files in one call while looping on ERROR_MORE_DATA.
        const EXTENTS_PER_CALL: usize = 64;
        const EXTENT_STRIDE_U64: usize = 2;
        const HEADER_U64: usize = 2;
        let mut raw_buf = vec![0u64; HEADER_U64 + EXTENTS_PER_CALL * EXTENT_STRIDE_U64];
        let out_bytes = (raw_buf.len() * size_of::<u64>()) as u32;
        let mut extents = Vec::new();
        let mut starting_vcn = 0i64;

        loop {
            let input = STARTING_VCN_INPUT_BUFFER {
                StartingVcn: starting_vcn,
            };
            let mut returned = 0u32;
            // SAFETY: raw_buf is 8-byte aligned and sized for RETRIEVAL_POINTERS_BUFFER plus EXTENTS_PER_CALL entries.
            let ok = unsafe {
                DeviceIoControl(
                    file.as_raw_handle(),
                    FSCTL_GET_RETRIEVAL_POINTERS,
                    (&raw const input).cast::<c_void>(),
                    size_of::<STARTING_VCN_INPUT_BUFFER>() as u32,
                    raw_buf.as_mut_ptr().cast::<c_void>(),
                    out_bytes,
                    &mut returned,
                    null_mut(),
                )
            };
            let more_data = if ok != 0 {
                false
            } else {
                let err = io::Error::last_os_error();
                match err.raw_os_error().map(|code| code as u32) {
                    Some(code) if code == ERROR_MORE_DATA => true,
                    Some(code) if code == ERROR_HANDLE_EOF => break,
                    _ => return Err(err),
                }
            };

            // SAFETY: DeviceIoControl populated RETRIEVAL_POINTERS_BUFFER header and ExtentCount i64 pairs in raw_buf.
            let header = unsafe { &*(raw_buf.as_ptr().cast::<RETRIEVAL_POINTERS_BUFFER>()) };
            let count = (header.ExtentCount as usize).min(EXTENTS_PER_CALL);
            let mut cur_vcn = header.StartingVcn;
            let entries_ptr = (&raw const header.Extents).cast::<i64>();
            for idx in 0..count {
                // SAFETY: Each entry is two i64s (NextVcn, Lcn) within raw_buf's EXTENTS_PER_CALL allocation.
                let next_vcn = unsafe { *entries_ptr.add(idx * 2) };
                let lcn = unsafe { *entries_ptr.add(idx * 2 + 1) };
                if next_vcn > cur_vcn && lcn >= 0 {
                    extents.push(FileExtent {
                        vcn: cur_vcn,
                        lcn,
                        cluster_count: (next_vcn - cur_vcn) as u64,
                    });
                }
                cur_vcn = next_vcn;
            }
            if !more_data || count == 0 || cur_vcn <= starting_vcn {
                break;
            }
            starting_vcn = cur_vcn;
        }
        Ok(extents)
    }

    const fn filetime_to_u64(time: FILETIME) -> u64 {
        (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{CloneOutcome, FileExtent, FileStat, VolumeInfo};
    use std::fs::File;
    use std::io;
    use std::path::Path;

    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "ReFS block cloning is only available on Windows",
        )
    }

    pub fn probe_volume(_path: &Path) -> io::Result<VolumeInfo> {
        Err(unsupported())
    }

    pub fn open_directory_locked(_path: &Path) -> io::Result<File> {
        Err(unsupported())
    }

    pub fn open_relative_regular_file_locked(_root: &File, _relative: &Path) -> io::Result<File> {
        Err(unsupported())
    }

    pub fn open_file_stat(_file: &File) -> io::Result<FileStat> {
        Err(unsupported())
    }

    pub fn clone_open_file(
        _source: &File,
        _destination: &Path,
    ) -> io::Result<(CloneOutcome, FileStat)> {
        Err(unsupported())
    }

    pub fn read_open_file_all(_file: &File, _expected_length: u64) -> io::Result<Vec<u8>> {
        Err(unsupported())
    }

    pub fn open_file_matches_bytes(_file: &File, _expected: &[u8]) -> io::Result<bool> {
        Err(unsupported())
    }

    pub fn file_extents(_file: &File) -> io::Result<Vec<FileExtent>> {
        Err(unsupported())
    }
}

/// Probes the volume backing `path` (following mount points) for block-cloning support and serial.
pub fn probe_volume(path: &Path) -> io::Result<VolumeInfo> {
    platform::probe_volume(path)
}

/// Opens a real directory handle denying deletion while the handle is held.
pub fn open_directory_locked(path: &Path) -> io::Result<File> {
    platform::open_directory_locked(path)
}

/// Opens `relative` beneath `root` without following any reparse point and denies concurrent writes.
pub fn open_relative_regular_file_locked(root: &File, relative: &Path) -> io::Result<File> {
    platform::open_relative_regular_file_locked(root, relative)
}

/// Reads Git-compatible file timestamps and size from an open file handle.
pub fn open_file_stat(file: &File) -> io::Result<FileStat> {
    platform::open_file_stat(file)
}

/// Clones an already-open donor regular file into a new destination file on the same ReFS volume.
pub fn clone_open_file(source: &File, destination: &Path) -> io::Result<(CloneOutcome, FileStat)> {
    platform::clone_open_file(source, destination)
}

/// Reads all `expected_length` bytes from an open file handle using positional reads.
pub fn read_open_file_all(file: &File, expected_length: u64) -> io::Result<Vec<u8>> {
    platform::read_open_file_all(file, expected_length)
}

/// Compares an open file handle against `expected` in fixed 64 KiB chunks, stopping on first mismatch.
pub fn open_file_matches_bytes(file: &File, expected: &[u8]) -> io::Result<bool> {
    platform::open_file_matches_bytes(file, expected)
}

/// Queries allocated physical extents for an open file handle via `FSCTL_GET_RETRIEVAL_POINTERS`.
pub fn file_extents(file: &File) -> io::Result<Vec<FileExtent>> {
    platform::file_extents(file)
}

/// Compares the physical extents of two open files to measure actual ReFS cluster sharing.
pub fn compare_file_extents(source: &File, destination: &File) -> io::Result<SharedExtentsSummary> {
    let source_extents = file_extents(source)?;
    let destination_extents = file_extents(destination)?;
    Ok(count_shared_extents(&source_extents, &destination_extents))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_filetime_to_git_unix_time() {
        assert_eq!(unix_time_from_filetime(116_444_736_000_000_000), (0, 0));
        assert_eq!(
            unix_time_from_filetime(116_444_736_000_000_000 + 12_345_678),
            (1, 234_567_800)
        );
    }

    #[test]
    fn plans_cluster_aligned_chunks_under_four_gib() {
        let cluster = 65_536u32;
        assert_eq!(
            plan_duplicate_chunks(70_001, cluster).expect("partial tail cluster"),
            vec![(0, 131_072)]
        );
        assert_eq!(
            plan_duplicate_chunks(65_536, cluster).expect("exact cluster"),
            vec![(0, 65_536)]
        );

        let large = MAX_CLONE_BYTES + 100_000;
        let chunks = plan_duplicate_chunks(large, cluster).expect("multi-chunk");
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0], (0, MAX_CLONE_BYTES));
        assert_eq!(chunks[1], (MAX_CLONE_BYTES, 131_072));
        assert!(chunks.iter().all(|(_, count)| *count <= MAX_CLONE_BYTES));
    }

    #[test]
    fn rejects_non_power_of_two_cluster_sizes() {
        assert!(plan_duplicate_chunks(10_000, 0).is_err());
        assert!(plan_duplicate_chunks(10_000, 3_000).is_err());
    }

    #[test]
    fn counts_shared_physical_extents_and_tail_cluster_bytes() {
        assert_eq!(shared_bytes_for_file(70_001, 65_536), 65_536);
        assert_eq!(shared_bytes_for_file(131_072, 65_536), 131_072);
        assert_eq!(shared_bytes_for_file(4_096, 65_536), 0);

        let source = vec![
            FileExtent {
                vcn: 0,
                lcn: 100,
                cluster_count: 10,
            },
            FileExtent {
                vcn: 10,
                lcn: 200,
                cluster_count: 5,
            },
        ];
        let cloned_with_private_tail = vec![
            FileExtent {
                vcn: 0,
                lcn: 100,
                cluster_count: 10,
            },
            FileExtent {
                vcn: 10,
                lcn: 200,
                cluster_count: 4,
            },
            FileExtent {
                vcn: 14,
                lcn: 900,
                cluster_count: 1,
            },
        ];
        assert_eq!(
            count_shared_extents(&source, &cloned_with_private_tail),
            SharedExtentsSummary {
                shared_clusters: 14,
                source_clusters: 15,
                destination_clusters: 15,
            }
        );

        let disjoint = vec![FileExtent {
            vcn: 0,
            lcn: 500,
            cluster_count: 15,
        }];
        assert_eq!(
            count_shared_extents(&source, &disjoint),
            SharedExtentsSummary {
                shared_clusters: 0,
                source_clusters: 15,
                destination_clusters: 15,
            }
        );
    }

    #[cfg(windows)]
    #[test]
    fn probes_volume_and_handles_ntfs_or_refs_cleanly() {
        use std::fs;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let sequence = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "soda-win-cow-{}-{stamp}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        let nested = dir.join("nested");
        fs::create_dir_all(&nested).expect("create nested dir");

        let source_path = nested.join("payload.bin");
        let payload: Vec<u8> = (0..70_001u32).map(|index| (index % 251) as u8).collect();
        fs::write(&source_path, &payload).expect("write source");

        let root_vol = probe_volume(&dir).expect("probe root volume");
        let nested_vol = probe_volume(&nested).expect("probe nested volume");
        assert_eq!(root_vol.volume_serial, nested_vol.volume_serial);

        let root_handle = open_directory_locked(&dir).expect("open locked dir");
        let source_handle =
            open_relative_regular_file_locked(&root_handle, Path::new("nested\\payload.bin"))
                .expect("open relative file");
        let stat = open_file_stat(&source_handle).expect("stat file");
        assert_eq!(stat.file_size, payload.len() as u64);
        assert_eq!(
            read_open_file_all(&source_handle, stat.file_size).expect("read bytes"),
            payload
        );
        assert!(open_file_matches_bytes(&source_handle, &payload).expect("exact match"));
        let mut mutated = payload.clone();
        mutated[0] ^= 0xff;
        assert!(!open_file_matches_bytes(&source_handle, &mutated).expect("head mismatch"));
        let mut tail_mutated = payload.clone();
        let last = tail_mutated.len() - 1;
        tail_mutated[last] ^= 0xff;
        assert!(!open_file_matches_bytes(&source_handle, &tail_mutated).expect("tail mismatch"));
        assert!(
            !open_file_matches_bytes(&source_handle, &payload[..payload.len() - 1])
                .expect("shorter expected must fail")
        );

        let dest_path = dir.join("cloned.bin");
        match clone_open_file(&source_handle, &dest_path) {
            Ok((outcome, dest_stat)) => {
                assert!(root_vol.supports_block_cloning);
                assert!(matches!(outcome, CloneOutcome::BlockCloned { .. }));
                assert_eq!(dest_stat.file_size, payload.len() as u64);
                assert_eq!(fs::read(&dest_path).expect("read clone"), payload);
                let cloned_handle = File::open(&dest_path).expect("open cloned file");
                let shared = compare_file_extents(&source_handle, &cloned_handle)
                    .expect("compare cloned extents");
                assert!(
                    shared.shared_clusters > 0,
                    "expected ReFS block clone to share clusters: {shared:?}"
                );
                drop(cloned_handle);
                let copy_path = dir.join("plain-copy.bin");
                fs::write(&copy_path, &payload).expect("write plain copy");
                let copy_handle = File::open(&copy_path).expect("open plain copy");
                let disjoint = compare_file_extents(&source_handle, &copy_handle)
                    .expect("compare plain copy extents");
                assert_eq!(disjoint.shared_clusters, 0);
                drop(copy_handle);
                fs::write(&dest_path, b"mutated").expect("private write");
                assert_eq!(fs::read(&source_path).expect("source intact"), payload);
            }
            Err(error) => {
                assert!(
                    !root_vol.supports_block_cloning,
                    "unexpected error: {error}"
                );
                assert_eq!(error.kind(), io::ErrorKind::Unsupported);
                assert!(!dest_path.exists());
            }
        }

        drop(source_handle);
        drop(root_handle);
        let _ = fs::remove_dir_all(&dir);
    }
}
