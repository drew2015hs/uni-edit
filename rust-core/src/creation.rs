// Fail-closed exclusive creation shared by create and proposal init.
//
// ADR-0046 separates complete candidate preparation from the directory-entry
// authority boundary and makes every caught I/O transition fault-injectable.

use crate::fs_safety::{self, FileSnapshot, MetadataSnapshot};
use crate::{UeResult, UniEditError};
use serde_json::json;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

pub trait CreationIo {
    type Handle;

    fn open_exclusive(&mut self, path: &Path) -> UeResult<Self::Handle>;
    fn write_chunk(
        &mut self,
        path: &Path,
        handle: &mut Self::Handle,
        data: &[u8],
    ) -> UeResult<usize>;
    fn sync_data(&mut self, path: &Path, handle: &mut Self::Handle) -> UeResult<()>;
    fn snapshot_handle(&mut self, path: &Path, handle: &Self::Handle)
    -> UeResult<MetadataSnapshot>;
    fn close_handle(&mut self, path: &Path, handle: Self::Handle) -> UeResult<()>;
    fn reload(&mut self, path: &Path) -> UeResult<FileSnapshot>;
    fn cleanup_owned(
        &mut self,
        path: &Path,
        expected_raw: &[u8],
        expected_metadata: Option<&MetadataSnapshot>,
    ) -> UeResult<bool>;
}

pub struct RealCreationIo {
    #[cfg_attr(windows, allow(dead_code))]
    mode: u32,
}

impl Default for RealCreationIo {
    fn default() -> Self {
        Self { mode: 0o666 }
    }
}

impl RealCreationIo {
    pub fn with_mode(mode: u32) -> Self {
        Self { mode }
    }
}

impl CreationIo for RealCreationIo {
    type Handle = File;

    fn open_exclusive(&mut self, path: &Path) -> UeResult<Self::Handle> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(self.mode);
        }
        options.open(path).map_err(|error| open_error(path, error))
    }

    fn write_chunk(
        &mut self,
        path: &Path,
        handle: &mut Self::Handle,
        data: &[u8],
    ) -> UeResult<usize> {
        handle
            .write(data)
            .map_err(|error| write_error(path, "write created file", error))
    }

    fn sync_data(&mut self, path: &Path, handle: &mut Self::Handle) -> UeResult<()> {
        handle
            .sync_all()
            .map_err(|error| write_error(path, "sync created file", error))
    }

    fn snapshot_handle(
        &mut self,
        path: &Path,
        handle: &Self::Handle,
    ) -> UeResult<MetadataSnapshot> {
        #[cfg(windows)]
        {
            fs_safety::metadata_snapshot(handle)
                .map_err(|error| write_error(path, "snapshot created file", error))
        }
        #[cfg(not(windows))]
        {
            let metadata = handle
                .metadata()
                .map_err(|error| write_error(path, "snapshot created file", error))?;
            Ok(fs_safety::metadata_snapshot(&metadata))
        }
    }

    fn close_handle(&mut self, path: &Path, handle: Self::Handle) -> UeResult<()> {
        close_file(handle).map_err(|error| write_error(path, "close created file", error))
    }

    fn reload(&mut self, path: &Path) -> UeResult<FileSnapshot> {
        fs_safety::read_path_snapshot(path, false)
    }

    fn cleanup_owned(
        &mut self,
        path: &Path,
        expected_raw: &[u8],
        expected_metadata: Option<&MetadataSnapshot>,
    ) -> UeResult<bool> {
        cleanup_owned_path(path, expected_raw, expected_metadata)
    }
}

pub fn create_exclusive_verified<T, F>(path: &Path, data: &[u8], validate: F) -> UeResult<T>
where
    F: FnOnce(&FileSnapshot) -> UeResult<T>,
{
    create_exclusive_verified_with(path, data, &mut RealCreationIo::default(), validate)
}

pub fn create_exclusive_verified_mode<T, F>(
    path: &Path,
    data: &[u8],
    mode: u32,
    validate: F,
) -> UeResult<T>
where
    F: FnOnce(&FileSnapshot) -> UeResult<T>,
{
    create_exclusive_verified_with(path, data, &mut RealCreationIo::with_mode(mode), validate)
}

