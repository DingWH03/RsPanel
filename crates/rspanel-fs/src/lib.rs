//! Sandboxed filesystem operations used by the privileged agent.
//! Path resolution uses `openat2(RESOLVE_IN_ROOT|RESOLVE_NO_MAGICLINKS)` and
//! parent-fd relative operations with `O_NOFOLLOW` to prevent symlink races.
mod sandbox;
use base64::Engine;
use rspanel_proto::*;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FsError {
    #[error("invalid argument: {0}")]
    Invalid(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("already exists: {0}")]
    AlreadyExists(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("file changed: expected {expected}, actual {actual}")]
    Conflict { expected: String, actual: String },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, FsError>;

fn is_protected_write(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s == "/proc"
        || s.starts_with("/proc/")
        || s == "/sys"
        || s.starts_with("/sys/")
        || s == "/dev"
        || s.starts_with("/dev/")
}

pub fn normalize(path: &str) -> Result<PathBuf> {
    if path.is_empty() || path.contains('\0') || path.chars().any(|c| c.is_control()) {
        return Err(FsError::Invalid(
            "path contains empty/NUL/control characters".into(),
        ));
    }
    if !path.starts_with('/') {
        return Err(FsError::Invalid("path must be absolute".into()));
    }
    let mut out = PathBuf::from("/");
    for comp in Path::new(path).components() {
        match comp {
            Component::RootDir => {}
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return Err(FsError::Invalid("path escapes root".into()));
                }
            }
            Component::Normal(p) => out.push(p),
            Component::Prefix(_) => return Err(FsError::Invalid("unsupported path prefix".into())),
        }
    }
    Ok(out)
}

fn ts_ms(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn etag_of(meta: &fs::Metadata) -> String {
    format!(
        "{}-{:x}",
        ts_ms(meta.modified().unwrap_or(UNIX_EPOCH)),
        meta.len()
    )
}

fn kind_of(meta: &fs::Metadata) -> &'static str {
    if meta.file_type().is_symlink() {
        "symlink"
    } else if meta.is_dir() {
        "dir"
    } else if meta.is_file() {
        "file"
    } else {
        "other"
    }
}

#[allow(dead_code)]
fn entry_for(path: &Path, meta: &fs::Metadata) -> FileEntry {
    let symlink_target = if meta.file_type().is_symlink() {
        fs::read_link(path)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        None
    };
    FileEntry {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: path.to_string_lossy().into_owned(),
        kind: kind_of(meta).into(),
        size: meta.len(),
        mode: meta.permissions().mode() & 0o7777,
        mtime_ms: ts_ms(meta.modified().unwrap_or(UNIX_EPOCH)),
        symlink_target,
    }
}

fn entry_from_meta(path: &Path, meta: sandbox::Meta, symlink_target: Option<String>) -> FileEntry {
    FileEntry {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: path.to_string_lossy().into_owned(),
        kind: meta.kind.into(),
        size: meta.size,
        mode: meta.mode,
        mtime_ms: meta.mtime_ms,
        symlink_target,
    }
}

pub fn list_dir(
    path: &str,
    show_hidden: bool,
    sort: Option<&str>,
    limit: usize,
    offset: usize,
) -> Result<FileListResponse> {
    let p = normalize(path)?;
    let dir = sandbox::open_dir(&p)?;
    let names = sandbox::read_dir_entries(&dir)?;
    let mut entries = Vec::new();
    for name in names {
        if !show_hidden && name.as_bytes().first() == Some(&b'.') {
            continue;
        }
        let ep = p.join(&name);
        let meta = sandbox::fstatat_nofollow(dir.as_raw_fd(), &name)?;
        let symlink_target = if meta.kind == "symlink" {
            sandbox::readlinkat(dir.as_raw_fd(), &name).ok()
        } else {
            None
        };
        entries.push(entry_from_meta(&ep, meta, symlink_target));
    }
    match sort.unwrap_or("name") {
        "name" => entries.sort_by_key(|a| a.name.to_lowercase()),
        "size" => entries.sort_by_key(|a| std::cmp::Reverse(a.size)),
        "mtime" => entries.sort_by_key(|a| std::cmp::Reverse(a.mtime_ms)),
        "kind" => entries.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.name.cmp(&b.name))),
        other => return Err(FsError::Invalid(format!("unsupported sort: {other}"))),
    }
    let total = entries.len();
    let limit = limit.clamp(1, 5000);
    let items: Vec<FileEntry> = entries.into_iter().skip(offset).take(limit).collect();
    Ok(FileListResponse {
        path: p.to_string_lossy().into_owned(),
        items,
        truncated: offset + limit < total,
    })
}

