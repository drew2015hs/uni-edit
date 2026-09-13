// Stable filesystem snapshots and fail-closed metadata gates for mutation paths.
//
// The snapshot is captured from one open handle, then compared with the path's
// current identity. Publication code reuses the same version key at its final
// optimistic-concurrency barrier (ADR-0014 and ADR-0032).

use crate::{UeResult, UniEditError};
#[cfg(not(windows))]
use std::fs::Metadata;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::Path;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FileIdentity {
    pub first: u64,
    pub second: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileVersion {
    pub identity: Option<FileIdentity>,
    pub size: u64,
    pub modified: i128,
    pub changed: i128,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MetadataSnapshot {
    pub version: FileVersion,
    pub link_count: Option<u64>,
    pub mode: Option<u32>,
    pub owner: Option<u32>,
    pub group: Option<u32>,
    pub flags: u64,
    pub readonly: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileSnapshot {
    pub raw: Vec<u8>,
    pub metadata: MetadataSnapshot,
}

#[cfg(not(windows))]
pub fn read_path_snapshot(path: &Path, initial: bool) -> UeResult<FileSnapshot> {
    let mut handle = File::open(path).map_err(|error| snapshot_error(path, error, initial))?;
    let before = handle
        .metadata()
        .map_err(|error| snapshot_error(path, error, initial))?;
    if !before.is_file() {
        let code = if initial {
            "file_not_found"
        } else {
            "concurrent_modification"
        };
        return Err(UniEditError::new(
            code,
            format!("not a regular file: {}", path.display()),
        ));
    }

    let before = metadata_snapshot(&before);
    let mut raw = Vec::new();
    handle
        .read_to_end(&mut raw)
        .map_err(|error| snapshot_error(path, error, initial))?;
    let after = handle
        .metadata()
        .map_err(|error| snapshot_error(path, error, initial))?;
    let after = metadata_snapshot(&after);
    if before.version != after.version {
        return Err(UniEditError::new(
            "concurrent_modification",
            format!("file changed while being read: {}", path.display()),
        ));
    }

    let linked = fs::metadata(path).map_err(|_| {
        UniEditError::new(
            "concurrent_modification",
            format!("file changed while being read: {}", path.display()),
        )
    })?;
    let linked = metadata_snapshot(&linked);
    if linked.version != after.version {
        return Err(UniEditError::new(
            "concurrent_modification",
            format!("file identity changed while being read: {}", path.display()),
        ));
    }

    Ok(FileSnapshot {
        raw,
        metadata: after,
    })
}

#[cfg(windows)]
pub fn read_path_snapshot(path: &Path, initial: bool) -> UeResult<FileSnapshot> {
    let mut handle = File::open(path).map_err(|error| open_snapshot_error(path, error, initial))?;
    let before_metadata = handle
        .metadata()
        .map_err(|error| snapshot_error(path, error, initial))?;
    if !before_metadata.is_file() {
        let code = if initial {
            "file_not_found"
        } else {
            "concurrent_modification"
        };
        return Err(UniEditError::new(
            code,
            format!("not a regular file: {}", path.display()),
        ));
    }

    let before =
        metadata_snapshot(&handle).map_err(|error| snapshot_error(path, error, initial))?;
    let mut raw = Vec::new();
    handle
        .read_to_end(&mut raw)
        .map_err(|error| snapshot_error(path, error, initial))?;
    let after = metadata_snapshot(&handle).map_err(|error| snapshot_error(path, error, initial))?;
    if before.version != after.version {
        return Err(UniEditError::new(
            "concurrent_modification",
            format!("file changed while being read: {}", path.display()),
        ));
    }

    let linked_handle = File::open(path).map_err(|_| {
        UniEditError::new(
            "concurrent_modification",
            format!("file changed while being read: {}", path.display()),
        )
    })?;
    let linked = metadata_snapshot(&linked_handle).map_err(|_| {
        UniEditError::new(
            "concurrent_modification",
            format!("file changed while being read: {}", path.display()),
        )
    })?;
    if linked.version != after.version {
        return Err(UniEditError::new(
            "concurrent_modification",
            format!("file identity changed while being read: {}", path.display()),
        ));
    }

    Ok(FileSnapshot {
        raw,
        metadata: after,
    })
}

pub fn ensure_supported_metadata(path: &Path, metadata: Option<&MetadataSnapshot>) -> UeResult<()> {
    let metadata = metadata.ok_or_else(|| {
        UniEditError::new(
            "unsupported_metadata",
            format!("missing file metadata snapshot for {}", path.display()),
        )
    })?;
    match metadata.link_count {
        Some(1) => {}
        Some(count) => {
            return Err(UniEditError::new(
                "unsupported_metadata",
                format!(
                    "refusing atomic replacement of hard-linked file ({count} links): {}",
                    path.display()
                ),
            ));
        }
        None => {
            return Err(UniEditError::new(
                "unsupported_metadata",
                format!(
                    "cannot prove single-link metadata for atomic replacement: {}",
                    path.display()
                ),
            ));
        }
    }
    if metadata.flags != 0 {
        return Err(UniEditError::new(
            "unsupported_metadata",
            format!(
                "refusing atomic replacement of file with flags 0x{:x}: {}",
                metadata.flags,
                path.display()
            ),
        ));
    }
    Ok(())
}

pub fn assert_path_unchanged(
    path: &Path,
    expected_raw: &[u8],
    expected_metadata: Option<&MetadataSnapshot>,
) -> UeResult<()> {
    let expected_metadata = expected_metadata.ok_or_else(|| {
        UniEditError::new(
            "concurrent_modification",
            format!("missing file snapshot for {}", path.display()),
        )
    })?;
    let current = read_path_snapshot(path, false)?;
    ensure_supported_metadata(path, Some(&current.metadata))?;
    if current.raw != expected_raw || current.metadata.version != expected_metadata.version {
        return Err(UniEditError::new(
            "concurrent_modification",
            format!("file changed after it was read: {}", path.display()),
        ));
    }
    Ok(())
}

pub fn assert_snapshot_unchanged(
    path: &Path,
    expected_raw: &[u8],
    expected_metadata: Option<&MetadataSnapshot>,
) -> UeResult<()> {
    let expected_metadata = expected_metadata.ok_or_else(|| {
        UniEditError::new(
            "concurrent_modification",
            format!("missing file snapshot for {}", path.display()),
        )
    })?;
    let current = read_path_snapshot(path, false)?;
    if current.raw != expected_raw || current.metadata.version != expected_metadata.version {
        return Err(UniEditError::new(
            "concurrent_modification",
            format!("file changed after it was read: {}", path.display()),
        ));
    }
    Ok(())
}

pub fn same_identity(left: &MetadataSnapshot, right: &MetadataSnapshot) -> bool {
    left.version.identity.is_some() && left.version.identity == right.version.identity
}

#[cfg(windows)]
fn open_snapshot_error(path: &Path, error: std::io::Error, initial: bool) -> UniEditError {
    if matches!(fs::metadata(path), Ok(metadata) if !metadata.is_file()) {
        let code = if initial {
            "file_not_found"
        } else {
            "concurrent_modification"
        };
        return UniEditError::new(code, format!("not a regular file: {}", path.display()));
    }
    snapshot_error(path, error, initial)
}

fn snapshot_error(path: &Path, error: std::io::Error, initial: bool) -> UniEditError {
    let missing = error.kind() == ErrorKind::NotFound;
    let code = if initial {
        if missing {
            "file_not_found"
        } else {
            "read_failed"
        }
    } else {
        "concurrent_modification"
    };
    let message = if missing {
        format!("file not found: {}", path.display())
    } else {
        format!("cannot read {}: {error}", path.display())
    };
    UniEditError::new(code, message)
}

#[cfg(windows)]
pub(crate) fn metadata_snapshot(handle: &File) -> std::io::Result<MetadataSnapshot> {
    platform_metadata_snapshot(handle)
}

#[cfg(not(windows))]
pub(crate) fn metadata_snapshot(metadata: &Metadata) -> MetadataSnapshot {
    platform_metadata_snapshot(metadata)
}

#[cfg(unix)]
fn platform_metadata_snapshot(metadata: &Metadata) -> MetadataSnapshot {
    use std::os::unix::fs::MetadataExt;

    MetadataSnapshot {
        version: FileVersion {
            identity: Some(FileIdentity {
                first: metadata.dev(),
                second: metadata.ino(),
            }),
            size: metadata.size(),
            modified: timestamp(metadata.mtime(), metadata.mtime_nsec()),
            changed: timestamp(metadata.ctime(), metadata.ctime_nsec()),
        },
        link_count: Some(metadata.nlink()),
        mode: Some(metadata.mode()),
        owner: Some(metadata.uid()),
        group: Some(metadata.gid()),
        flags: platform_flags(metadata),
        readonly: metadata.permissions().readonly(),
    }
}

#[cfg(unix)]
fn timestamp(seconds: i64, nanoseconds: i64) -> i128 {
    i128::from(seconds) * 1_000_000_000 + i128::from(nanoseconds)
}

#[cfg(target_os = "macos")]
fn platform_flags(metadata: &Metadata) -> u64 {
    use std::os::macos::fs::MetadataExt;
    u64::from(metadata.st_flags())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_flags(_metadata: &Metadata) -> u64 {
    0
}

#[cfg(windows)]
fn platform_metadata_snapshot(handle: &File) -> std::io::Result<MetadataSnapshot> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_READONLY, FILE_BASIC_INFO, FileBasicInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx,
    };

    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    let mut basic_information = FILE_BASIC_INFO::default();
    let raw_handle = handle.as_raw_handle() as HANDLE;
    // SAFETY: raw_handle remains valid for both calls and each output pointer
    // references writable storage of the exact structure required by the API.
    if unsafe { GetFileInformationByHandle(raw_handle, &mut information) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe {
        GetFileInformationByHandleEx(
            raw_handle,
            FileBasicInfo,
            (&raw mut basic_information).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }

    let file_index =
        (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow);
    let size = (u64::from(information.nFileSizeHigh) << 32) | u64::from(information.nFileSizeLow);
    let modified = i128::from(basic_information.LastWriteTime);
    let changed = i128::from(basic_information.ChangeTime);

    Ok(MetadataSnapshot {
        version: FileVersion {
            identity: Some(FileIdentity {
                first: u64::from(information.dwVolumeSerialNumber),
                second: file_index,
            }),
            size,
            modified,
            changed,
        },
        link_count: Some(u64::from(information.nNumberOfLinks)),
        mode: None,
        owner: None,
        group: None,
        flags: 0,
        readonly: basic_information.FileAttributes & FILE_ATTRIBUTE_READONLY != 0,
    })
}

#[cfg(not(any(unix, windows)))]
fn platform_metadata_snapshot(metadata: &Metadata) -> MetadataSnapshot {
    use std::time::UNIX_EPOCH;

    let modified = metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_nanos() as i128)
        .unwrap_or_default();
    MetadataSnapshot {
        version: FileVersion {
            identity: None,
            size: metadata.len(),
            modified,
            changed: modified,
        },
        link_count: None,
        mode: None,
        owner: None,
        group: None,
        flags: 0,
        readonly: metadata.permissions().readonly(),
    }
}