pub fn create_exclusive_verified_with<I, T, F>(
    path: &Path,
    data: &[u8],
    io: &mut I,
    validate: F,
) -> UeResult<T>
where
    I: CreationIo,
    F: FnOnce(&FileSnapshot) -> UeResult<T>,
{
    ensure_target_absent(path)?;
    let mut handle = io.open_exclusive(path)?;
    let mut written = 0usize;

    while written < data.len() {
        match io.write_chunk(path, &mut handle, &data[written..]) {
            Ok(0) => {
                let cause = UniEditError::new(
                    "write_failed",
                    format!(
                        "cannot write created file {}: zero-byte write",
                        path.display()
                    ),
                );
                return Err(recover_open_handle(
                    path,
                    &data[..written],
                    handle,
                    io,
                    cause,
                ));
            }
            Ok(count) if count <= data.len() - written => written += count,
            Ok(count) => {
                let cause = UniEditError::new(
                    "write_failed",
                    format!(
                        "cannot write created file {}: invalid write count {count}",
                        path.display()
                    ),
                );
                return Err(recover_open_handle(
                    path,
                    &data[..written],
                    handle,
                    io,
                    cause,
                ));
            }
            Err(cause) => {
                return Err(recover_open_handle(
                    path,
                    &data[..written],
                    handle,
                    io,
                    cause,
                ));
            }
        }
    }

    if let Err(cause) = io.sync_data(path, &mut handle) {
        return Err(recover_open_handle(path, data, handle, io, cause));
    }

    let created_metadata = match io.snapshot_handle(path, &handle) {
        Ok(snapshot) => snapshot,
        Err(cause) => return Err(recover_open_handle(path, data, handle, io, cause)),
    };

    if let Err(cause) = io.close_handle(path, handle) {
        return Err(recover_closed(
            path,
            data,
            Some(&created_metadata),
            io,
            cause,
        ));
    }

    let reloaded = match io.reload(path) {
        Ok(snapshot) if created_snapshot_matches(&snapshot, data, &created_metadata) => snapshot,
        Ok(_) => {
            let cause = UniEditError::new(
                "concurrent_modification",
                format!("file changed while completing create: {}", path.display()),
            );
            return Err(recover_after_reload_mismatch(
                path,
                data,
                &created_metadata,
                io,
                cause,
            ));
        }
        Err(cause) => {
            return Err(recover_closed(
                path,
                data,
                Some(&created_metadata),
                io,
                cause,
            ));
        }
    };

    match validate(&reloaded) {
        Ok(result) => Ok(result),
        Err(cause) => Err(recover_closed(
            path,
            data,
            successful_cleanup_metadata(&created_metadata, &reloaded),
            io,
            cause,
        )),
    }
}

#[cfg(windows)]
fn recover_after_reload_mismatch<I: CreationIo>(
    path: &Path,
    _expected_raw: &[u8],
    _created_metadata: &MetadataSnapshot,
    _io: &mut I,
    cause: UniEditError,
) -> UniEditError {
    recovery_required(path, cause, None)
}

#[cfg(not(windows))]
fn recover_after_reload_mismatch<I: CreationIo>(
    path: &Path,
    expected_raw: &[u8],
    created_metadata: &MetadataSnapshot,
    io: &mut I,
    cause: UniEditError,
) -> UniEditError {
    recover_closed(path, expected_raw, Some(created_metadata), io, cause)
}

#[cfg(windows)]
fn successful_cleanup_metadata<'a>(
    _created_metadata: &'a MetadataSnapshot,
    reloaded: &'a FileSnapshot,
) -> Option<&'a MetadataSnapshot> {
    Some(&reloaded.metadata)
}

#[cfg(not(windows))]
fn successful_cleanup_metadata<'a>(
    created_metadata: &'a MetadataSnapshot,
    _reloaded: &'a FileSnapshot,
) -> Option<&'a MetadataSnapshot> {
    Some(created_metadata)
}

#[cfg(windows)]
fn created_snapshot_matches(
    snapshot: &FileSnapshot,
    expected_raw: &[u8],
    created_metadata: &MetadataSnapshot,
) -> bool {
    snapshot.raw == expected_raw && fs_safety::same_identity(&snapshot.metadata, created_metadata)
}

#[cfg(not(windows))]
fn created_snapshot_matches(
    snapshot: &FileSnapshot,
    expected_raw: &[u8],
    created_metadata: &MetadataSnapshot,
) -> bool {
    snapshot.raw == expected_raw && snapshot.metadata.version == created_metadata.version
}

pub fn ensure_target_absent(path: &Path) -> UeResult<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(path_exists(path)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(write_error(path, "inspect target path", error)),
    }

    let parent = path.parent().ok_or_else(|| {
        UniEditError::new(
            "parent_not_found",
            format!("parent directory does not exist for {}", path.display()),
        )
    })?;
    match fs::metadata(parent) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(UniEditError::new(
            "parent_not_found",
            format!("parent directory does not exist: {}", parent.display()),
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Err(UniEditError::new(
            "parent_not_found",
            format!("parent directory does not exist: {}", parent.display()),
        )),
        Err(error) => Err(write_error(path, "inspect parent directory", error)),
    }
}