pub fn stat(path: &str) -> Result<FileStat> {
    let p = normalize(path)?;
    let meta = sandbox::stat_path(&p)?;
    Ok(FileStat {
        path: p.to_string_lossy().into_owned(),
        kind: meta.kind.into(),
        size: meta.size,
        mode: meta.mode,
        mtime_ms: meta.mtime_ms,
        uid: meta.uid,
        gid: meta.gid,
        etag: meta.etag(),
    })
}

pub fn read_file(path: &str, offset: u64, length: u64, max_bytes: u64) -> Result<FileReadResponse> {
    let p = normalize(path)?;
    let mut f = sandbox::open_abs(&p, libc::O_RDONLY, 0, true)?;
    let meta = sandbox::fstat_fd(f.as_raw_fd())?;
    if meta.kind != "file" {
        return Err(FsError::Invalid("not a regular file".into()));
    }
    let max_len = length.min(max_bytes).min(8 * 1024 * 1024) as usize;
    use std::io::{Seek, SeekFrom};
    if offset > 0 {
        f.seek(SeekFrom::Start(offset))?;
    }
    let mut buf = vec![0u8; max_len];
    let mut read = 0;
    while read < max_len {
        let n = f.read(&mut buf[read..])?;
        if n == 0 {
            break;
        }
        read += n;
    }
    buf.truncate(read);
    Ok(FileReadResponse {
        path: p.to_string_lossy().into_owned(),
        size: meta.size,
        offset,
        length: read as u64,
        content_base64: base64::engine::general_purpose::STANDARD.encode(buf),
        etag: meta.etag(),
    })
}

pub fn write_file(path: &str, bytes: &[u8], expected_etag: Option<&str>) -> Result<FileStat> {
    let p = normalize(path)?;
    if is_protected_write(&p) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    if p == Path::new("/") || p.file_name().is_none() {
        return Err(FsError::Invalid("invalid file path".into()));
    }
    let parent = p
        .parent()
        .ok_or_else(|| FsError::Invalid("no parent directory".into()))?;
    let parent_dir = sandbox::open_dir(parent)?;
    let name = p
        .file_name()
        .ok_or_else(|| FsError::Invalid("invalid file path".into()))?;
    let existing = match sandbox::fstatat_nofollow(parent_dir.as_raw_fd(), name) {
        Ok(m) => Some(m),
        Err(FsError::NotFound(_)) => None,
        Err(e) => return Err(e),
    };
    if let Some(m) = &existing {
        if m.kind == "symlink" {
            return Err(FsError::PermissionDenied(
                "refusing to write through a symbolic link".into(),
            ));
        }
        if m.kind == "dir" {
            return Err(FsError::Invalid("target is a directory".into()));
        }
        if let Some(expected) = expected_etag {
            let actual = m.etag();
            if expected != actual {
                return Err(FsError::Conflict {
                    expected: expected.to_string(),
                    actual,
                });
            }
        }
    }
    let tmp_name = format!(".rspanel-tmp-{}", uuid::Uuid::now_v7());
    let tmp_os = std::ffi::OsStr::new(&tmp_name);
    let mut tmp = sandbox::openat_nofollow(
        parent_dir.as_raw_fd(),
        tmp_os,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )?;
    let write_res = (|| -> Result<()> {
        tmp.write_all(bytes)?;
        tmp.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = sandbox::unlinkat(parent_dir.as_raw_fd(), tmp_os, false);
        return Err(e);
    }
    let mode = existing.as_ref().map(|m| m.mode).unwrap_or(0o644);
    if unsafe { libc::fchmod(tmp.as_raw_fd(), mode) } < 0 {
        let _ = sandbox::unlinkat(parent_dir.as_raw_fd(), tmp_os, false);
        return Err(sandbox::map_io(std::io::Error::last_os_error()));
    }
    drop(tmp);
    if let Err(e) = sandbox::renameat(parent_dir.as_raw_fd(), tmp_os, parent_dir.as_raw_fd(), name)
    {
        let _ = sandbox::unlinkat(parent_dir.as_raw_fd(), tmp_os, false);
        return Err(e);
    }
    stat(&p.to_string_lossy())
}

#[derive(Debug, Clone)]
pub struct UploadHandle {
    pub id: String,
    pub target: PathBuf,
    pub temp: PathBuf,
    pub expected_etag: Option<String>,
    pub existing_mode: Option<u32>,
    pub existing_uid: Option<u32>,
    pub existing_gid: Option<u32>,
    pub written: u64,
    pub temp_dev: u64,
    pub temp_ino: u64,
}

pub fn begin_upload(path: &str, expected_etag: Option<&str>) -> Result<UploadHandle> {
    let p = normalize(path)?;
    if is_protected_write(&p) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    if p == Path::new("/") || p.file_name().is_none() {
        return Err(FsError::Invalid("invalid file path".into()));
    }
    let parent = p
        .parent()
        .ok_or_else(|| FsError::Invalid("no parent directory".into()))?;
    let parent_dir = sandbox::open_dir(parent)?;
    let name = p
        .file_name()
        .ok_or_else(|| FsError::Invalid("invalid file path".into()))?;
    let existing = match sandbox::fstatat_nofollow(parent_dir.as_raw_fd(), name) {
        Ok(m) => Some(m),
        Err(FsError::NotFound(_)) => None,
        Err(e) => return Err(e),
    };
    if let Some(m) = &existing {
        if m.kind == "symlink" {
            return Err(FsError::PermissionDenied(
                "refusing to write through a symbolic link".into(),
            ));
        }
        if m.kind == "dir" {
            return Err(FsError::Invalid("target is a directory".into()));
        }
        if let Some(expected) = expected_etag
            && !expected.is_empty()
        {
            let actual = m.etag();
            if expected != actual {
                return Err(FsError::Conflict {
                    expected: expected.to_string(),
                    actual,
                });
            }
        }
    }
    let id = uuid::Uuid::now_v7().to_string();
    let tmp_name = format!(".rspanel-upload-{id}");
    let tmp = parent.join(&tmp_name);
    let tmp_file = sandbox::openat_nofollow(
        parent_dir.as_raw_fd(),
        std::ffi::OsStr::new(&tmp_name),
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )?;
    let (temp_dev, temp_ino) = sandbox::fd_dev_ino(tmp_file.as_raw_fd())?;
    Ok(UploadHandle {
        id,
        target: p,
        temp: tmp,
        expected_etag: expected_etag.filter(|s| !s.is_empty()).map(str::to_string),
        existing_mode: existing.as_ref().map(|m| m.mode),
        existing_uid: existing.as_ref().map(|m| m.uid),
        existing_gid: existing.as_ref().map(|m| m.gid),
        written: 0,
        temp_dev,
        temp_ino,
    })
}

fn open_upload_temp(handle: &UploadHandle, flags: i32) -> Result<File> {
    let parent = handle
        .target
        .parent()
        .ok_or_else(|| FsError::Invalid("invalid upload target".into()))?;
    let parent_dir = sandbox::open_dir(parent)?;
    let temp_name = handle
        .temp
        .file_name()
        .ok_or_else(|| FsError::Invalid("invalid upload temp path".into()))?;
    let f = sandbox::openat_nofollow(parent_dir.as_raw_fd(), temp_name, flags, 0)?;
    let (dev, ino) = sandbox::fd_dev_ino(f.as_raw_fd())?;
    if dev != handle.temp_dev || ino != handle.temp_ino {
        return Err(FsError::PermissionDenied(
            "upload temp file was replaced".into(),
        ));
    }
    let meta = sandbox::fstat_fd(f.as_raw_fd())?;
    if meta.kind != "file" {
        return Err(FsError::Invalid("upload temp is not a regular file".into()));
    }
    Ok(f)
}

pub fn upload_chunk(
    handle: &mut UploadHandle,
    offset: u64,
    bytes: &[u8],
    max_bytes: u64,
) -> Result<u64> {
    if offset != handle.written {
        return Err(FsError::Invalid(format!(
            "upload offset mismatch: expected {}, got {offset}",
            handle.written
        )));
    }
    let end = offset
        .checked_add(bytes.len() as u64)
        .ok_or_else(|| FsError::Invalid("upload size overflow".into()))?;
    if end > max_bytes {
        return Err(FsError::Invalid(format!(
            "upload exceeds max size of {max_bytes} bytes"
        )));
    }
    use std::io::{Seek, SeekFrom};
    let mut f = open_upload_temp(handle, libc::O_WRONLY)?;
    f.seek(SeekFrom::Start(offset))?;
    f.write_all(bytes)?;
    handle.written = end;
    Ok(end)
}

pub fn finish_upload(handle: UploadHandle, max_bytes: u64) -> Result<FileStat> {
    let result = (|| -> Result<FileStat> {
        if handle.written > max_bytes {
            return Err(FsError::Invalid(format!(
                "upload exceeds max size of {max_bytes} bytes"
            )));
        }
        let (parent, target_name) = sandbox::parent_and_name(&handle.target)?;
        let parent_dir = sandbox::open_dir(parent)?;
        let current = match sandbox::fstatat_nofollow(parent_dir.as_raw_fd(), target_name) {
            Ok(m) => Some(m),
            Err(FsError::NotFound(_)) => None,
            Err(e) => return Err(e),
        };
        if let Some(m) = &current {
            if m.kind == "symlink" {
                return Err(FsError::PermissionDenied(
                    "refusing to write through a symbolic link".into(),
                ));
            }
            if m.kind == "dir" {
                return Err(FsError::Invalid("target is a directory".into()));
            }
        }
        if let Some(expected) = &handle.expected_etag {
            let actual = current.as_ref().map(|m| m.etag()).unwrap_or_default();
            if &actual != expected {
                return Err(FsError::Conflict {
                    expected: expected.clone(),
                    actual,
                });
            }
        }
        let f = open_upload_temp(&handle, libc::O_RDWR)?;
        f.sync_all()?;
        let mode = handle.existing_mode.unwrap_or(0o644);
        if unsafe { libc::fchmod(f.as_raw_fd(), mode) } < 0 {
            return Err(sandbox::map_io(std::io::Error::last_os_error()));
        }
        if let (Some(uid), Some(gid)) = (handle.existing_uid, handle.existing_gid)
            && unsafe { libc::fchown(f.as_raw_fd(), uid, gid) } < 0
        {
            return Err(sandbox::map_io(std::io::Error::last_os_error()));
        }
        drop(f);
        let temp_name = handle
            .temp
            .file_name()
            .ok_or_else(|| FsError::Invalid("invalid upload temp path".into()))?;
        sandbox::renameat(
            parent_dir.as_raw_fd(),
            temp_name,
            parent_dir.as_raw_fd(),
            target_name,
        )?;
        stat(&handle.target.to_string_lossy())
    })();
    if result.is_err() {
        abort_upload(&handle);
    }
    result
}

pub fn abort_upload(handle: &UploadHandle) {
    if open_upload_temp(handle, libc::O_RDONLY).is_err() {
        return;
    }
    let Ok(parent) = handle
        .target
        .parent()
        .ok_or_else(|| FsError::Invalid("invalid upload target".into()))
    else {
        return;
    };
    let Ok(parent_dir) = sandbox::open_dir(parent) else {
        return;
    };
    let Some(temp_name) = handle.temp.file_name() else {
        return;
    };
    let _ = sandbox::unlinkat(parent_dir.as_raw_fd(), temp_name, false);
}

pub fn mkdir(path: &str, parents: bool) -> Result<()> {
    let p = normalize(path)?;
    if is_protected_write(&p) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    if p == Path::new("/") {
        return Err(FsError::AlreadyExists("/".into()));
    }
    if parents {
        let _ = sandbox::ensure_dir(&p)?;
        return Ok(());
    }
    let (parent, name) = sandbox::parent_and_name(&p)?;
    let parent_dir = sandbox::open_dir(parent)?;
    sandbox::mkdirat(parent_dir.as_raw_fd(), name, 0o755)
}

pub fn rename(from: &str, to: &str) -> Result<()> {
    let a = normalize(from)?;
    let b = normalize(to)?;
    if is_protected_write(&a) || is_protected_write(&b) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    if a == Path::new("/") || b == Path::new("/") {
        return Err(FsError::PermissionDenied("protected path".into()));
    }
    let (a_parent, a_name) = sandbox::parent_and_name(&a)?;
    let (b_parent, b_name) = sandbox::parent_and_name(&b)?;
    let a_dir = sandbox::open_dir(a_parent)?;
    let b_dir = sandbox::open_dir(b_parent)?;
    match sandbox::fstatat_nofollow(b_dir.as_raw_fd(), b_name) {
        Ok(_) => {
            return Err(FsError::AlreadyExists(b.to_string_lossy().into_owned()));
        }
        Err(FsError::NotFound(_)) => {}
        Err(e) => return Err(e),
    }
    sandbox::renameat(a_dir.as_raw_fd(), a_name, b_dir.as_raw_fd(), b_name)
}

pub fn remove(path: &str, recursive: bool, confirm_name: Option<&str>) -> Result<()> {
    let p = normalize(path)?;
    if is_protected_write(&p) || p == Path::new("/") {
        return Err(FsError::PermissionDenied("protected path".into()));
    }
    let meta = sandbox::stat_path(&p)?;
    if meta.kind == "dir" {
        if !recursive {
            return Err(FsError::Invalid(
                "directory removal requires recursive=true".into(),
            ));
        }
        let expected = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if confirm_name != Some(expected.as_str()) {
            return Err(FsError::Invalid(
                "confirm_name must match directory name".into(),
            ));
        }
    }
    sandbox::remove_entry(&p, recursive)
}

pub fn chmod(path: &str, mode: &str) -> Result<()> {
    let p = normalize(path)?;
    if is_protected_write(&p) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    let bits = u32::from_str_radix(mode.trim_start_matches('0'), 8)
        .map_err(|_| FsError::Invalid("mode must be octal like 0644".into()))?;
    if bits > 0o7777 {
        return Err(FsError::Invalid("mode out of range".into()));
    }
    sandbox::chmod_path(&p, bits)
}

pub fn archive_tar_gz(paths: &[String], destination: &str) -> Result<()> {
    let dest = normalize(destination)?;
    if is_protected_write(&dest) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    if dest == Path::new("/") {
        return Err(FsError::Invalid("invalid archive destination".into()));
    }
    let (dest_parent, dest_name) = sandbox::parent_and_name(&dest)?;
    let parent_dir = sandbox::open_dir(dest_parent)?;
    if let Ok(m) = sandbox::fstatat_nofollow(parent_dir.as_raw_fd(), dest_name) {
        if m.kind == "symlink" {
            return Err(FsError::PermissionDenied(
                "refusing to overwrite a symbolic link".into(),
            ));
        }
        if m.kind == "dir" {
            return Err(FsError::Invalid("destination is a directory".into()));
        }
    }
    let tmp_name = format!(".rspanel-archive-{}", uuid::Uuid::now_v7());
    let tmp_os = std::ffi::OsStr::new(&tmp_name);
    let file = sandbox::openat_nofollow(
        parent_dir.as_raw_fd(),
        tmp_os,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )?;
    let write_result = (|| -> Result<()> {
        let enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut tar = tar::Builder::new(enc);
        for raw in paths {
            let p = normalize(raw)?;
            let meta = sandbox::stat_path(&p)?;
            let _fd = sandbox::open_abs(&p, libc::O_RDONLY, 0, false)?;
            let name = p.strip_prefix("/").unwrap_or(&p).to_path_buf();
            if meta.kind == "dir" {
                tar.append_dir_all(&name, &p)?;
            } else if meta.kind == "symlink" {
                return Err(FsError::Invalid(
                    "archiving symbolic links is not supported".into(),
                ));
            } else {
                tar.append_path_with_name(&p, &name)?;
            }
        }
        let enc = tar.into_inner()?;
        let file = enc.finish()?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_result {
        let _ = sandbox::unlinkat(parent_dir.as_raw_fd(), tmp_os, false);
        return Err(e);
    }
    if let Err(e) = sandbox::renameat(
        parent_dir.as_raw_fd(),
        tmp_os,
        parent_dir.as_raw_fd(),
        dest_name,
    ) {
        let _ = sandbox::unlinkat(parent_dir.as_raw_fd(), tmp_os, false);
        return Err(e);
    }
    Ok(())
}

pub fn extract_tar_gz(archive: &str, destination: &str) -> Result<()> {
    let arc = normalize(archive)?;
    let dest = normalize(destination)?;
    if is_protected_write(&dest) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    let archive_file = sandbox::open_abs(&arc, libc::O_RDONLY, 0, true)?;
    let dest_dir = sandbox::ensure_dir(&dest)?;
    let dec = flate2::read::GzDecoder::new(archive_file);
    let mut tar = tar::Archive::new(dec);
    let mut count = 0usize;
    for entry in tar.entries()? {
        let mut entry = entry?;
        count += 1;
        if count > 10_000 {
            return Err(FsError::Invalid("archive has too many entries".into()));
        }
        let path = entry.path()?.into_owned();
        let mut parts = Vec::new();
        for comp in path.components() {
            match comp {
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(FsError::Invalid("unsafe archive entry".into()));
                }
                Component::CurDir => {}
                Component::Normal(p) => parts.push(p.to_os_string()),
            }
        }
        if parts.is_empty() {
            continue;
        }
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            continue;
        }
        if kind.is_dir() {
            // Create every directory component without following symlinks.
            let mut current = sandbox::dup_dir(&dest_dir)?;
            for part in &parts {
                current = sandbox::open_child_dir(&current, part, true)?;
            }
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let (file_name, parents) = parts
            .split_last()
            .ok_or_else(|| FsError::Invalid("unsafe archive entry".into()))?;
        let mut current = sandbox::dup_dir(&dest_dir)?;
        for part in parents {
            current = sandbox::open_child_dir(&current, part, true)?;
        }
        let mut f = sandbox::openat_nofollow(
            current.as_raw_fd(),
            file_name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
            0o600,
        )?;
        std::io::copy(&mut entry, &mut f)?;
        let mode = entry.header().mode().unwrap_or(0o644) & 0o7777;
        let _ = unsafe { libc::fchmod(f.as_raw_fd(), mode) };
    }
    Ok(())
}

pub fn file_name(path: &str) -> Option<String> {
    normalize(path)
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
}

#[allow(dead_code)]
fn statvfs_path(_p: &Path) -> Option<(u64, u64, u64)> {
    None
}

#[allow(dead_code)]
fn cstring(p: &Path) -> Option<CString> {
    let bytes = p.as_os_str().as_bytes();
    CString::new(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmpdir() -> PathBuf {
        let p = std::env::temp_dir().join(format!("rspanel-fs-test-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn paths_are_normalized_and_escape_rejected() {
        assert_eq!(normalize("/a/./b/../c").unwrap(), PathBuf::from("/a/c"));
        assert!(normalize("relative").is_err());
        assert!(normalize("/a/\0b").is_err());
        assert!(normalize("//").is_ok());
    }
    #[test]
    fn write_read_conflict_and_remove() {
        let dir = tmpdir();
        let file = dir.join("hello.txt");
        let f = file.to_string_lossy().into_owned();
        let st = write_file(&f, b"hello", None).unwrap();
        let read = read_file(&f, 0, 100, 1024).unwrap();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(read.content_base64)
                .unwrap(),
            b"hello"
        );
        let err = write_file(&f, b"changed", Some("wrong-etag")).unwrap_err();
        assert!(matches!(err, FsError::Conflict { .. }));
        mkdir(&dir.join("sub").to_string_lossy(), false).unwrap();
        let arc = dir.join("out.tar.gz");
        archive_tar_gz(
            &[f.clone(), dir.join("sub").to_string_lossy().into_owned()],
            &arc.to_string_lossy(),
        )
        .unwrap();
        let out = dir.join("extract");
        extract_tar_gz(&arc.to_string_lossy(), &out.to_string_lossy()).unwrap();
        assert!(out.join("hello.txt").exists() || out.join(f.trim_start_matches('/')).exists());
        assert_eq!(st.size, 5);
        remove(&f, false, None).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn streaming_upload_chunks_conflict_and_abort() {
        let dir = tmpdir();
        let file = dir.join("stream.bin");
        let f = file.to_string_lossy().into_owned();
        let mut h = begin_upload(&f, None).unwrap();
        assert_eq!(upload_chunk(&mut h, 0, b"hello ", 1024).unwrap(), 6);
        assert!(upload_chunk(&mut h, 99, b"x", 1024).is_err());
        assert_eq!(upload_chunk(&mut h, 6, b"world", 1024).unwrap(), 11);
        let st = finish_upload(h, 1024).unwrap();
        assert_eq!(st.size, 11);
        assert_eq!(st.kind, "file");
        let etag = st.etag.clone();

        // Conflict detected at finish if target changed during upload.
        let mut h2 = begin_upload(&f, Some(&etag)).unwrap();
        upload_chunk(&mut h2, 0, b"new", 1024).unwrap();
        write_file(&f, b"other", None).unwrap();
        let err = finish_upload(h2, 1024).unwrap_err();
        assert!(matches!(err, FsError::Conflict { .. }));
        assert_eq!(fs::read_to_string(&f).unwrap(), "other");

        // Oversize and abort clean up temp files.
        let mut h3 = begin_upload(&f, None).unwrap();
        assert!(upload_chunk(&mut h3, 0, b"12345", 3).is_err());
        abort_upload(&h3);
        assert!(!h3.temp.exists());
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn archive_extract_rejects_symlink_escape_and_remove_keeps_target() {
        use std::os::unix::fs::symlink;
        let dir = tmpdir();
        let outside = tmpdir();
        // Build a tar.gz containing sub/file.txt.
        let arc = dir.join("entries.tar.gz");
        {
            let file = File::create(&arc).unwrap();
            let enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            let mut b = tar::Builder::new(enc);
            let data = b"payload";
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            b.append_data(&mut header, "sub/file.txt", &data[..])
                .unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        let dest = dir.join("out");
        fs::create_dir(&dest).unwrap();
        symlink(&outside, dest.join("sub")).unwrap();
        let err = extract_tar_gz(&arc.to_string_lossy(), &dest.to_string_lossy()).unwrap_err();
        assert!(matches!(err, FsError::PermissionDenied(_)));
        assert!(!outside.join("file.txt").exists());
        // Remove recursive must unlink the symlink itself, not the target.
        let victim = outside.join("keep.txt");
        fs::write(&victim, b"keep").unwrap();
        let tree = dir.join("tree");
        fs::create_dir(&tree).unwrap();
        symlink(&outside, tree.join("link")).unwrap();
        remove(&tree.to_string_lossy(), true, Some("tree")).unwrap();
        assert!(victim.exists());
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn symlink_final_targets_are_not_followed() {
        use std::os::unix::fs::symlink;
        let dir = tmpdir();
        let real = dir.join("real.txt");
        fs::write(&real, b"secret").unwrap();
        let link = dir.join("link.txt");
        symlink(&real, &link).unwrap();
        let l = link.to_string_lossy().into_owned();
        assert!(matches!(
            read_file(&l, 0, 100, 1024),
            Err(FsError::PermissionDenied(_))
        ));
        assert!(matches!(
            write_file(&l, b"x", None),
            Err(FsError::PermissionDenied(_))
        ));
        let st = stat(&l).unwrap();
        assert_eq!(st.kind, "symlink");
        let listing = list_dir(&dir.to_string_lossy(), true, None, 100, 0).unwrap();
        let item = listing.items.iter().find(|i| i.name == "link.txt").unwrap();
        assert_eq!(item.kind, "symlink");
        assert_eq!(fs::read_to_string(&real).unwrap(), "secret");
        remove(&l, false, None).unwrap();
        assert!(!link.exists());
        assert!(real.exists());
        // A symlinked parent still resolves within the root.
        let sub = dir.join("sub");
        fs::create_dir(&sub).unwrap();
        let alias = dir.join("alias");
        symlink(&sub, &alias).unwrap();
        let target = alias.join("ok.txt");
        write_file(&target.to_string_lossy(), b"ok", None).unwrap();
        assert_eq!(fs::read_to_string(sub.join("ok.txt")).unwrap(), "ok");
        let _ = fs::remove_dir_all(&dir);
    }
}