fn recover_open_handle<I: CreationIo>(
    path: &Path,
    expected_raw: &[u8],
    handle: I::Handle,
    io: &mut I,
    mut cause: UniEditError,
) -> UniEditError {
    let metadata = io.snapshot_handle(path, &handle).ok();
    if let Err(close_error) = io.close_handle(path, handle) {
        cause
            .details
            .push(("close_error".to_string(), json!(close_error.message)));
    }
    recover_closed(path, expected_raw, metadata.as_ref(), io, cause)
}

fn recover_closed<I: CreationIo>(
    path: &Path,
    expected_raw: &[u8],
    metadata: Option<&MetadataSnapshot>,
    io: &mut I,
    cause: UniEditError,
) -> UniEditError {
    match io.cleanup_owned(path, expected_raw, metadata) {
        Ok(true) => cause,
        Ok(false) => recovery_required(path, cause, None),
        Err(cleanup) => recovery_required(path, cause, Some(cleanup)),
    }
}

fn recovery_required(
    path: &Path,
    cause: UniEditError,
    cleanup: Option<UniEditError>,
) -> UniEditError {
    let mut details = vec![
        ("cause_error".to_string(), json!(cause.code)),
        ("target_path".to_string(), json!(path.to_string_lossy())),
        (
            "recovery_required".to_string(),
            json!([path.to_string_lossy()]),
        ),
    ];
    if let Some(cleanup) = cleanup {
        details.push(("cleanup_error".to_string(), json!(cleanup.message)));
    }
    UniEditError::with_details(
        "create_recovery_required",
        format!(
            "{}; created path was retained or changed: {}; inspect before recovery",
            cause.message,
            path.display()
        ),
        details,
    )
}

fn cleanup_owned_path(
    path: &Path,
    expected_raw: &[u8],
    expected_metadata: Option<&MetadataSnapshot>,
) -> UeResult<bool> {
    let Some(expected_metadata) = expected_metadata else {
        return Ok(matches!(
            fs::symlink_metadata(path),
            Err(error) if error.kind() == ErrorKind::NotFound
        ));
    };
    if expected_metadata.version.identity.is_none() {
        return Ok(false);
    }

    let first = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(write_error(path, "inspect failed creation", error)),
    };
    if !first.is_file() {
        return Ok(false);
    }
    #[cfg(windows)]
    let first_snapshot = {
        let first_handle = match File::open(path) {
            Ok(handle) => handle,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(write_error(path, "open failed creation", error)),
        };
        fs_safety::metadata_snapshot(&first_handle)
            .map_err(|error| write_error(path, "snapshot failed creation", error))?
    };
    #[cfg(not(windows))]
    let first_snapshot = fs_safety::metadata_snapshot(&first);
    if first_snapshot.version != expected_metadata.version {
        return Ok(false);
    }

    let current = match fs_safety::read_path_snapshot(path, false) {
        Ok(snapshot) => snapshot,
        Err(_) => return Ok(false),
    };
    if current.raw != expected_raw || current.metadata.version != expected_metadata.version {
        return Ok(false);
    }

    let final_metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(write_error(path, "recheck failed creation", error)),
    };
    if !final_metadata.is_file() {
        return Ok(false);
    }
    #[cfg(windows)]
    let final_snapshot = {
        let final_handle = match File::open(path) {
            Ok(handle) => handle,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(write_error(path, "reopen failed creation", error)),
        };
        fs_safety::metadata_snapshot(&final_handle)
            .map_err(|error| write_error(path, "resnapshot failed creation", error))?
    };
    #[cfg(not(windows))]
    let final_snapshot = fs_safety::metadata_snapshot(&final_metadata);
    if final_snapshot.version != expected_metadata.version {
        return Ok(false);
    }

    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(write_error(path, "remove failed creation", error)),
    }
}

fn open_error(path: &Path, error: std::io::Error) -> UniEditError {
    match error.kind() {
        ErrorKind::AlreadyExists => path_exists(path),
        ErrorKind::NotFound => {
            let parent = path.parent().unwrap_or_else(|| Path::new(""));
            UniEditError::new(
                "parent_not_found",
                format!("parent directory does not exist: {}", parent.display()),
            )
        }
        _ => write_error(path, "create file", error),
    }
}

fn path_exists(path: &Path) -> UniEditError {
    UniEditError::new(
        "path_exists",
        format!("refusing to overwrite existing path: {}", path.display()),
    )
}

fn write_error(path: &Path, operation: &str, error: std::io::Error) -> UniEditError {
    UniEditError::new(
        "write_failed",
        format!("cannot {operation} {}: {error}", path.display()),
    )
}

#[cfg(unix)]
fn close_file(handle: File) -> std::io::Result<()> {
    use std::os::fd::IntoRawFd;

    let descriptor = handle.into_raw_fd();
    // SAFETY: into_raw_fd transfers unique ownership and close consumes it.
    if unsafe { libc::close(descriptor) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn close_file(handle: File) -> std::io::Result<()> {
    drop(handle);
    Ok(())
}
